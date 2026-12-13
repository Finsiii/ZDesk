use std::{
    io::{self, ErrorKind},
    net::SocketAddr,
    path::{Path, PathBuf},
};

pub(crate) fn is_transient(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.is::<tokio::time::error::Elapsed>()
            || cause.is::<zdesk_core::rtc::MediaPathUnavailable>()
            || cause.downcast_ref::<io::Error>().is_some_and(|io| {
                matches!(
                    io.kind(),
                    ErrorKind::ConnectionRefused
                        | ErrorKind::ConnectionReset
                        | ErrorKind::ConnectionAborted
                        | ErrorKind::BrokenPipe
                        | ErrorKind::HostUnreachable
                        | ErrorKind::NetworkUnreachable
                        | ErrorKind::NotConnected
                        | ErrorKind::TimedOut
                        | ErrorKind::UnexpectedEof
                        | ErrorKind::WouldBlock
                )
            })
    })
}

use anyhow::{Result, bail, ensure};
use serde::Serialize;
use zdesk_core::{
    identity::Identity,
    rtc::{ClientSession, WorkspaceSession},
};

#[cfg(any(target_os = "linux", target_os = "android"))]
use zdesk_core::{
    identity::decode_certificate,
    tailscale::{Node, ObservedPath},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Selection {
    #[default]
    Imported,
    NativeLan,
    TailscaleDirect,
    Derp,
    Rendezvous,
    Tailscale,
}

impl TryFrom<i32> for Selection {
    type Error = anyhow::Error;

    fn try_from(value: i32) -> Result<Self> {
        Ok(match value {
            0 => Self::Imported,
            1 => Self::NativeLan,
            2 => Self::TailscaleDirect,
            3 => Self::Derp,
            4 => Self::Rendezvous,
            5 => Self::Tailscale,
            _ => bail!("Unknown connection path"),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Provider {
    NativeLan,
    Rendezvous,
    Tailscale,
}

impl Provider {
    pub(crate) fn select(selection: Selection, profile: &str) -> Result<Self> {
        let internet_profile = profile.trim_start().starts_with('{');
        match selection {
            Selection::Imported if internet_profile => Ok(Self::Rendezvous),
            Selection::Imported => Ok(Self::NativeLan),
            Selection::NativeLan => {
                ensure!(
                    !internet_profile,
                    "Native LAN requires the host’s public certificate"
                );
                Ok(Self::NativeLan)
            }
            Selection::Rendezvous => {
                ensure!(
                    internet_profile,
                    "This path requires a ZDesk Internet profile"
                );
                Ok(Self::Rendezvous)
            }
            Selection::TailscaleDirect | Selection::Derp => {
                bail!("The selected Tailscale path is unavailable in this build")
            }
            Selection::Tailscale => {
                ensure!(
                    !internet_profile,
                    "Tailscale requires the host’s public certificate"
                );
                Ok(Self::Tailscale)
            }
        }
    }
}

pub(crate) struct Route {
    address: SocketAddr,
    #[cfg(any(target_os = "linux", target_os = "android"))]
    tailscale: Option<std::sync::Arc<Node>>,
}

pub(crate) fn config_path(identity: &Path) -> PathBuf {
    identity.with_file_name("tailscale.json")
}

impl Route {
    pub(crate) async fn start(
        provider: Provider,
        address: SocketAddr,
        config: PathBuf,
    ) -> Result<Self> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let tailscale = if provider == Provider::Tailscale {
                ensure!(
                    zdesk_core::tailscale::is_tailnet_ipv4(address.ip()),
                    "Enter a Tailscale IPv4 address"
                );
                Some(Node::start(config).await?)
            } else {
                None
            };
            Ok(Self { address, tailscale })
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let _ = config;
            ensure!(
                provider != Provider::Tailscale,
                "Embedded Tailscale is unavailable on this platform"
            );
            Ok(Self { address })
        }
    }

    pub(crate) async fn desktop(
        &self,
        identity: &Identity,
        profile: &str,
        height: u16,
        fast: bool,
    ) -> Result<ClientSession> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if let Some(node) = &self.tailscale {
            let pinned = decode_certificate(profile)?;
            let (stream, overlay) = node.open_session_once(self.address, fast).await?;
            return ClientSession::connect_overlay_requested(
                stream, identity, pinned, overlay, height,
            )
            .await;
        }
        let _ = fast;
        ClientSession::connect_profile_requested(self.address, identity, profile, height).await
    }

    pub(crate) async fn workspace(
        &self,
        identity: &Identity,
        profile: &str,
        fast: bool,
    ) -> Result<WorkspaceSession> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if let Some(node) = &self.tailscale {
            let pinned = decode_certificate(profile)?;
            return WorkspaceSession::connect_tailnet(node, self.address, identity, pinned, fast)
                .await;
        }
        let _ = fast;
        WorkspaceSession::connect_profile(self.address, identity, profile).await
    }

    pub(crate) async fn observed_path(&self) -> Option<&'static str> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if let Some(node) = &self.tailscale {
            return match node.observed_path(self.address.ip()).await? {
                ObservedPath::Direct => Some("direct"),
                ObservedPath::Derp => Some("derp"),
                ObservedPath::PeerRelay => Some("peer_relay"),
            };
        }
        None
    }

    pub(crate) async fn refresh_overlay(&self) {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if let Some(node) = &self.tailscale {
            node.refresh_route().await;
        }
    }

    pub(crate) fn close(self) -> tokio::task::JoinHandle<()> {
        tokio::task::spawn_blocking(move || drop(self))
    }

    pub(crate) fn finish(self, keep_available: bool) {
        if !keep_available {
            self.close();
            return;
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if let Some(node) = self.tailscale {
            node.keep_available();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_choice_never_falls_back_to_another_provider() {
        assert_eq!(
            Provider::select(Selection::NativeLan, "certificate").unwrap(),
            Provider::NativeLan
        );
        assert!(Provider::select(Selection::NativeLan, " {}").is_err());
        assert!(Provider::select(Selection::Rendezvous, "certificate").is_err());
        for choice in [Selection::TailscaleDirect, Selection::Derp] {
            assert!(Provider::select(choice, "certificate").is_err());
            assert!(Provider::select(choice, "{}").is_err());
        }
        assert!(Selection::try_from(-1).is_err());
    }

    #[test]
    fn previously_imported_descriptors_keep_their_provider() {
        assert_eq!(
            Provider::select(Selection::Imported, "certificate").unwrap(),
            Provider::NativeLan
        );
        assert_eq!(
            Provider::select(Selection::Imported, " {}").unwrap(),
            Provider::Rendezvous
        );
    }
}
