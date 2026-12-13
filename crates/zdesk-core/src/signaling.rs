use std::{net::SocketAddr, sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use rustls::{
    ClientConfig, RootCertStore, ServerConfig,
    pki_types::{CertificateDer, ServerName},
    server::WebPkiClientVerifier,
    version::TLS13,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, TlsConnector, client, server};

use crate::{identity::Identity, rtc::WorkspaceAccess};
use zdesk_security::SERVER_NAME;

pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(8);
pub(crate) const ALPN: &[u8] = b"zdesk-lan/1";
pub(crate) const WORKSPACE_ALPN: &[u8] = b"zdesk-workspace/1";
pub(crate) const WORKSPACE_STREAM_ALPN: &[u8] = b"zdesk-workspace-stream/1";

#[derive(Clone)]
pub struct Trust {
    pub certificate: CertificateDer<'static>,
    pub control: bool,
}

#[derive(Clone)]
pub struct WorkspaceTrust {
    pub certificate: CertificateDer<'static>,
    pub access: WorkspaceAccess,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionGrant {
    Desktop { control: bool, audio: bool },
    Workspace { access: WorkspaceAccess },
}

pub struct SignalingServer {
    acceptor: TlsAcceptor,
    overlay_acceptor: TlsAcceptor,
    peers: Vec<Trust>,
    workspace: Vec<WorkspaceTrust>,
    audio: Vec<CertificateDer<'static>>,
    alpn: &'static [u8],
}

impl SignalingServer {
    pub fn new(identity: &Identity, peers: Vec<Trust>) -> Result<Self> {
        ensure!(
            (1..=32).contains(&peers.len()),
            "configure between 1 and 32 trusted devices"
        );
        Self::with_protocol(identity, peers, ALPN)
    }

    pub(crate) fn with_protocol(
        identity: &Identity,
        peers: Vec<Trust>,
        alpn: &'static [u8],
    ) -> Result<Self> {
        Self::build(identity, peers, Vec::new(), alpn)
    }

    pub fn with_workspace(
        identity: &Identity,
        desktop: Vec<Trust>,
        workspace: Vec<WorkspaceTrust>,
    ) -> Result<Self> {
        ensure!(
            desktop.len() <= 32 && workspace.len() <= 32,
            "configure at most 32 trusted devices"
        );
        for (index, grant) in workspace.iter().enumerate() {
            ensure!(
                grant.access.has_any(),
                "workspace trust requires a capability"
            );
            ensure!(
                !workspace[..index]
                    .iter()
                    .any(|other| other.certificate == grant.certificate),
                "duplicate workspace certificate"
            );
        }
        let count = desktop.len()
            + workspace
                .iter()
                .filter(|grant| {
                    !desktop
                        .iter()
                        .any(|peer| peer.certificate == grant.certificate)
                })
                .count();
        ensure!(
            (1..=32).contains(&count),
            "configure between 1 and 32 trusted devices"
        );
        Self::build(identity, desktop, workspace, ALPN)
    }

    pub fn with_audio_access(mut self, audio: Vec<CertificateDer<'static>>) -> Result<Self> {
        for (index, certificate) in audio.iter().enumerate() {
            ensure!(
                self.peers
                    .iter()
                    .any(|peer| &peer.certificate == certificate),
                "Audio access requires a desktop grant for the same device"
            );
            ensure!(
                !audio[..index].contains(certificate),
                "Duplicate audio grant"
            );
        }
        self.audio = audio;
        Ok(self)
    }

    fn build(
        identity: &Identity,
        peers: Vec<Trust>,
        workspace: Vec<WorkspaceTrust>,
        alpn: &'static [u8],
    ) -> Result<Self> {
        let mut roots = RootCertStore::empty();
        for peer in &peers {
            roots.add(peer.certificate.clone())?;
        }
        for grant in &workspace {
            if !peers
                .iter()
                .any(|peer| peer.certificate == grant.certificate)
            {
                roots.add(grant.certificate.clone())?;
            }
        }
        let verifier = WebPkiClientVerifier::builder(Arc::new(roots)).build()?;
        let (certificates, private_key) = identity.tls_credentials();
        let mut config = ServerConfig::builder_with_protocol_versions(&[&TLS13])
            .with_client_cert_verifier(verifier)
            .with_single_cert(certificates, private_key)?;
        if !peers.is_empty() {
            config.alpn_protocols.push(alpn.to_vec());
        }
        if !workspace.is_empty() {
            config.alpn_protocols.push(WORKSPACE_ALPN.to_vec());
        }
        config.send_tls13_tickets = 0;
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let overlay_acceptor = if workspace.is_empty() {
            acceptor.clone()
        } else {
            let mut config = (**acceptor.config()).clone();
            config
                .alpn_protocols
                .insert(0, WORKSPACE_STREAM_ALPN.to_vec());
            TlsAcceptor::from(Arc::new(config))
        };
        Ok(Self {
            acceptor,
            overlay_acceptor,
            peers,
            workspace,
            audio: Vec::new(),
            alpn,
        })
    }

    pub async fn accept(&self, tcp: TcpStream) -> Result<(server::TlsStream<TcpStream>, bool)> {
        let (tls, grant) = self.accept_session(tcp).await?;
        let SessionGrant::Desktop { control, .. } = grant else {
            anyhow::bail!("desktop protocol required");
        };
        Ok((tls, control))
    }

    pub async fn accept_stream<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: S,
    ) -> Result<(server::TlsStream<S>, bool)> {
        let (tls, grant) = self.accept_session_stream(stream).await?;
        let SessionGrant::Desktop { control, .. } = grant else {
            anyhow::bail!("desktop protocol required");
        };
        Ok((tls, control))
    }

    pub async fn accept_session(
        &self,
        tcp: TcpStream,
    ) -> Result<(server::TlsStream<TcpStream>, SessionGrant)> {
        tcp.set_nodelay(true)?;
        self.accept_session_stream(tcp).await
    }

    pub async fn accept_session_stream<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: S,
    ) -> Result<(server::TlsStream<S>, SessionGrant)> {
        self.accept_with(stream, &self.acceptor).await
    }

    pub async fn accept_overlay<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: S,
    ) -> Result<(server::TlsStream<S>, SessionGrant)> {
        self.accept_with(stream, &self.overlay_acceptor).await
    }

    async fn accept_with<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: S,
        acceptor: &TlsAcceptor,
    ) -> Result<(server::TlsStream<S>, SessionGrant)> {
        let tls = timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await??;
        let grant = self.session_grant(&tls)?;
        Ok((tls, grant))
    }

    pub(crate) fn config(&self, overlay: bool) -> Arc<ServerConfig> {
        let acceptor = if overlay {
            &self.overlay_acceptor
        } else {
            &self.acceptor
        };
        acceptor.config().clone()
    }

    pub fn session_grant<S>(&self, tls: &server::TlsStream<S>) -> Result<SessionGrant> {
        let connection = tls.get_ref().1;
        let leaf = connection
            .peer_certificates()
            .and_then(|chain| chain.first())
            .context("missing client certificate")?;
        let grant = match connection.alpn_protocol() {
            Some(protocol) if protocol == self.alpn => self
                .peers
                .iter()
                .find(|peer| &peer.certificate == leaf)
                .map(|peer| SessionGrant::Desktop {
                    control: peer.control,
                    audio: self.audio.iter().any(|certificate| certificate == leaf),
                })
                .context("unapproved desktop device certificate")?,
            Some(WORKSPACE_ALPN | WORKSPACE_STREAM_ALPN) => self
                .workspace
                .iter()
                .find(|peer| &peer.certificate == leaf)
                .map(|peer| SessionGrant::Workspace {
                    access: peer.access,
                })
                .context("unapproved workspace device certificate")?,
            _ => anyhow::bail!("invalid signaling protocol"),
        };
        Ok(grant)
    }
}

pub async fn connect(
    address: SocketAddr,
    identity: &Identity,
    pinned: CertificateDer<'static>,
) -> Result<client::TlsStream<TcpStream>> {
    connect_tcp(address, identity, pinned, ALPN).await
}

pub(crate) async fn connect_tcp(
    address: SocketAddr,
    identity: &Identity,
    pinned: CertificateDer<'static>,
    alpn: &'static [u8],
) -> Result<client::TlsStream<TcpStream>> {
    let tcp = timeout(HANDSHAKE_TIMEOUT, TcpStream::connect(address)).await??;
    tcp.set_nodelay(true)?;
    connect_with_protocol(tcp, identity, pinned, alpn).await
}

pub async fn connect_stream<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    identity: &Identity,
    pinned: CertificateDer<'static>,
) -> Result<client::TlsStream<S>> {
    connect_with_protocol(stream, identity, pinned, ALPN).await
}

pub(crate) async fn connect_with_protocol<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    identity: &Identity,
    pinned: CertificateDer<'static>,
    alpn: &'static [u8],
) -> Result<client::TlsStream<S>> {
    let mut roots = RootCertStore::empty();
    roots.add(pinned.clone())?;
    let (certificates, private_key) = identity.tls_credentials();
    let mut config = ClientConfig::builder_with_protocol_versions(&[&TLS13])
        .with_root_certificates(roots)
        .with_client_auth_cert(certificates, private_key)?;
    config.alpn_protocols = vec![alpn.to_vec()];
    config.resumption = rustls::client::Resumption::disabled();
    let tls = timeout(
        HANDSHAKE_TIMEOUT,
        TlsConnector::from(Arc::new(config)).connect(ServerName::try_from(SERVER_NAME)?, stream),
    )
    .await??;
    let connection = tls.get_ref().1;
    ensure!(
        connection.alpn_protocol() == Some(alpn),
        "invalid signaling protocol"
    );
    ensure!(
        connection
            .peer_certificates()
            .and_then(|chain| chain.first())
            == Some(&pinned),
        "host identity differs from pin"
    );
    Ok(tls)
}
