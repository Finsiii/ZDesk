use std::{net::SocketAddr, sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use rustls::pki_types::CertificateDer;
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::timeout,
};
use tokio_rustls::server::TlsStream;
use webrtc::{
    data_channel::{RTCDataChannel, data_channel_state::RTCDataChannelState},
    peer_connection::sdp::session_description::RTCSessionDescription,
};

use super::{
    CandidatePolicy, ClientProfile, ConnectionType, IceOptions, OverlayTransport, Peer,
    PeerTransport, RTC_TIMEOUT, lease::Lease, private_address, workspace_stream::WorkspaceStream,
};
use crate::{
    identity::{Identity, decode_certificate},
    protocol::{self, Offer, REVISION},
    rendezvous::{self, Tunnel},
    signaling::{self, HANDSHAKE_TIMEOUT, WORKSPACE_ALPN, WORKSPACE_STREAM_ALPN},
};

pub const MAX_WORKSPACE_RECORD_BYTES: usize = 16 * 1024;
const QUEUE_RECORDS: usize = 8;
const WORKSPACE_CHANNEL: &str = "zdesk-workspace-v1";
const IO_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceAccess {
    pub metrics: bool,
    pub files: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub files_read_only: bool,
    pub terminal: bool,
    #[serde(default)]
    pub clipboard: bool,
}

impl WorkspaceAccess {
    pub fn has_any(self) -> bool {
        self.metrics || self.files || self.terminal || self.clipboard
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceAnswer {
    revision: u16,
    sdp: String,
    access: WorkspaceAccess,
}

pub struct WorkspaceSession {
    transport: Transport,
    pub access: WorkspaceAccess,
    pub connection_type: ConnectionType,
}

enum Transport {
    WebRtc(Box<WebRtcWorkspace>),
    Stream(WorkspaceStream),
}

struct WebRtcWorkspace {
    peer: Peer,
    channel: Arc<RTCDataChannel>,
    inbound: Inbound,
    lease_ended: watch::Receiver<bool>,
    end_lease: oneshot::Sender<()>,
    lease_worker: JoinHandle<Result<()>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StreamGrant {
    revision: u16,
    access: WorkspaceAccess,
}

impl WorkspaceSession {
    pub fn uses_tailnet_stream<S>(tls: &TlsStream<S>) -> bool {
        tls.get_ref().1.alpn_protocol() == Some(WORKSPACE_STREAM_ALPN)
    }

    pub async fn accept_tailnet_stream(
        mut tls: TlsStream<impl AsyncRead + AsyncWrite + Unpin + Send + 'static>,
        access: WorkspaceAccess,
    ) -> Result<Self> {
        ensure!(
            Self::uses_tailnet_stream(&tls),
            "workspace stream protocol required"
        );
        ensure!(access.has_any(), "no workspace capabilities granted");
        let grant = StreamGrant {
            revision: REVISION,
            access,
        };
        timeout(HANDSHAKE_TIMEOUT, protocol::write(&mut tls, &grant)).await??;
        Ok(Self::tailnet_stream(tls, access))
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub async fn connect_tailnet(
        node: &Arc<crate::tailscale::Node>,
        address: SocketAddr,
        identity: &Identity,
        pinned: CertificateDer<'static>,
        fast: bool,
    ) -> Result<Self> {
        let stream = node.connect_tailnet_once(address, fast).await?;
        let handshake = signaling::connect_with_protocol(
            stream,
            identity,
            pinned.clone(),
            WORKSPACE_STREAM_ALPN,
        )
        .await;
        let mut tls = match handshake {
            Ok(tls) => tls,
            Err(error) if legacy_overlay(&error) => {
                let (stream, overlay) = node.open_session_once(address, fast).await?;
                return Self::connect_overlay(stream, identity, pinned, overlay).await;
            }
            Err(error) => return Err(error),
        };
        let grant: StreamGrant = timeout(HANDSHAKE_TIMEOUT, protocol::read(&mut tls)).await??;
        ensure!(
            grant.revision == REVISION,
            "unsupported workspace stream revision"
        );
        ensure!(grant.access.has_any(), "no workspace capabilities granted");
        Ok(Self::tailnet_stream(tls, grant.access))
    }

    fn tailnet_stream(
        tls: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
        access: WorkspaceAccess,
    ) -> Self {
        Self {
            transport: Transport::Stream(WorkspaceStream::new(tls)),
            access,
            connection_type: ConnectionType::Tailscale,
        }
    }

    pub fn transport_name(&self) -> &'static str {
        match self.transport {
            Transport::WebRtc(_) => "webrtc",
            Transport::Stream(_) => "tls_stream",
        }
    }

    pub async fn accept(tls: TlsStream<TcpStream>, access: WorkspaceAccess) -> Result<Self> {
        let tcp = tls.get_ref().0;
        let local = tcp.local_addr()?.ip();
        let remote = tcp.peer_addr()?.ip();
        ensure!(
            tls.get_ref().1.alpn_protocol() == Some(WORKSPACE_ALPN),
            "workspace signaling protocol required"
        );
        Self::accept_with(tls, PeerTransport::Lan { local, remote }, access).await
    }

    pub async fn accept_internet(
        tls: TlsStream<Tunnel>,
        access: WorkspaceAccess,
        ice: &IceOptions,
    ) -> Result<Self> {
        let local = tls.get_ref().0.get_ref().0.local_addr()?.ip();
        ensure!(
            tls.get_ref().1.alpn_protocol() == Some(WORKSPACE_ALPN),
            "workspace signaling protocol required"
        );
        Self::accept_with(
            tls,
            PeerTransport::Internet {
                local,
                options: ice,
            },
            access,
        )
        .await
    }

    pub async fn accept_overlay(
        tls: TlsStream<impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static>,
        access: WorkspaceAccess,
        overlay: OverlayTransport,
    ) -> Result<Self> {
        ensure!(
            tls.get_ref().1.alpn_protocol() == Some(WORKSPACE_ALPN),
            "workspace signaling protocol required"
        );
        Self::accept_with(tls, PeerTransport::Overlay(overlay), access).await
    }

    async fn accept_with(
        mut tls: impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
        transport: PeerTransport<'_>,
        access: WorkspaceAccess,
    ) -> Result<Self> {
        let policy = transport.policy();
        ensure!(access.has_any(), "no workspace capabilities granted");
        let offer: Offer = timeout(HANDSHAKE_TIMEOUT, protocol::read(&mut tls)).await??;
        ensure!(offer.revision == REVISION, "unsupported workspace revision");
        let description = RTCSessionDescription::offer(policy.validate(offer.sdp)?)?;
        ensure_data_only(&description)?;

        let mut peer = Peer::workspace(transport).await?;
        let (events, mut inbound) = ChannelEvents::new();
        let (accepted, pending) = oneshot::channel();
        let mut accepted = Some(accepted);
        peer.on_data_channel(Box::new(move |channel| {
            if channel.label() == WORKSPACE_CHANNEL
                && channel.ordered()
                && channel.max_retransmits().is_none()
                && channel.max_packet_lifetime().is_none()
                && let Some(accepted) = accepted.take()
            {
                let _ = accepted.send(events.attach(channel));
            } else {
                events.reject(&channel);
            }
            Box::pin(async {})
        }));
        peer.set_remote_description(description).await?;
        let sdp = peer.gather(peer.create_answer(None).await?).await?;
        timeout(
            HANDSHAKE_TIMEOUT,
            protocol::write(
                &mut tls,
                &WorkspaceAnswer {
                    revision: REVISION,
                    sdp,
                    access,
                },
            ),
        )
        .await??;
        let channel = timeout(RTC_TIMEOUT, async {
            peer.ready().await?;
            let channel = tokio::select! {
                biased;
                _ = inbound.closed.wait_for(|value| *value) => anyhow::bail!("invalid workspace channel"),
                result = pending => result.context("workspace channel did not arrive")?,
            };
            channel.opened(&mut inbound).await
        })
        .await
        .context("workspace channel establishment timed out")??;
        Self::established(tls, peer, channel, inbound, policy, access).await
    }

    pub async fn connect_profile(
        address: SocketAddr,
        identity: &Identity,
        profile: &str,
    ) -> Result<Self> {
        let profile = profile.trim();
        if !profile.starts_with('{') {
            ensure!(private_address(address.ip()), "LAN address required");
            let tls = signaling::connect_tcp(
                address,
                identity,
                decode_certificate(profile)?,
                WORKSPACE_ALPN,
            )
            .await?;
            let local = tls.get_ref().0.local_addr()?.ip();
            return Self::connect_with(
                tls,
                PeerTransport::Lan {
                    local,
                    remote: address.ip(),
                },
            )
            .await;
        }

        ensure!(
            address.is_ipv4(),
            "Internet sessions currently require IPv4"
        );
        let profile = ClientProfile::parse(profile)?;
        let pin = decode_certificate(&profile.host_certificate)?;
        let tunnel = rendezvous::join(address, identity, profile.internet.pin()?, &pin).await?;
        let local = tunnel.get_ref().0.local_addr()?.ip();
        let tls = signaling::connect_with_protocol(tunnel, identity, pin, WORKSPACE_ALPN).await?;
        Self::connect_with(
            tls,
            PeerTransport::Internet {
                local,
                options: &profile.internet.ice,
            },
        )
        .await
    }

    pub async fn connect_overlay(
        stream: impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
        identity: &Identity,
        pinned: CertificateDer<'static>,
        overlay: OverlayTransport,
    ) -> Result<Self> {
        let tls =
            signaling::connect_with_protocol(stream, identity, pinned, WORKSPACE_ALPN).await?;
        Self::connect_with(tls, PeerTransport::Overlay(overlay)).await
    }

    async fn connect_with(
        mut tls: impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
        transport: PeerTransport<'_>,
    ) -> Result<Self> {
        let policy = transport.policy();
        let mut peer = Peer::workspace(transport).await?;
        let (events, mut inbound) = ChannelEvents::new();
        let channel = events.attach(peer.create_data_channel(WORKSPACE_CHANNEL, None).await?);
        peer.on_data_channel(Box::new(move |channel| {
            events.reject(&channel);
            Box::pin(async {})
        }));
        let sdp = peer.gather(peer.create_offer(None).await?).await?;
        timeout(
            HANDSHAKE_TIMEOUT,
            protocol::write(
                &mut tls,
                &Offer {
                    revision: REVISION,
                    sdp,
                },
            ),
        )
        .await??;
        let answer: WorkspaceAnswer =
            timeout(HANDSHAKE_TIMEOUT + RTC_TIMEOUT, protocol::read(&mut tls)).await??;
        ensure!(
            answer.revision == REVISION,
            "unsupported workspace revision"
        );
        ensure!(answer.access.has_any(), "no workspace capabilities granted");
        let description = RTCSessionDescription::answer(policy.validate(answer.sdp)?)?;
        ensure_data_only(&description)?;
        peer.set_remote_description(description).await?;
        let channel = timeout(RTC_TIMEOUT, async {
            peer.ready().await?;
            channel.opened(&mut inbound).await
        })
        .await
        .context("workspace channel establishment timed out")??;
        Self::established(tls, peer, channel, inbound, policy, answer.access).await
    }

    async fn established(
        tls: impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
        peer: Peer,
        channel: Arc<RTCDataChannel>,
        inbound: Inbound,
        policy: CandidatePolicy<'_>,
        access: WorkspaceAccess,
    ) -> Result<Self> {
        let connection_type = peer.connection_type(policy).await?;
        let (end_lease, stop) = oneshot::channel();
        let (ended, lease_ended) = watch::channel(false);
        let mut lease = Lease::new(tls, policy.uses_heartbeat());
        let lease_worker = tokio::spawn(async move {
            let result = tokio::select! {
                _ = stop => lease.close().await,
                _ = lease.ended() => Ok(()),
            };
            ended.send_replace(true);
            result
        });
        Ok(Self {
            transport: Transport::WebRtc(Box::new(WebRtcWorkspace {
                peer,
                channel,
                inbound,
                lease_ended,
                end_lease,
                lease_worker,
            })),
            access,
            connection_type,
        })
    }

    pub async fn send(&self, record: &[u8]) -> Result<()> {
        ensure!(valid_size(record), "invalid workspace record size");
        match &self.transport {
            Transport::WebRtc(peer) => peer.send(record).await,
            Transport::Stream(stream) => stream.send(record).await,
        }
    }

    pub async fn receive(&mut self) -> Result<Bytes> {
        match &mut self.transport {
            Transport::WebRtc(peer) => peer.receive().await,
            Transport::Stream(stream) => stream.receive().await,
        }
    }

    pub fn lease_status(&self) -> watch::Receiver<bool> {
        match &self.transport {
            Transport::WebRtc(peer) => peer.lease_ended.clone(),
            Transport::Stream(stream) => stream.ended.clone(),
        }
    }

    pub async fn close(self) -> Result<()> {
        match self.transport {
            Transport::WebRtc(peer) => peer.close().await,
            Transport::Stream(stream) => stream.close().await,
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn legacy_overlay(error: &anyhow::Error) -> bool {
    // Older pairing listeners close the socket upon receiving an unrecognized ALPN.
    error.downcast_ref::<std::io::Error>().is_some_and(|error| {
        error.kind() == std::io::ErrorKind::UnexpectedEof
            || matches!(
                error
                    .get_ref()
                    .and_then(|cause| cause.downcast_ref::<rustls::Error>()),
                Some(rustls::Error::AlertReceived(
                    rustls::AlertDescription::NoApplicationProtocol
                ))
            )
    })
}

impl WebRtcWorkspace {
    async fn send(&self, record: &[u8]) -> Result<()> {
        ensure!(
            !*self.lease_ended.borrow()
                && !*self.inbound.closed.borrow()
                && self.channel.ready_state() == RTCDataChannelState::Open,
            "workspace session closed"
        );
        timeout(IO_TIMEOUT, async {
            ensure!(
                self.channel.buffered_amount().await
                    <= QUEUE_RECORDS * MAX_WORKSPACE_RECORD_BYTES - record.len(),
                "workspace channel congested"
            );
            self.channel.send(&Bytes::copy_from_slice(record)).await?;
            Ok(())
        })
        .await
        .context("workspace send stalled")?
    }

    async fn receive(&mut self) -> Result<Bytes> {
        tokio::select! {
            biased;
            _ = self.lease_ended.wait_for(|value| *value) => anyhow::bail!("workspace signaling lease closed"),
            _ = self.peer.ended() => anyhow::bail!("workspace peer disconnected"),
            _ = self.inbound.closed.wait_for(|value| *value) => anyhow::bail!("workspace channel closed or invalid"),
            record = self.inbound.records.recv() => record.context("workspace channel closed"),
        }
    }

    async fn close(self) -> Result<()> {
        let _ = self.end_lease.send(());
        let (lease, peer) = tokio::join!(self.lease_worker, timeout(IO_TIMEOUT, self.peer.close()));
        lease??;
        peer??;
        Ok(())
    }
}

struct ChannelEvents {
    records: mpsc::Sender<Bytes>,
    closed: watch::Sender<bool>,
}

struct Inbound {
    records: mpsc::Receiver<Bytes>,
    closed: watch::Receiver<bool>,
}

impl ChannelEvents {
    fn new() -> (Self, Inbound) {
        let (records, incoming) = mpsc::channel(QUEUE_RECORDS);
        let (closed, state) = watch::channel(false);
        (
            Self { records, closed },
            Inbound {
                records: incoming,
                closed: state,
            },
        )
    }

    fn attach(&self, channel: Arc<RTCDataChannel>) -> PendingChannel {
        let sender = self.records.clone();
        let closed = self.closed.clone();
        channel.on_message(Box::new(move |message| {
            if !*closed.borrow()
                && (message.is_string
                    || !valid_size(&message.data)
                    || sender.try_send(message.data).is_err())
            {
                closed.send_replace(true);
            }
            Box::pin(async {})
        }));
        let closed = self.closed.clone();
        channel.on_close(Box::new(move || {
            closed.send_replace(true);
            Box::pin(async {})
        }));
        let (opened, ready) = oneshot::channel();
        channel.on_open(Box::new(move || {
            let _ = opened.send(());
            Box::pin(async {})
        }));
        PendingChannel { channel, ready }
    }

    fn reject(&self, channel: &Arc<RTCDataChannel>) {
        self.closed.send_replace(true);
        let handle = Arc::downgrade(channel);
        channel.on_open(Box::new(move || {
            Box::pin(async move {
                if let Some(channel) = handle.upgrade() {
                    let _ = channel.close().await;
                }
            })
        }));
    }
}

struct PendingChannel {
    channel: Arc<RTCDataChannel>,
    ready: oneshot::Receiver<()>,
}

impl PendingChannel {
    async fn opened(self, inbound: &mut Inbound) -> Result<Arc<RTCDataChannel>> {
        tokio::select! {
            biased;
            _ = inbound.closed.wait_for(|value| *value) => anyhow::bail!("invalid workspace channel"),
            result = self.ready => {
                result.context("workspace channel did not open")?;
                Ok(self.channel)
            }
        }
    }
}

fn valid_size(record: &[u8]) -> bool {
    (1..=MAX_WORKSPACE_RECORD_BYTES).contains(&record.len())
}

fn ensure_data_only(description: &RTCSessionDescription) -> Result<()> {
    let parsed = description.unmarshal()?;
    let [section] = parsed.media_descriptions.as_slice() else {
        anyhow::bail!("workspace requires a single data-only SDP section");
    };
    let media = &section.media_name;
    ensure!(
        media.media == "application"
            && (1..=65_535).contains(&media.port.value)
            && media.port.range.is_none()
            && media.protos == ["UDP", "DTLS", "SCTP"]
            && media.formats == ["webrtc-datachannel"],
        "workspace rejects SDP media tracks"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signaling::{SessionGrant, SignalingServer, WorkspaceTrust};

    #[tokio::test]
    async fn overlay_stream_uses_pinned_tls_and_preserves_record_boundaries() -> Result<()> {
        let host = Identity::generate()?;
        let client = Identity::generate()?;
        let access = WorkspaceAccess {
            terminal: true,
            ..Default::default()
        };
        let server = SignalingServer::with_workspace(
            &host,
            vec![],
            vec![WorkspaceTrust {
                certificate: decode_certificate(&client.public())?,
                access,
            }],
        )?;
        let (left, right) = tokio::io::duplex(257);
        let accept = async {
            let (tls, grant) = server.accept_overlay(left).await?;
            assert_eq!(grant, SessionGrant::Workspace { access });
            WorkspaceSession::accept_tailnet_stream(tls, access).await
        };
        let connect = async {
            let mut tls = signaling::connect_with_protocol(
                right,
                &client,
                decode_certificate(&host.public())?,
                WORKSPACE_STREAM_ALPN,
            )
            .await?;
            let grant: StreamGrant = protocol::read(&mut tls).await?;
            assert_eq!(grant.revision, REVISION);
            assert_eq!(grant.access, access);
            Ok(WorkspaceSession::tailnet_stream(tls, grant.access))
        };
        let (mut host, mut client) = tokio::try_join!(accept, connect)?;
        let payload = vec![42; MAX_WORKSPACE_RECORD_BYTES];
        assert!(
            client
                .send(&[0; MAX_WORKSPACE_RECORD_BYTES + 1])
                .await
                .is_err()
        );
        client.send(b"poll").await?;
        client.send(&payload).await?;
        assert_eq!(host.receive().await?.as_ref(), b"poll");
        assert_eq!(host.receive().await?.as_ref(), payload);
        host.send(b"response").await?;
        assert_eq!(client.receive().await?.as_ref(), b"response");
        client.close().await?;
        assert!(host.receive().await.is_err());
        assert!(*host.lease_status().borrow());
        host.close().await
    }

    #[tokio::test]
    async fn native_signaling_never_negotiates_the_tailnet_stream() -> Result<()> {
        let host = Identity::generate()?;
        let client = Identity::generate()?;
        let server = SignalingServer::with_workspace(
            &host,
            vec![],
            vec![WorkspaceTrust {
                certificate: decode_certificate(&client.public())?,
                access: WorkspaceAccess {
                    terminal: true,
                    ..Default::default()
                },
            }],
        )?;
        let (left, right) = tokio::io::duplex(4096);
        let (server, client) = tokio::join!(
            server.accept_session_stream(left),
            signaling::connect_with_protocol(
                right,
                &client,
                decode_certificate(&host.public())?,
                WORKSPACE_STREAM_ALPN,
            ),
        );
        assert!(server.is_err() && client.is_err());
        Ok(())
    }

    #[test]
    fn workspace_declines_sdp_with_media_or_extra_data_sections() -> Result<()> {
        let preamble = "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\n";
        let data = "m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=sctp-port:5000\r\n";
        let video = "m=video 9 UDP/TLS/RTP/SAVPF 102\r\n";
        let audio = "m=audio 0 UDP/TLS/RTP/SAVPF 111\r\n";
        ensure_data_only(&RTCSessionDescription::offer(format!("{preamble}{data}"))?)?;
        for tracks in [
            video.to_owned(),
            format!("{data}{audio}"),
            format!("{data}{data}"),
        ] {
            let description = RTCSessionDescription::offer(format!("{preamble}{tracks}"))?;
            assert!(ensure_data_only(&description).is_err());
        }
        Ok(())
    }
}
