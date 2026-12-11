use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use rustls::pki_types::CertificateDer;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, watch},
    time::{Instant, timeout},
};
use webrtc::{
    data_channel::{RTCDataChannel, data_channel_state::RTCDataChannelState},
    peer_connection::sdp::session_description::RTCSessionDescription,
    rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication,
    rtp_transceiver::{
        RTCRtpTransceiverInit, rtp_codec::RTPCodecType,
        rtp_transceiver_direction::RTCRtpTransceiverDirection,
    },
    stats::StatsReportType,
    track::track_remote::TrackRemote,
};

use crate::{
    identity::Identity,
    protocol::{
        self, Answer, HostStats, INPUT_CHANNEL, Input, Offer, REVISION, STATS_CHANNEL, VideoFormat,
    },
    rendezvous,
    signaling::{self, HANDSHAKE_TIMEOUT},
};

use super::{
    CandidatePolicy, ClientProfile, ConnectionType, Frame, MAX_OPUS_BYTES, OPUS_CLOCK_RATE, Peer,
    lease::Lease,
    private_address, sdp_has_opus,
    video::{Assembly, Reorder},
};

pub struct ClientSession {
    peer: Peer,
    signaling: Lease,
    channel: Arc<RTCDataChannel>,
    frames: mpsc::Receiver<Frame>,
    stats: watch::Receiver<Option<HostStats>>,
    audio_packets: Option<mpsc::Receiver<Bytes>>,
    pub format: VideoFormat,
    pub control: bool,
    pub audio: bool,
    pub connection_type: ConnectionType,
}

impl ClientSession {
    pub async fn connect(
        address: SocketAddr,
        identity: &Identity,
        pinned: CertificateDer<'static>,
    ) -> Result<Self> {
        ensure!(private_address(address.ip()), "LAN address required");
        let signaling = signaling::connect(address, identity, pinned).await?;
        let local = signaling.get_ref().0.local_addr()?.ip();
        Self::negotiate(signaling, local, CandidatePolicy::Lan(address.ip())).await
    }

    pub async fn connect_profile(
        address: SocketAddr,
        identity: &Identity,
        profile: &str,
    ) -> Result<Self> {
        let profile = profile.trim();
        if !profile.starts_with('{') {
            return Self::connect(
                address,
                identity,
                crate::identity::decode_certificate(profile)?,
            )
            .await;
        }
        ensure!(
            address.is_ipv4(),
            "Internet sessions currently require IPv4"
        );
        let profile = ClientProfile::parse(profile)?;
        let host = crate::identity::decode_certificate(&profile.host_certificate)?;
        let tunnel = rendezvous::join(address, identity, profile.internet.pin()?, &host).await?;
        let local = tunnel.get_ref().0.local_addr()?.ip();
        let signaling = signaling::connect_stream(tunnel, identity, host).await?;
        Self::negotiate(
            signaling,
            local,
            CandidatePolicy::Internet(&profile.internet.ice),
        )
        .await
    }

    async fn negotiate(
        mut signaling: impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
        local: IpAddr,
        policy: CandidatePolicy<'_>,
    ) -> Result<Self> {
        let mut peer = Peer::new(local, policy.internet(), true).await?;
        let (frame_tx, frames) = mpsc::channel(4);
        let (audio_tx, audio_packets) = mpsc::channel(8);
        let (stats_tx, stats) = watch::channel(None::<HostStats>);
        let mut stats_channel_seen = false;
        peer.on_data_channel(Box::new(move |channel| {
            if stats_channel_seen || channel.label() != STATS_CHANNEL {
                return Box::pin(async move {
                    let _ = channel.close().await;
                });
            }
            stats_channel_seen = true;
            let sender = stats_tx.clone();
            channel.on_message(Box::new(move |message| {
                if !message.is_string
                    && let Ok(stats) = HostStats::decode(&message.data)
                {
                    sender.send_if_modified(|current| {
                        if current
                            .as_ref()
                            .is_some_and(|value| value.elapsed_ms >= stats.elapsed_ms)
                        {
                            return false;
                        }
                        *current = Some(stats);
                        true
                    });
                }
                Box::pin(async {})
            }));
            let sender = stats_tx.clone();
            channel.on_close(Box::new(move || {
                sender.send_replace(None);
                Box::pin(async {})
            }));
            Box::pin(async {})
        }));
        let connection = Arc::downgrade(&peer.connection);
        let mut track_seen = false;
        let mut audio_seen = false;
        peer.on_track(Box::new(move |track, _, _| {
            let capability = track.codec().capability;
            if capability.mime_type.eq_ignore_ascii_case("audio/opus") {
                if !audio_seen
                    && capability.clock_rate == OPUS_CLOCK_RATE
                    && capability.channels == 2
                {
                    audio_seen = true;
                    tokio::spawn(receive_audio(track, audio_tx.clone()));
                }
                return Box::pin(async {});
            }
            if track_seen || !capability.mime_type.eq_ignore_ascii_case("video/H264") {
                return Box::pin(async {});
            }
            track_seen = true;
            let frames = frame_tx.clone();
            let connection = connection.clone();
            tokio::spawn(async move {
                let mut assembly = Assembly::default();
                let mut reorder = Reorder::default();
                let mut last_frame = Instant::now();
                let mut last_request = last_frame;
                loop {
                    if frames.is_closed() {
                        return;
                    }
                    match timeout(reorder.wait(), track.read_rtp()).await {
                        Ok(Ok((packet, _))) => reorder.push(packet),
                        Ok(Err(_)) => return,
                        Err(_) => {}
                    }
                    let now = Instant::now();
                    while let Some(packet) = reorder.pop(now) {
                        if let Some(frame) = assembly.push(packet) {
                            if frames.try_send(frame).is_err() {
                                assembly.discard_until_keyframe();
                            } else {
                                last_frame = now;
                            }
                        }
                    }
                    if assembly.needs_keyframe()
                        && now.duration_since(last_frame) > Duration::from_millis(500)
                        && now.duration_since(last_request) > Duration::from_millis(500)
                    {
                        let Some(peer) = connection.upgrade() else {
                            return;
                        };
                        let _ = peer
                            .write_rtcp(&[Box::new(PictureLossIndication {
                                sender_ssrc: 0,
                                media_ssrc: track.ssrc(),
                            })])
                            .await;
                        last_request = now;
                    }
                }
            });
            Box::pin(async {})
        }));
        for kind in [RTPCodecType::Video, RTPCodecType::Audio] {
            peer.add_transceiver_from_kind(
                kind,
                Some(RTCRtpTransceiverInit {
                    direction: RTCRtpTransceiverDirection::Recvonly,
                    send_encodings: Vec::new(),
                }),
            )
            .await?;
        }
        let channel = peer.create_data_channel(INPUT_CHANNEL, None).await?;
        let (opened, mut ready) = mpsc::channel(1);
        channel.on_open(Box::new(move || {
            Box::pin(async move {
                let _ = opened.try_send(());
            })
        }));
        let sdp = peer.gather(peer.create_offer(None).await?).await?;
        timeout(
            HANDSHAKE_TIMEOUT,
            protocol::write(
                &mut signaling,
                &Offer {
                    revision: REVISION,
                    sdp,
                },
            ),
        )
        .await??;
        let answer: Answer = timeout(
            HANDSHAKE_TIMEOUT + super::RTC_TIMEOUT,
            protocol::read(&mut signaling),
        )
        .await??;
        ensure!(
            answer.revision == REVISION,
            "unsupported signaling revision"
        );
        let format = answer.format.validate()?;
        let answer_sdp = RTCSessionDescription::answer(policy.validate(answer.sdp)?)?;
        let audio = sdp_has_opus(&answer_sdp, "sendonly")?;
        peer.set_remote_description(answer_sdp).await?;
        peer.ready().await?;
        timeout(super::RTC_TIMEOUT, ready.recv())
            .await?
            .context("input channel did not open")?;
        let internet = policy.internet().is_some();
        let connection_type = peer.connection_type(policy.internet()).await?;
        Ok(Self {
            peer,
            signaling: Lease::new(signaling, internet),
            channel,
            frames,
            stats,
            audio_packets: audio.then_some(audio_packets),
            format,
            control: answer.control,
            audio,
            connection_type,
        })
    }

    pub fn subscribe_stats(&self) -> watch::Receiver<Option<HostStats>> {
        self.stats.clone()
    }

    pub fn take_audio(&mut self) -> Option<mpsc::Receiver<Bytes>> {
        self.audio_packets.take()
    }

    pub async fn next_frame(&mut self) -> Result<Frame> {
        tokio::select! {
            _ = self.signaling.ended() => anyhow::bail!("host disconnected"),
            _ = self.peer.ended() => anyhow::bail!("WebRTC disconnected"),
            frame = self.frames.recv() => frame.context("video track closed"),
        }
    }

    pub async fn round_trip_time(&self) -> Option<Duration> {
        let report = timeout(Duration::from_millis(150), self.peer.get_stats())
            .await
            .ok()?;
        report.reports.values().find_map(|stats| match stats {
            StatsReportType::CandidatePair(pair)
                if pair.nominated && pair.current_round_trip_time > 0.0 =>
            {
                Duration::try_from_secs_f64(pair.current_round_trip_time).ok()
            }
            _ => None,
        })
    }

    pub async fn send_input(&self, input: Input) -> Result<()> {
        ensure!(self.control, "this device has view-only permission");
        ensure!(
            self.channel.ready_state() == RTCDataChannelState::Open,
            "input channel closed"
        );
        ensure!(
            self.channel.buffered_amount().await < 16 * 1024,
            "input channel congested"
        );
        timeout(
            Duration::from_secs(2),
            self.channel.send(&Bytes::from(input.encode()?)),
        )
        .await??;
        Ok(())
    }

    pub async fn close(mut self) -> Result<()> {
        if self.control {
            let _ = self.send_input(Input::Release).await;
        }
        self.signaling.close().await?;
        timeout(Duration::from_secs(3), self.peer.close()).await??;
        Ok(())
    }
}

async fn receive_audio(track: Arc<TrackRemote>, output: mpsc::Sender<Bytes>) {
    let mut last_sequence = None;
    loop {
        let packet = tokio::select! {
            _ = output.closed() => return,
            packet = track.read_rtp() => match packet {
                Ok((packet, _)) => packet,
                Err(_) => return,
            },
        };
        let sequence = packet.header.sequence_number;
        if !(1..=MAX_OPUS_BYTES).contains(&packet.payload.len())
            || last_sequence
                .is_some_and(|last| !(1..=i16::MAX as u16).contains(&sequence.wrapping_sub(last)))
        {
            continue;
        }
        last_sequence = Some(sequence);
        let _ = output.try_send(packet.payload);
    }
}
