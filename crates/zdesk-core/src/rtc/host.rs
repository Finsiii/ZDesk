use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    sync::watch,
    time::timeout,
};
use tokio_rustls::server::TlsStream;
use webrtc::{
    data_channel::{
        RTCDataChannel, data_channel_init::RTCDataChannelInit,
        data_channel_state::RTCDataChannelState,
    },
    media::Sample,
    peer_connection::sdp::session_description::RTCSessionDescription,
    rtcp::{
        payload_feedbacks::picture_loss_indication::PictureLossIndication,
        receiver_report::ReceiverReport,
    },
    rtp::{
        codecs::h264::H264Payloader,
        packetizer::{Packetizer, new_packetizer},
        sequence::new_random_sequencer,
    },
    rtp_transceiver::{
        RTCRtpTransceiverInit, rtp_transceiver_direction::RTCRtpTransceiverDirection,
    },
    track::track_local::{
        TrackLocal, TrackLocalWriter, track_local_static_rtp::TrackLocalStaticRTP,
        track_local_static_sample::TrackLocalStaticSample,
    },
};

use crate::{
    input_queue::InputQueue,
    protocol::{
        self, Answer, HostStats, INPUT_CHANNEL, Input, Offer, REVISION, STATS_CHANNEL, VideoFormat,
    },
    rendezvous::Tunnel,
    signaling::HANDSHAKE_TIMEOUT,
};

use super::{
    ConnectionType, IceOptions, MAX_OPUS_BYTES, OverlayTransport, Peer, PeerTransport,
    VIDEO_CLOCK_RATE, codec, lease::Lease, opus, sdp_has_opus, video::MAX_ACCESS_UNIT,
};

const RTP_MTU: usize = 1184;
const NANOS_PER_SECOND: u128 = Duration::from_secs(1).as_nanos();

pub struct HostSession {
    peer: Peer,
    signaling: Lease,
    track: Arc<TrackLocalStaticRTP>,
    audio: Option<Arc<TrackLocalStaticSample>>,
    packetizer: Box<dyn Packetizer + Send + Sync>,
    fractional_ticks: Option<u128>,
    input: Arc<InputQueue>,
    input_closed: watch::Receiver<bool>,
    picture_lost: watch::Receiver<u64>,
    packet_loss: watch::Receiver<Option<u8>>,
    stats: Option<watch::Sender<Bytes>>,
    pub connection_type: ConnectionType,
    pub format: VideoFormat,
}

impl HostSession {
    pub async fn accept(
        signaling: TlsStream<TcpStream>,
        format: VideoFormat,
        control: bool,
    ) -> Result<Self> {
        Self::accept_with_audio(signaling, format, control, false).await
    }

    pub async fn accept_with_audio(
        signaling: TlsStream<TcpStream>,
        format: VideoFormat,
        control: bool,
        audio: bool,
    ) -> Result<Self> {
        let tcp = signaling.get_ref().0;
        let local = tcp.local_addr()?.ip();
        let remote = tcp.peer_addr()?.ip();
        Self::negotiate(
            signaling,
            format,
            control,
            audio,
            PeerTransport::Lan { local, remote },
        )
        .await
    }

    pub async fn accept_internet(
        signaling: TlsStream<Tunnel>,
        format: VideoFormat,
        control: bool,
        ice: &IceOptions,
    ) -> Result<Self> {
        Self::accept_internet_with_audio(signaling, format, control, false, ice).await
    }

    pub async fn accept_internet_with_audio(
        signaling: TlsStream<Tunnel>,
        format: VideoFormat,
        control: bool,
        audio: bool,
        ice: &IceOptions,
    ) -> Result<Self> {
        let local = signaling.get_ref().0.get_ref().0.local_addr()?.ip();
        Self::negotiate(
            signaling,
            format,
            control,
            audio,
            PeerTransport::Internet {
                local,
                options: ice,
            },
        )
        .await
    }

    pub async fn accept_overlay(
        signaling: TlsStream<impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static>,
        format: VideoFormat,
        control: bool,
        audio: bool,
        overlay: OverlayTransport,
    ) -> Result<Self> {
        Self::negotiate(
            signaling,
            format,
            control,
            audio,
            PeerTransport::Overlay(overlay),
        )
        .await
    }

    async fn negotiate(
        mut signaling: impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
        format: VideoFormat,
        control: bool,
        audio: bool,
        transport: PeerTransport<'_>,
    ) -> Result<Self> {
        let policy = transport.policy();
        let offer: Offer = timeout(HANDSHAKE_TIMEOUT, protocol::read(&mut signaling)).await??;
        ensure!(offer.revision == REVISION, "unsupported signaling revision");
        let format = super::resolution::select(&offer.sdp, format)?;
        let offer = RTCSessionDescription::offer(policy.validate(offer.sdp)?)?;
        let audio = audio && sdp_has_opus(&offer, "recvonly")?;
        let mut peer = Peer::new(transport, audio, format.is_large()).await?;
        let track = Arc::new(TrackLocalStaticRTP::new(
            codec(format.is_large()),
            "desktop".into(),
            "zdesk".into(),
        ));
        let sender = peer
            .add_track(Arc::clone(&track) as Arc<dyn TrackLocal + Send + Sync>)
            .await?;
        let (picture_tx, picture_lost) = watch::channel(0u64);
        let (loss_tx, packet_loss) = watch::channel(None);
        tokio::spawn(async move {
            let mut last_sequence = None;
            while let Ok((packets, _)) = sender.read_rtcp().await {
                if packets
                    .iter()
                    .any(|p| p.as_any().is::<PictureLossIndication>())
                {
                    picture_tx.send_modify(|count| *count = count.wrapping_add(1));
                }
                let reports = packets
                    .iter()
                    .filter_map(|packet| packet.as_any().downcast_ref::<ReceiverReport>());
                let ssrc = sender
                    .get_parameters()
                    .await
                    .encodings
                    .first()
                    .map(|encoding| encoding.ssrc);
                for report in reports.flat_map(|packet| &packet.reports) {
                    if Some(report.ssrc) == ssrc
                        && Some(report.last_sequence_number) != last_sequence
                    {
                        last_sequence = Some(report.last_sequence_number);
                        loss_tx.send_replace(Some(report.fraction_lost));
                    }
                }
            }
        });
        let audio = if audio {
            let track = Arc::new(TrackLocalStaticSample::new(
                opus(),
                "system-audio".into(),
                "zdesk".into(),
            ));
            let transceiver = peer
                .add_transceiver_from_track(
                    Arc::clone(&track) as Arc<dyn TrackLocal + Send + Sync>,
                    Some(RTCRtpTransceiverInit {
                        direction: RTCRtpTransceiverDirection::Sendonly,
                        send_encodings: Vec::new(),
                    }),
                )
                .await?;
            let sender = transceiver.sender().await;
            tokio::spawn(async move { while sender.read_rtcp().await.is_ok() {} });
            Some(track)
        } else {
            None
        };
        let input = Arc::new(InputQueue::default());
        let input_tx = input.clone();
        let (closed_tx, input_closed) = watch::channel(false);
        let mut input_channel_seen = false;
        peer.on_data_channel(Box::new(move |channel| {
            if input_channel_seen || channel.label() != INPUT_CHANNEL {
                return Box::pin(async move {
                    let _ = channel.close().await;
                });
            }
            input_channel_seen = true;
            let closed = closed_tx.clone();
            channel.on_close(Box::new(move || {
                closed.send_replace(true);
                Box::pin(async {})
            }));
            let sender = input_tx.clone();
            let closed = closed_tx.clone();
            channel.on_message(Box::new(move |message| {
                if control && !*closed.borrow() {
                    match Input::decode(&message.data) {
                        Ok(input) if sender.push(input) => {}
                        _ => {
                            closed.send_replace(true);
                        }
                    }
                }
                Box::pin(async {})
            }));
            Box::pin(async {})
        }));
        peer.set_remote_description(offer).await?;
        let stats = peer
            .create_data_channel(
                STATS_CHANNEL,
                Some(RTCDataChannelInit {
                    ordered: Some(false),
                    max_retransmits: Some(0),
                    ..Default::default()
                }),
            )
            .await
            .ok()
            .map(stats_writer);
        let answer = peer.create_answer(None).await?;
        let audio = if audio.is_some() && sdp_has_opus(&answer, "sendonly")? {
            audio
        } else {
            None
        };
        let sdp = peer.gather(answer).await?;
        timeout(
            HANDSHAKE_TIMEOUT,
            protocol::write(
                &mut signaling,
                &Answer {
                    revision: REVISION,
                    sdp,
                    format,
                    control,
                },
            ),
        )
        .await??;
        peer.ready().await?;
        let connection_type = peer.connection_type(policy).await?;
        Ok(Self {
            peer,
            signaling: Lease::new(signaling, policy.uses_heartbeat()),
            track,
            audio,
            packetizer: Box::new(new_packetizer(
                RTP_MTU,
                0,
                0,
                Box::<H264Payloader>::default(),
                Box::new(new_random_sequencer()),
                VIDEO_CLOCK_RATE,
            )),
            fractional_ticks: None,
            input,
            input_closed,
            picture_lost,
            packet_loss,
            stats,
            connection_type,
            format,
        })
    }

    pub async fn send_frame(&mut self, encoded: Bytes, since_previous: Duration) -> Result<()> {
        self.send_frame_at(encoded, since_previous, None).await
    }

    pub fn subscribe_packet_loss(&self) -> watch::Receiver<Option<u8>> {
        self.packet_loss.clone()
    }

    pub async fn send_frame_at(
        &mut self,
        encoded: Bytes,
        since_previous: Duration,
        capture_us: Option<u64>,
    ) -> Result<()> {
        ensure!(
            encoded.len() <= MAX_ACCESS_UNIT,
            "encoded frame exceeds limit"
        );
        timeout(Duration::from_secs(2), async {
            if self.track.all_binding_paused().await {
                return Ok(());
            }
            if let Some(remainder) = &mut self.fractional_ticks {
                let ticks = since_previous.as_nanos() * u128::from(VIDEO_CLOCK_RATE) + *remainder;
                self.packetizer
                    .skip_samples((ticks / NANOS_PER_SECOND) as u32);
                *remainder = ticks % NANOS_PER_SECOND;
            } else {
                self.fractional_ticks = Some(0);
            }
            let extension = capture_us.and_then(super::media_clock::extension);
            for packet in self.packetizer.packetize(&encoded, 0)? {
                if packet.header.marker
                    && let Some(extension) = &extension
                {
                    self.track
                        .write_rtp_with_extensions(&packet, std::slice::from_ref(extension))
                        .await?;
                } else {
                    self.track.write_rtp(&packet).await?;
                }
            }
            Ok(())
        })
        .await
        .context("RTP send stalled")?
    }

    pub fn take_keyframe_request(&mut self) -> bool {
        self.picture_lost.has_changed().unwrap_or(false)
            && *self.picture_lost.borrow_and_update() > 0
    }

    pub fn has_audio(&self) -> bool {
        self.audio.is_some()
    }

    pub async fn send_audio(&self, encoded: Bytes) -> Result<()> {
        self.send_audio_with_gap(encoded, 0).await
    }

    pub async fn send_audio_with_gap(&self, encoded: Bytes, skipped: u16) -> Result<()> {
        self.send_audio_at(encoded, skipped, None).await
    }

    pub async fn send_audio_at(
        &self,
        encoded: Bytes,
        skipped: u16,
        capture_us: Option<u64>,
    ) -> Result<()> {
        ensure!(skipped <= 250, "invalid Opus send gap");
        ensure!(
            (1..=MAX_OPUS_BYTES).contains(&encoded.len()),
            "invalid Opus payload length"
        );
        let track = self.audio.as_ref().context("audio is not negotiated")?;
        let extension = capture_us.and_then(super::media_clock::extension);
        timeout(
            Duration::from_secs(1),
            track.write_sample_with_extensions(
                &Sample {
                    data: encoded,
                    duration: Duration::from_millis(20),
                    prev_dropped_packets: skipped,
                    ..Default::default()
                },
                extension.as_slice(),
            ),
        )
        .await
        .context("Opus RTP send stalled")??;
        Ok(())
    }

    pub fn send_stats(&self, stats: &HostStats) {
        if let Some(sender) = &self.stats
            && !sender.is_closed()
            && let Ok(record) = stats.encode()
        {
            let _ = sender.send(Bytes::from(record));
        }
    }

    pub async fn activity(&mut self) -> Result<Input> {
        tokio::select! {
            biased;
            result = self.signaling.ended() => {
                result.context("signaling lease closed")?;
                anyhow::bail!("signaling lease closed")
            },
            _ = self.peer.ended() => anyhow::bail!("WebRTC disconnected"),
            _ = self.input_closed.wait_for(|value| *value) => anyhow::bail!("input channel closed or invalid"),
            input = self.input.recv() => input,
        }
    }
}

fn stats_writer(channel: Arc<RTCDataChannel>) -> watch::Sender<Bytes> {
    super::latency::respond(&channel);
    let (sender, mut samples) = watch::channel(Bytes::new());
    tokio::spawn(async move {
        while samples.changed().await.is_ok() {
            let sample = samples.borrow_and_update().clone();
            match channel.ready_state() {
                RTCDataChannelState::Open => {
                    let _ = timeout(Duration::from_millis(100), async {
                        if channel.buffered_amount().await == 0 {
                            channel.send(&sample).await?;
                        }
                        Ok::<(), webrtc::Error>(())
                    })
                    .await;
                }
                RTCDataChannelState::Closing | RTCDataChannelState::Closed => break,
                _ => {}
            }
        }
    });
    sender
}
