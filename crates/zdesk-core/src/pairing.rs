mod roster;
mod tls;

use std::{
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, ensure};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD},
};
use ring::{digest, hmac, rand};
use rustls::{ServerConfig, pki_types::CertificateDer};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    task::spawn_blocking,
    time::{Instant, timeout_at},
};
use tokio_rustls::{LazyConfigAcceptor, server};

use self::roster::{PairedDevice, Roster};
use crate::{
    identity::{Identity, decode_certificate},
    rtc::{WorkspaceAccess, private_address},
    signaling::{
        ALPN, HANDSHAKE_TIMEOUT, SessionGrant, SignalingServer, Trust, WORKSPACE_ALPN,
        WORKSPACE_STREAM_ALPN, WorkspaceTrust, connect_with_protocol,
    },
};

const PREFIX: &str = "zdesk://pair/v1/";
const MAX_LINK_BYTES: usize = 2048;
const TOKEN_BYTES: usize = 32;
const ACCEPTED: u8 = 1;
const REJECTED: u8 = 0;
pub const INVITATION_LIFETIME: Duration = Duration::from_secs(180);

pub struct PairingLink {
    pub address: SocketAddr,
    pub certificate: CertificateDer<'static>,
    token: [u8; TOKEN_BYTES],
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LinkPayload {
    address: SocketAddr,
    certificate: String,
    token: String,
}

impl PairingLink {
    pub fn parse(link: &str) -> Result<Self> {
        ensure!(link.len() <= MAX_LINK_BYTES, "pairing link is too long");
        let payload = link.strip_prefix(PREFIX).context("invalid pairing link")?;
        let payload = URL_SAFE_NO_PAD
            .decode(payload)
            .map_err(|_| anyhow!("invalid pairing link encoding"))?;
        let payload: LinkPayload = serde_json::from_slice(&payload)
            .map_err(|_| anyhow!("invalid pairing link payload"))?;
        validate_address(payload.address)?;
        let mut token = [0u8; TOKEN_BYTES];
        ensure!(
            URL_SAFE_NO_PAD.decode_slice(payload.token, &mut token) == Ok(TOKEN_BYTES),
            "invalid pairing token"
        );
        Ok(Self {
            address: payload.address,
            certificate: decode_certificate(&payload.certificate)?,
            token,
        })
    }

    pub fn encode(&self) -> Result<String> {
        validate_address(self.address)?;
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&LinkPayload {
            address: self.address,
            certificate: self.public_certificate(),
            token: URL_SAFE_NO_PAD.encode(self.token),
        })?);
        ensure!(
            PREFIX.len() + payload.len() <= MAX_LINK_BYTES,
            "pairing link is too long"
        );
        Ok(format!("{PREFIX}{payload}"))
    }

    pub fn public_certificate(&self) -> String {
        STANDARD_NO_PAD.encode(&self.certificate)
    }

    pub fn is_tailnet(&self) -> bool {
        tailnet_address(self.address.ip())
    }
}

pub struct PairingHost {
    state: Arc<HostState>,
    enrollment_config: Arc<ServerConfig>,
}

#[derive(Serialize)]
pub struct PairedDeviceInfo {
    id: String,
    control: bool,
    workspace: WorkspaceAccess,
}

struct HostState {
    identity: Arc<Identity>,
    desktop: Vec<Trust>,
    workspace: Vec<WorkspaceTrust>,
    file_scope: Option<PathBuf>,
    audio: Vec<CertificateDer<'static>>,
    enrollment: Mutex<Enrollment>,
    signaling: RwLock<Option<Arc<SignalingServer>>>,
}

struct Enrollment {
    roster: Roster,
    invitation: Option<Invitation>,
}

struct Invitation {
    token_key: hmac::Key,
    expected_tag: hmac::Tag,
    expires: Instant,
    control: bool,
    workspace: WorkspaceAccess,
}

impl PairingHost {
    pub fn new(
        identity: Arc<Identity>,
        peers: Vec<Trust>,
        workspace: Vec<WorkspaceTrust>,
        audio: Vec<CertificateDer<'static>>,
        roster: PathBuf,
        file_scope: Option<PathBuf>,
    ) -> Result<Self> {
        ensure!(
            file_scope.as_ref().is_none_or(|path| path.is_absolute()),
            "workspace file root must be absolute"
        );
        let roster = Roster::open(roster)?;
        let signaling = build_signaling(
            &identity,
            &peers,
            &workspace,
            &audio,
            roster.peers(),
            file_scope.as_deref(),
        )?;
        let enrollment_config = tls::config(&identity)?;
        Ok(Self {
            state: Arc::new(HostState {
                identity,
                desktop: peers,
                workspace,
                file_scope,
                audio,
                enrollment: Mutex::new(Enrollment {
                    roster,
                    invitation: None,
                }),
                signaling: RwLock::new(signaling),
            }),
            enrollment_config,
        })
    }

    pub fn has_controller(&self) -> Result<bool> {
        let state = self.state.enrollment.lock().map_err(|_| state_error())?;
        Ok(self.state.desktop.iter().any(|peer| peer.control)
            || state.roster.peers().iter().any(|peer| {
                peer.desktop.control
                    && !self
                        .state
                        .desktop
                        .iter()
                        .any(|desktop| desktop.certificate == peer.desktop.certificate)
            }))
    }

    pub fn has_desktop_peer(&self) -> Result<bool> {
        let state = self.state.enrollment.lock().map_err(|_| state_error())?;
        Ok(!self.state.desktop.is_empty() || !state.roster.peers().is_empty())
    }

    pub fn local_status(&self) -> Result<(Vec<PairedDeviceInfo>, Option<Duration>)> {
        let state = self.state.enrollment.lock().map_err(|_| state_error())?;
        let remaining = state
            .invitation
            .as_ref()
            .and_then(|invitation| invitation.expires.checked_duration_since(Instant::now()));
        let devices = state
            .roster
            .peers()
            .iter()
            .map(|peer| PairedDeviceInfo {
                id: device_id(&peer.desktop.certificate),
                control: peer.desktop.control,
                workspace: effective_access(peer, self.state.file_scope.as_deref()),
            })
            .collect();
        Ok((devices, remaining))
    }

    pub fn revoke(&self, id: &str) -> Result<()> {
        let mut enrollment = self.state.enrollment.lock().map_err(|_| state_error())?;
        let mut peers = enrollment.roster.peers().to_vec();
        let index = peers
            .iter()
            .position(|peer| device_id(&peer.desktop.certificate) == id)
            .context("That pairing is no longer on this host")?;
        peers.remove(index);
        self.state.store_roster(&mut enrollment, peers)?;
        enrollment.invitation = None;
        Ok(())
    }

    pub fn cancel_invitation(&self) -> Result<()> {
        self.state
            .enrollment
            .lock()
            .map_err(|_| state_error())?
            .invitation = None;
        Ok(())
    }

    pub fn invite(
        &self,
        address: SocketAddr,
        control: bool,
        workspace: WorkspaceAccess,
    ) -> Result<PairingLink> {
        validate_address(address)?;
        ensure!(
            !workspace.files
                || self
                    .state
                    .file_scope
                    .as_ref()
                    .and_then(|path| path.to_str())
                    .is_some(),
            "pairing for file access requires a shared directory with a UTF-8 path"
        );
        ensure!(
            !workspace.files_read_only || workspace.files,
            "invalid read-only workspace grant"
        );
        let mut enrollment = self.state.enrollment.lock().map_err(|_| state_error())?;
        let rng = rand::SystemRandom::new();
        let token: [u8; TOKEN_BYTES] = rand::generate(&rng)
            .map_err(|_| anyhow!("generate pairing secret"))?
            .expose();
        let token_key = hmac::Key::generate(hmac::HMAC_SHA256, &rng)
            .map_err(|_| anyhow!("generate pairing verifier"))?;
        let expected_tag = hmac::sign(&token_key, &token);
        enrollment.invitation = Some(Invitation {
            token_key,
            expected_tag,
            expires: Instant::now() + INVITATION_LIFETIME,
            control,
            workspace,
        });
        Ok(PairingLink {
            address,
            certificate: self.state.identity.certificate(),
            token,
        })
    }

    pub fn signaling(&self) -> Result<Arc<SignalingServer>> {
        self.state
            .signaling
            .read()
            .map_err(|_| state_error())?
            .clone()
            .context("no approved ZDesk devices")
    }

    pub async fn accept<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: S,
    ) -> Result<Option<(server::TlsStream<S>, SessionGrant)>> {
        self.accept_on(stream, false).await
    }

    pub async fn accept_overlay<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: S,
    ) -> Result<Option<(server::TlsStream<S>, SessionGrant)>> {
        self.accept_on(stream, true).await
    }

    async fn accept_on<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: S,
        overlay: bool,
    ) -> Result<Option<(server::TlsStream<S>, SessionGrant)>> {
        let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        let handshake = timeout_at(
            deadline,
            LazyConfigAcceptor::new(rustls::server::Acceptor::default(), stream),
        )
        .await??;

        match handshake.client_hello().alpn().and_then(|mut protocols| {
            let protocol = protocols.next()?;
            protocols.next().is_none().then_some(protocol)
        }) {
            Some(tls::ALPN) => {
                let mut stream = timeout_at(
                    deadline,
                    handshake.into_stream(self.enrollment_config.clone()),
                )
                .await??;
                self.enroll(&mut stream, deadline).await?;
                Ok(None)
            }
            Some(protocol)
                if matches!(protocol, ALPN | WORKSPACE_ALPN)
                    || (overlay && protocol == WORKSPACE_STREAM_ALPN) =>
            {
                let signaling = self.signaling()?;
                let stream = timeout_at(deadline, handshake.into_stream(signaling.config(overlay)))
                    .await??;
                let grant = signaling.session_grant(&stream)?;
                Ok(Some((stream, grant)))
            }
            _ => anyhow::bail!("invalid signaling protocol"),
        }
    }

    async fn enroll<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: &mut server::TlsStream<S>,
        deadline: Instant,
    ) -> Result<()> {
        let certificate = stream
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|chain| chain.first())
            .context("missing pairing device certificate")?
            .clone();
        let mut token = [0u8; TOKEN_BYTES];
        timeout_at(deadline, stream.read_exact(&mut token)).await??;
        let state = self.state.clone();
        let result = spawn_blocking(move || state.authorize(certificate, token)).await?;
        let status = if result.is_ok() { ACCEPTED } else { REJECTED };
        timeout_at(deadline, async {
            stream.write_u8(status).await?;
            stream.flush().await
        })
        .await??;
        result
    }
}

impl HostState {
    fn authorize(
        &self,
        certificate: CertificateDer<'static>,
        token: [u8; TOKEN_BYTES],
    ) -> Result<()> {
        let mut enrollment = self.enrollment.lock().map_err(|_| state_error())?;
        let invitation = enrollment
            .invitation
            .as_ref()
            .filter(|invitation| invitation.expires > Instant::now())
            .context("no active pairing invitation")?;
        hmac::verify(
            &invitation.token_key,
            &token,
            invitation.expected_tag.as_ref(),
        )
        .map_err(|_| anyhow!("invalid pairing invitation"))?;
        let existing = enrollment
            .roster
            .peers()
            .iter()
            .position(|peer| peer.desktop.certificate == certificate);
        if invitation.workspace.has_any()
            || existing.is_some()
            || !self
                .desktop
                .iter()
                .any(|peer| peer.certificate == certificate)
        {
            let mut peers = enrollment.roster.peers().to_vec();
            let grant = PairedDevice {
                desktop: Trust {
                    certificate,
                    control: invitation.control,
                },
                workspace: invitation.workspace,
                file_scope: self
                    .file_scope
                    .clone()
                    .filter(|_| invitation.workspace.files),
            };
            if let Some(index) = existing {
                peers[index] = grant;
            } else {
                peers.push(grant);
            }
            self.store_roster(&mut enrollment, peers)?;
        }
        enrollment.invitation = None;
        Ok(())
    }

    fn store_roster(&self, enrollment: &mut Enrollment, peers: Vec<PairedDevice>) -> Result<()> {
        let signaling = build_signaling(
            &self.identity,
            &self.desktop,
            &self.workspace,
            &self.audio,
            &peers,
            self.file_scope.as_deref(),
        )?;
        let mut current = self.signaling.write().map_err(|_| state_error())?;
        enrollment.roster.store(peers)?;
        *current = signaling;
        Ok(())
    }
}

pub async fn redeem<S: AsyncRead + AsyncWrite + Unpin>(
    link: &PairingLink,
    client: &Identity,
    stream: S,
) -> Result<()> {
    timeout_at(Instant::now() + HANDSHAKE_TIMEOUT, async {
        let mut tls = connect_with_protocol(stream, client, link.certificate.clone(), tls::ALPN)
            .await
            .context("verify the host on the pairing QR")?;
        tls.write_all(&link.token).await?;
        tls.flush().await?;
        ensure!(
            tls.read_u8().await? == ACCEPTED,
            "Pairing was declined. Get a new QR from the host."
        );
        Ok(())
    })
    .await
    .context("Pairing timed out")?
}

fn build_signaling(
    identity: &Identity,
    desktop: &[Trust],
    workspace: &[WorkspaceTrust],
    audio: &[CertificateDer<'static>],
    paired_peers: &[PairedDevice],
    file_scope: Option<&Path>,
) -> Result<Option<Arc<SignalingServer>>> {
    let mut peers = desktop.to_vec();
    let mut workspace = workspace.to_vec();
    for paired in paired_peers {
        let certificate = &paired.desktop.certificate;
        if !desktop.iter().any(|peer| &peer.certificate == certificate) {
            peers.push(paired.desktop.clone());
        }
        let access = effective_access(paired, file_scope);
        if access.has_any()
            && !workspace
                .iter()
                .any(|peer| &peer.certificate == certificate)
        {
            workspace.push(WorkspaceTrust {
                certificate: certificate.clone(),
                access,
            });
        }
    }
    if peers.is_empty() && workspace.is_empty() && audio.is_empty() {
        return Ok(None);
    }
    let signaling = SignalingServer::with_workspace(identity, peers, workspace)?
        .with_audio_access(audio.to_vec())?;
    Ok(Some(Arc::new(signaling)))
}

fn effective_access(peer: &PairedDevice, file_scope: Option<&Path>) -> WorkspaceAccess {
    let mut access = peer.workspace;
    access.files &= file_scope.is_some() && peer.file_scope.as_deref() == file_scope;
    access.files_read_only =
        access.files && (access.files_read_only || file_scope == Some(Path::new("/")));
    access
}

pub fn device_id(certificate: &CertificateDer<'_>) -> String {
    URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, certificate.as_ref()))
}

fn validate_address(address: SocketAddr) -> Result<()> {
    ensure!(
        address.port() != 0 && (private_address(address.ip()) || tailnet_address(address.ip())),
        "pairing requires a private or Tailscale address and port"
    );
    Ok(())
}

fn tailnet_address(address: IpAddr) -> bool {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        crate::tailscale::is_tailnet_ipv4(address)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = address;
        false
    }
}

fn state_error() -> anyhow::Error {
    anyhow!("pairing state unavailable")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn removing_a_pairing_rejects_its_pending_and_future_sessions() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let roster = directory.path().join("paired.json");
        let identity = Arc::new(Identity::generate()?);
        let client = Identity::generate()?;
        let owner = Identity::generate()?;
        let make_host = || {
            PairingHost::new(
                identity.clone(),
                vec![Trust {
                    certificate: owner.certificate(),
                    control: true,
                }],
                vec![],
                vec![],
                roster.clone(),
                None,
            )
        };
        let host = make_host()?;
        let link = host.invite(
            "192.168.1.10:47950".parse()?,
            true,
            WorkspaceAccess::default(),
        )?;
        let (a, b) = tokio::io::duplex(16_384);
        let (granted, joined) = tokio::join!(host.accept(a), redeem(&link, &client, b));
        assert!(granted?.is_none());
        joined?;
        let (a, b) = tokio::io::duplex(16_384);
        let (accepted, connection) = tokio::join!(
            host.accept(a),
            connect_with_protocol(b, &client, identity.certificate(), ALPN),
        );
        let (accepted, _) = accepted?.context("missing session")?;
        let _connection = connection?;
        let (devices, _) = host.local_status()?;
        host.revoke(&devices[0].id)?;
        assert!(host.signaling()?.session_grant(&accepted).is_err());
        drop(host);

        let host = make_host()?;
        assert!(host.local_status()?.0.is_empty());
        for (client, allowed) in [(&client, false), (&owner, true)] {
            let (a, b) = tokio::io::duplex(16_384);
            let (accepted, _) = tokio::join!(
                host.accept(a),
                connect_with_protocol(b, client, identity.certificate(), ALPN),
            );
            assert_eq!(accepted.is_ok(), allowed);
        }
        Ok(())
    }

    #[tokio::test]
    async fn qr_workspace_grants_survive_restart_and_stay_bound_to_the_shared_folder() -> Result<()>
    {
        let directory = tempfile::tempdir()?;
        let roster = directory.path().join("paired.json");
        let folder = directory.path().join("shared");
        let identity = Arc::new(Identity::generate()?);
        let client = Identity::generate()?;
        let restart = |scope| {
            PairingHost::new(
                identity.clone(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                roster.clone(),
                scope,
            )
        };
        let host = restart(Some(folder.clone()))?;
        let access = crate::rtc::WorkspaceAccess {
            files: true,
            files_read_only: true,
            terminal: true,
            ..Default::default()
        };
        let link = host.invite("192.168.1.10:47950".parse()?, true, access)?;
        let (a, b) = tokio::io::duplex(16_384);
        let (granted, joined) = tokio::join!(host.accept(a), redeem(&link, &client, b));
        assert!(granted?.is_none());
        joined?;
        drop(host);

        for (scope, expected) in [
            (Some(folder), access),
            (
                Some(directory.path().join("another-folder")),
                crate::rtc::WorkspaceAccess {
                    terminal: true,
                    ..Default::default()
                },
            ),
        ] {
            let host = restart(scope)?;
            let (a, b) = tokio::io::duplex(16_384);
            let (granted, joined) = tokio::join!(
                host.accept(a),
                connect_with_protocol(b, &client, link.certificate.clone(), WORKSPACE_ALPN)
            );
            assert_eq!(
                granted?.context("missing grant")?.1,
                SessionGrant::Workspace { access: expected }
            );
            joined?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn expired_invitation_does_not_add_a_trusted_device() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let roster = directory.path().join("paired.json");
        let host = PairingHost::new(
            Arc::new(Identity::generate()?),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            roster.clone(),
            None,
        )?;
        let link = host.invite(
            "192.168.1.10:47950".parse()?,
            true,
            WorkspaceAccess::default(),
        )?;
        host.state
            .enrollment
            .lock()
            .unwrap()
            .invitation
            .as_mut()
            .unwrap()
            .expires = Instant::now() - Duration::from_secs(1);
        let client = Identity::generate()?;
        let (a, b) = tokio::io::duplex(16_384);
        let (server, client) = tokio::join!(host.accept(a), redeem(&link, &client, b));
        assert!(server.is_err());
        assert!(client.is_err());
        assert!(host.signaling().is_err());
        assert!(!roster.exists());
        Ok(())
    }
}
