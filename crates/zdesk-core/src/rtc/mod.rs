mod client;
mod host;
mod internet;
mod latency;
mod lease;
mod media_clock;
mod overlay;
mod resolution;
mod video;
mod workspace;
mod workspace_stream;

use std::{net::IpAddr, ops::Deref, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use serde::Serialize;
use tokio::{sync::watch, time::timeout};
use webrtc::{
    api::{
        APIBuilder, interceptor_registry::register_default_interceptors, media_engine::MediaEngine,
        setting_engine::SettingEngine,
    },
    ice::{mdns::MulticastDnsMode, network_type::NetworkType},
    ice_transport::ice_candidate_type::RTCIceCandidateType,
    interceptor::registry::Registry,
    peer_connection::{
        RTCPeerConnection, configuration::RTCConfiguration,
        peer_connection_state::RTCPeerConnectionState,
        policy::ice_transport_policy::RTCIceTransportPolicy,
        sdp::session_description::RTCSessionDescription,
    },
    rtp_transceiver::{
        RTCPFeedback,
        rtp_codec::{
            RTCRtpCodecCapability, RTCRtpCodecParameters, RTCRtpHeaderExtensionCapability,
            RTPCodecType,
        },
    },
};

use crate::protocol::MAX_DATA_BYTES;
use overlay::OverlayMux;

pub use client::{AudioPacket, ClientSession};
pub use host::HostSession;
pub use internet::{ClientProfile, IceOptions, Internet, MAX_PROFILE_BYTES};
pub use overlay::OverlayTransport;
pub use video::Frame;
pub use workspace::{MAX_WORKSPACE_RECORD_BYTES, WorkspaceAccess, WorkspaceSession};

const RTC_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug)]
pub struct MediaPathUnavailable;

impl std::fmt::Display for MediaPathUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Could not establish the authenticated media path")
    }
}

impl std::error::Error for MediaPathUnavailable {}
const VIDEO_CLOCK_RATE: u32 = 90_000;
const OPUS_CLOCK_RATE: u32 = 48_000;
const MAX_OPUS_BYTES: usize = 1275;

pub fn private_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_loopback(),
    }
}

fn codec(large: bool) -> RTCRtpCodecCapability {
    let level = if large { "33" } else { "2a" };
    RTCRtpCodecCapability {
        mime_type: "video/H264".into(),
        clock_rate: VIDEO_CLOCK_RATE,
        sdp_fmtp_line: format!(
            "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e0{level}"
        ),
        rtcp_feedback: vec![
            RTCPFeedback {
                typ: "nack".into(),
                parameter: String::new(),
            },
            RTCPFeedback {
                typ: "nack".into(),
                parameter: "pli".into(),
            },
        ],
        ..Default::default()
    }
}

fn opus() -> RTCRtpCodecCapability {
    RTCRtpCodecCapability {
        mime_type: "audio/opus".into(),
        clock_rate: OPUS_CLOCK_RATE,
        channels: 2,
        sdp_fmtp_line: "minptime=10;useinbandfec=1;stereo=1".into(),
        ..Default::default()
    }
}

fn sdp_has_opus(description: &RTCSessionDescription, direction: &str) -> Result<bool> {
    let sdp = description.unmarshal()?;
    Ok(sdp.media_descriptions.iter().any(|section| {
        section.media_name.media == "audio"
            && section.media_name.port.value > 0
            && section.attribute(direction).is_some()
            && section.attributes.iter().any(|attribute| {
                attribute.key == "rtpmap"
                    && attribute.value.as_ref().is_some_and(|value| {
                        let mut parts = value.split_ascii_whitespace();
                        let Some(payload) = parts.next() else {
                            return false;
                        };
                        section
                            .media_name
                            .formats
                            .iter()
                            .any(|format| format == payload)
                            && parts
                                .next()
                                .is_some_and(|codec| codec.eq_ignore_ascii_case("opus/48000/2"))
                            && parts.next().is_none()
                    })
            })
    }))
}

struct Peer {
    connection: Arc<RTCPeerConnection>,
    state: watch::Receiver<RTCPeerConnectionState>,
    overlay: Option<OverlayMux>,
}

impl Peer {
    async fn new(transport: PeerTransport<'_>, audio: bool, large: bool) -> Result<Self> {
        let mut media = MediaEngine::default();
        media.register_codec(
            RTCRtpCodecParameters {
                capability: codec(large),
                payload_type: 102,
                ..Default::default()
            },
            RTPCodecType::Video,
        )?;
        if audio {
            media.register_codec(
                RTCRtpCodecParameters {
                    capability: opus(),
                    payload_type: 111,
                    ..Default::default()
                },
                RTPCodecType::Audio,
            )?;
            for kind in [RTPCodecType::Audio, RTPCodecType::Video] {
                media.register_header_extension(
                    RTCRtpHeaderExtensionCapability {
                        uri: media_clock::URI.into(),
                    },
                    kind,
                    None,
                )?;
            }
        }
        let registry = register_default_interceptors(Registry::new(), &mut media)?;
        Self::configure(transport, media, registry, MAX_DATA_BYTES).await
    }

    async fn workspace(transport: PeerTransport<'_>) -> Result<Self> {
        Self::configure(
            transport,
            MediaEngine::default(),
            Registry::new(),
            MAX_WORKSPACE_RECORD_BYTES,
        )
        .await
    }

    async fn configure(
        transport: PeerTransport<'_>,
        media: MediaEngine,
        registry: Registry,
        max_record_bytes: usize,
    ) -> Result<Self> {
        let local_ip = transport.local_ip();
        let internet = transport.policy().internet();
        let mut settings = SettingEngine::default();
        settings.set_ice_multicast_dns_mode(MulticastDnsMode::Disabled);
        settings.set_include_loopback_candidate(local_ip.is_loopback());
        let network = if local_ip.is_ipv4() {
            NetworkType::Udp4
        } else {
            NetworkType::Udp6
        };
        settings.set_network_types(vec![network]);
        settings.set_sctp_max_message_size_can_receive(max_record_bytes as u32);
        settings.set_ip_filter(Box::new(move |ip| ip == local_ip));
        let (disconnected, failed) = if matches!(&transport, PeerTransport::Overlay(_)) {
            (5, 5)
        } else {
            (4, 6)
        };
        settings.set_ice_timeouts(
            Some(Duration::from_secs(disconnected)),
            Some(Duration::from_secs(failed)),
            Some(Duration::from_secs(2)),
        );
        let overlay = match transport {
            PeerTransport::Overlay(overlay) => Some(overlay.configure(&mut settings)?),
            _ => None,
        };
        let api = APIBuilder::new()
            .with_media_engine(media)
            .with_setting_engine(settings)
            .with_interceptor_registry(registry)
            .build();
        let configuration = RTCConfiguration {
            ice_servers: internet.map(IceOptions::servers).unwrap_or_default(),
            ice_transport_policy: if internet.is_some_and(|options| options.relay_only) {
                RTCIceTransportPolicy::Relay
            } else {
                RTCIceTransportPolicy::All
            },
            ..Default::default()
        };
        let peer = match api.new_peer_connection(configuration).await {
            Ok(peer) => Arc::new(peer),
            Err(error) => {
                if let Some(overlay) = overlay {
                    overlay.close().await;
                }
                return Err(error.into());
            }
        };
        let (sender, state) = watch::channel(RTCPeerConnectionState::New);
        peer.on_peer_connection_state_change(Box::new(move |next| {
            sender.send_replace(next);
            Box::pin(async {})
        }));
        Ok(Self {
            connection: peer,
            state,
            overlay,
        })
    }

    async fn gather(&self, sdp: RTCSessionDescription) -> Result<String> {
        let mut complete = self.gathering_complete_promise().await;
        self.set_local_description(sdp).await?;
        timeout(RTC_TIMEOUT, complete.recv())
            .await
            .context("ICE gathering timed out")?;
        let local = self
            .local_description()
            .await
            .context("missing local description")?;
        anyhow::ensure!(
            local
                .sdp
                .lines()
                .any(|line| line.starts_with("a=candidate:")),
            "no ICE candidate on selected address"
        );
        Ok(local.sdp)
    }

    async fn ready(&mut self) -> Result<()> {
        timeout(
            RTC_TIMEOUT,
            self.state.wait_for(|state| {
                matches!(
                    state,
                    RTCPeerConnectionState::Connected
                        | RTCPeerConnectionState::Failed
                        | RTCPeerConnectionState::Closed
                )
            }),
        )
        .await
        .context("WebRTC connection timed out")??;
        if *self.state.borrow() != RTCPeerConnectionState::Connected {
            return Err(MediaPathUnavailable.into());
        }
        Ok(())
    }

    async fn ended(&mut self) {
        let _ = self
            .state
            .wait_for(|state| {
                matches!(
                    state,
                    RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed
                )
            })
            .await;
    }

    async fn connection_type(&self, policy: CandidatePolicy<'_>) -> Result<ConnectionType> {
        if let CandidatePolicy::Lan(_) = policy {
            return Ok(ConnectionType::Lan);
        }
        let pair = self
            .sctp()
            .transport()
            .ice_transport()
            .get_selected_candidate_pair()
            .await
            .context("WebRTC did not report its selected candidate pair")?;
        let remote = pair
            .remote
            .address
            .parse()
            .context("invalid selected ICE candidate address")?;
        let internet = match policy {
            CandidatePolicy::Overlay(address) => {
                anyhow::ensure!(
                    remote == address && pair.remote.typ == RTCIceCandidateType::Host,
                    "selected candidate is outside the authenticated overlay peer"
                );
                return Ok(ConnectionType::Tailscale);
            }
            CandidatePolicy::Internet(options) => options,
            CandidatePolicy::Lan(_) => return Ok(ConnectionType::Lan),
        };
        anyhow::ensure!(
            internet.is_relay(remote, pair.remote.port)
                || internet.allows_direct(remote, pair.remote.port),
            "selected Internet candidate is outside the connection profile"
        );
        Ok(
            if [pair.local.typ, pair.remote.typ].contains(&RTCIceCandidateType::Relay)
                || internet.is_relay(remote, pair.remote.port)
            {
                ConnectionType::Relay
            } else {
                ConnectionType::Direct
            },
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionType {
    Lan,
    Direct,
    Relay,
    Tailscale,
}

enum PeerTransport<'a> {
    Lan {
        local: IpAddr,
        remote: IpAddr,
    },
    Internet {
        local: IpAddr,
        options: &'a IceOptions,
    },
    Overlay(OverlayTransport),
}

impl<'a> PeerTransport<'a> {
    fn local_ip(&self) -> IpAddr {
        match self {
            Self::Lan { local, .. } | Self::Internet { local, .. } => *local,
            Self::Overlay(overlay) => overlay.local_ip(),
        }
    }

    fn policy(&self) -> CandidatePolicy<'a> {
        match self {
            Self::Lan { remote, .. } => CandidatePolicy::Lan(*remote),
            Self::Internet { options, .. } => CandidatePolicy::Internet(options),
            Self::Overlay(overlay) => CandidatePolicy::Overlay(overlay.remote_ip()),
        }
    }
}

#[derive(Clone, Copy)]
enum CandidatePolicy<'a> {
    Lan(IpAddr),
    Internet(&'a IceOptions),
    Overlay(IpAddr),
}

impl<'a> CandidatePolicy<'a> {
    fn internet(self) -> Option<&'a IceOptions> {
        match self {
            Self::Lan(_) | Self::Overlay(_) => None,
            Self::Internet(options) => Some(options),
        }
    }

    fn uses_heartbeat(self) -> bool {
        !matches!(self, Self::Lan(_))
    }

    fn validate(&self, sdp: String) -> Result<String> {
        match self {
            Self::Lan(address) | Self::Overlay(address) => {
                validate_remote_candidates(&sdp, *address)?;
                Ok(sdp)
            }
            Self::Internet(options) => options.validate_sdp(&sdp),
        }
    }
}

fn validate_remote_candidates(sdp: &str, address: IpAddr) -> Result<()> {
    let mut count = 0;
    for candidate in sdp
        .lines()
        .filter_map(|line| line.strip_prefix("a=candidate:"))
    {
        count += 1;
        anyhow::ensure!(count <= 4, "too many ICE candidates for a direct session");
        let mut fields = candidate.split_ascii_whitespace();
        let transport = fields.nth(2).context("missing ICE transport")?;
        let host: IpAddr = fields
            .nth(1)
            .context("missing ICE candidate address")?
            .parse()?;
        let port: u16 = fields
            .next()
            .context("missing ICE candidate port")?
            .parse()?;
        anyhow::ensure!(
            transport.eq_ignore_ascii_case("udp")
                && host == address
                && port != 0
                && fields.next() == Some("typ")
                && fields.next() == Some("host"),
            "ICE candidate does not match the authenticated peer"
        );
    }
    anyhow::ensure!(count != 0, "peer advertised no direct candidate");
    Ok(())
}

impl Deref for Peer {
    type Target = RTCPeerConnection;
    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        let connection = Arc::clone(&self.connection);
        let overlay = self.overlay.take();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                if let Err(error) = connection.close().await {
                    tracing::debug!(%error, "WebRTC shutdown");
                }
                if let Some(overlay) = overlay {
                    overlay.close().await;
                }
            });
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signaling_cannot_send_ice_to_another_machine() {
        let address = "192.168.1.10".parse().unwrap();
        assert!(
            validate_remote_candidates(
                "a=candidate:1 1 udp 7 192.168.1.10 50000 typ host\r\n",
                address
            )
            .is_ok()
        );
        assert!(
            validate_remote_candidates(
                "a=candidate:1 1 udp 7 192.168.1.11 50000 typ host\r\n",
                address
            )
            .is_err()
        );
        assert!(
            validate_remote_candidates(
                "a=candidate:1 1 udp 7 192.168.1.10 50000 typ relay\r\n",
                address
            )
            .is_err()
        );
    }
}
