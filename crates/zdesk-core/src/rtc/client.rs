use std::{future::Future, net::SocketAddr, sync::Arc, time::Duration};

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
    ClientProfile, ConnectionType, Frame, MAX_OPUS_BYTES, OPUS_CLOCK_RATE, OverlayTransport, Peer,
    PeerTransport,
    latency::Probe,
    lease::Lease,
    private_address, sdp_has_opus,
    video::{Assembly, Reorder},
};

#[derive(Debug)]
pub struct AudioPacket {
    pub encoded: Bytes,
    pub presentation_us: u64,
    pub capture_us: Option<u64>,
}

pub struct ClientSession {
    peer: Peer,
    signaling: Lease,
    channel: Arc<RTCDataChannel>,
    frames: mpsc::Receiver<Frame>,
    keyframe_request: mpsc::Sender<()>,
    stats: watch::Receiver<Option<HostStats>>,
    latency: Arc<Probe>,
    audio_packets: Option<mpsc::Receiver<AudioPacket>>,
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
        Self::connect_requested(address, identity, pinned, 0).await
    }

    pub async fn connect_requested(
        address: SocketAddr,
        identity: &Identity,
        pinned: CertificateDer<'static>,
        height: u16,
    ) -> Result<Self> {
        ensure!(private_address(address.ip()), "LAN address required");
        let signaling = signaling::connect(address, identity, pinned).await?;
        let local = signaling.get_ref().0.local_addr()?.ip();
        Self::negotiate(
            signaling,
            PeerTransport::Lan {
                local,
                remote: address.ip(),
            },
            height,
        )
        .await
    }

    pub async fn connect_profile(
        address: SocketAddr,
        identity: &Identity,
        profile: &str,
    ) -> Result<Self> {
        Self::connect_profile_requested(address, identity, profile, 0).await
    }

    pub async fn connect_profile_requested(
        address: SocketAddr,
        identity: &Identity,
        profile: &str,
        height: u16,
    ) -> Result<Self> {
        let profile = profile.trim();
        if !profile.starts_with('{') {
            return Self::connect_requested(
                address,
                identity,
                crate::identity::decode_certificate(profile)?,
                height,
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
            PeerTransport::Internet {
                local,
                options: &profile.internet.ice,
            },
            height,
        )
        .await
    }

    pub async fn connect_overlay(
        stream: impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
        identity: &Identity,
        pinned: CertificateDer<'static>,
        overlay: OverlayTransport,
    ) -> Result<Self> {
        Self::connect_overlay_requested(stream, identity, pinned, overlay, 0).await
    }

    pub async fn connect_overlay_requested(
        stream: impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
        identity: &Identity,
        pinned: CertificateDer<'static>,
        overlay: OverlayTransport,
        height: u16,
    ) -> Result<Self> {
        let signaling = signaling::connect_stream(stream, identity, pinned).await?;
        Self::negotiate(signaling, PeerTransport::Overlay(overlay), height).await
    }

    async fn negotiate(
        mut signaling: impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
        transport: PeerTransport<'_>,
        height: u16,
    ) -> Result<Self> {
        let policy = transport.policy();
        let mut peer = Peer::new(transport, true, height > 1080).await?;
        let (frame_tx, frames) = mpsc::channel(4);
        let (keyframe_request, pending_refresh) = mpsc::channel(1);
        let mut pending_refresh = Some(pending_refresh);
        let (audio_tx, audio_packets) = mpsc::channel(8);
        let (stats_tx, stats) = watch::channel(None::<HostStats>);
        let latency = Arc::new(Probe::default());
        let probe = Arc::clone(&latency);
        let mut stats_channel_seen = false;
        peer.on_data_channel(Box::new(move |channel| {
            if stats_channel_seen || channel.label() != STATS_CHANNEL {
                return Box::pin(async move {
                    let _ = channel.close().await;
                });
            }
            stats_channel_seen = true;
            probe.attach(&channel);
            let probe = Arc::clone(&probe);
            let sender = stats_tx.clone();
            channel.on_message(Box::new(move |message| {
                if !message.is_string
                    && !probe.receive(&message.data)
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
        peer.on_track(Box::new(move |track, receiver, _| {
            let capability = track.codec().capability;
            if capability.mime_type.eq_ignore_ascii_case("audio/opus") {
                if !audio_seen
                    && capability.clock_rate == OPUS_CLOCK_RATE
                    && capability.channels == 2
                {
                    audio_seen = true;
                    let output = audio_tx.clone();
                    tokio::spawn(async move {
                        let id = super::media_clock::extension_id(&receiver.get_parameters().await);
                        receive_audio(track, output, id).await;
                    });
                }
                return Box::pin(async {});
            }
            if track_seen || !capability.mime_type.eq_ignore_ascii_case("video/H264") {
                return Box::pin(async {});
            }
            track_seen = true;
            let mut refresh = pending_refresh
                .take()
                .expect("first video track owns refresh queue");
            let frames = frame_tx.clone();
            let connection = connection.clone();
            tokio::spawn(async move {
                let id = super::media_clock::extension_id(&receiver.get_parameters().await);
                let mut assembly = Assembly::default();
                let mut reorder = Reorder::default();
                let mut last_request: Option<Instant> = None;
                loop {
                    if frames.is_closed() {
                        return;
                    }
                    tokio::select! {
                        request = refresh.recv() => {
                            if request.is_none() { return; }
                            assembly.discard_until_keyframe();
                        }
                        packet = timeout(reorder.wait(), track.read_rtp()) => match packet {
                            Ok(Ok((packet, _))) => reorder.push(packet),
                            Ok(Err(_)) => return,
                            Err(_) => {}
                        }
                    }
                    let now = Instant::now();
                    while let Some(packet) = reorder.pop(now) {
                        let capture = super::media_clock::capture_us(&packet.header, id);
                        if let Some(mut frame) = assembly.push(packet) {
                            frame.capture_us = capture;
                            if frames.try_send(frame).is_err() {
                                assembly.discard_until_keyframe();
                            }
                        }
                    }
                    if assembly.needs_keyframe()
                        && last_request.is_none_or(|last| {
                            now.duration_since(last) >= Duration::from_millis(300)
                        })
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
                        last_request = Some(now);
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
        let sdp =
            super::resolution::offer(peer.gather(peer.create_offer(None).await?).await?, height)?;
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
        let connection_type = peer.connection_type(policy).await?;
        Ok(Self {
            peer,
            signaling: Lease::new(signaling, policy.uses_heartbeat()),
            channel,
            frames,
            keyframe_request,
            stats,
            latency,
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

    pub fn take_audio(&mut self) -> Option<mpsc::Receiver<AudioPacket>> {
        self.audio_packets.take()
    }

    pub async fn next_frame(&mut self) -> Result<Frame> {
        tokio::select! {
            result = self.signaling.ended() => {
                result.context("host disconnected")?;
                anyhow::bail!("host disconnected")
            },
            _ = self.peer.ended() => anyhow::bail!("WebRTC disconnected"),
            frame = self.frames.recv() => frame.context("video track closed"),
        }
    }

    pub fn request_keyframe(&self) {
        let _ = self.keyframe_request.try_send(());
    }

    pub fn round_trip_time(&self) -> impl Future<Output = Option<Duration>> + use<> {
        let latency = Arc::clone(&self.latency);
        async move { latency.measure().await }
    }

    pub async fn send_input(&self, input: Input) -> Result<()> {
        ensure!(self.control, "this device has view-only permission");
        ensure!(
            self.channel.ready_state() == RTCDataChannelState::Open,
            "input channel closed"
        );
        timeout(Duration::from_secs(2), async {
            ensure!(
                self.channel.buffered_amount().await < 16 * 1024,
                "input channel congested"
            );
            self.channel.send(&Bytes::from(input.encode()?)).await?;
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        Ok(())
    }

    pub async fn close(mut self) -> Result<()> {
        if self.control {
            let _ = timeout(Duration::from_millis(350), self.send_input(Input::Release)).await;
        }
        let signaling = self.signaling.close().await;
        timeout(Duration::from_secs(3), self.peer.close()).await??;
        signaling
    }
}

#[derive(Default)]
struct AudioTimeline {
    last: Option<(u16, u32)>,
    ticks: u64,
}

impl AudioTimeline {
    fn observe(&mut self, sequence: u16, timestamp: u32) -> Option<u64> {
        if let Some((last_sequence, last_timestamp)) = self.last {
            if !(1..=i16::MAX as u16).contains(&sequence.wrapping_sub(last_sequence)) {
                return None;
            }
            let elapsed = timestamp.wrapping_sub(last_timestamp);
            self.ticks += u64::from(if (1..=OPUS_CLOCK_RATE * 5).contains(&elapsed) {
                elapsed
            } else {
                OPUS_CLOCK_RATE / 50
            });
        }
        self.last = Some((sequence, timestamp));
        Some(self.ticks * 1_000_000 / u64::from(OPUS_CLOCK_RATE))
    }
}

async fn receive_audio(
    track: Arc<TrackRemote>,
    output: mpsc::Sender<AudioPacket>,
    extension: Option<u8>,
) {
    let mut clock = AudioTimeline::default();
    loop {
        let packet = tokio::select! {
            _ = output.closed() => return,
            packet = track.read_rtp() => match packet {
                Ok((packet, _)) => packet,
                Err(_) => return,
            },
        };
        if !(1..=MAX_OPUS_BYTES).contains(&packet.payload.len()) {
            continue;
        }
        if let Some(presentation_us) =
            clock.observe(packet.header.sequence_number, packet.header.timestamp)
        {
            let _ = output.try_send(AudioPacket {
                encoded: packet.payload,
                presentation_us,
                capture_us: super::media_clock::capture_us(&packet.header, extension),
            });
        }
    }
}

#[cfg(test)]
mod audio_tests {
    use super::*;

    #[test]
    fn audio_timeline_unwraps_and_preserves_gaps() {
        let mut timeline = AudioTimeline::default();
        let first = u32::MAX - 500;
        assert_eq!(timeline.observe(u16::MAX, first), Some(0));
        assert_eq!(timeline.observe(0, first.wrapping_add(960)), Some(20_000));
        assert_eq!(timeline.observe(0, first.wrapping_add(960)), None);
        assert_eq!(timeline.observe(3, first.wrapping_add(3840)), Some(80_000));
        assert_eq!(timeline.observe(2, first.wrapping_add(2880)), None);
        assert_eq!(timeline.observe(4, 12), Some(100_000));
    }
}
