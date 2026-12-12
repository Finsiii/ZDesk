mod account_removal;
mod audio;
mod dashboard;
mod enroll;
mod handoff;
mod hyprland_input;
mod internet;
mod media;
mod monitor_permission;
mod pacing;
mod pairing;
mod policy;
mod portal;
mod tailscale;
mod workspace;
mod x11;

use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use pairing::{Access, Authentication, Invite, WorkspaceCapability};
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    net::TcpListener,
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    task::JoinSet,
    time::timeout,
};
use tracing_subscriber::EnvFilter;
use zdesk_core::{
    identity::{Identity, decode_certificate},
    lan_link::LanLink,
    pairing::PairingHost,
    protocol::{HostStats, VideoFormat},
    rtc::{HostSession, Internet, WorkspaceSession, private_address},
    signaling::{SessionGrant, SignalingServer, Trust},
};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Identity {
        file: PathBuf,
    },
    /// Export a connection link for an existing LAN listener.
    LanLink {
        #[arg(long)]
        address: SocketAddr,
        #[arg(long)]
        identity: PathBuf,
    },
    Probe {
        #[arg(long)]
        x11_display: Option<String>,
    },
    /// Approve a monitor locally for later Hyprland controller sessions.
    AuthorizeMonitor {
        #[arg(long)]
        token_file: PathBuf,
    },
    /// Sign this host in to Tailscale and save a credential-free configuration.
    TailscaleLogin {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = "zdesk-host")]
        hostname: String,
        /// Write sign-in events as JSON lines for a local application.
        #[arg(long)]
        json: bool,
        /// Read a Tailscale auth key over stdin to enroll a new account.
        #[arg(long, requires = "json")]
        auth_key_stdin: bool,
    },
    /// Remove a dashboard Tailscale account and its local node state.
    TailscaleForget {
        #[arg(long)]
        account: String,
    },
    Serve(Box<Serve>),
}

#[derive(clap::Args)]
struct Serve {
    /// Override the default private LAN interface.
    #[arg(long)]
    bind: Option<SocketAddr>,
    /// Print a connection link once the LAN listener is ready.
    #[arg(long, requires = "bind")]
    show_lan_link: bool,
    #[arg(long, requires = "internet_profile")]
    rendezvous: Option<SocketAddr>,
    #[arg(long, requires = "rendezvous")]
    internet_profile: Option<PathBuf>,
    /// Start an embedded Tailscale node using a private enrollment file.
    #[arg(long)]
    tailscale_config: Option<PathBuf>,
    #[arg(long, requires = "tailscale_config")]
    tailscale_port: Option<u16>,
    #[arg(long)]
    identity: Option<PathBuf>,
    /// Show an expiring, single-use QR for a new device.
    #[arg(long, value_enum)]
    pair: Option<Access>,
    /// Explicit workspace capabilities to grant alongside desktop pairing.
    #[arg(long, requires = "pair", value_enum, value_delimiter = ',')]
    pair_workspace: Vec<WorkspaceCapability>,
    /// Use the embedded Tailscale listener in the pairing QR.
    #[arg(long, requires_all = ["pair", "tailscale_config"])]
    pair_tailnet: bool,
    /// Write the invitation to a new owner-only PNG file.
    #[arg(long, requires = "pair")]
    pair_image: Option<PathBuf>,
    /// Manage invitations through an owner-only local dashboard socket.
    #[arg(long, requires = "pair", conflicts_with = "pair_image")]
    dashboard_socket: Option<PathBuf>,
    #[arg(long = "viewer")]
    viewers: Vec<PathBuf>,
    #[arg(long = "controller")]
    controllers: Vec<PathBuf>,
    #[command(flatten)]
    workspace: workspace::Grants,
    #[command(flatten)]
    audio: audio::Options,
    #[arg(long, conflicts_with = "wayland")]
    x11_display: Option<String>,
    #[arg(long, conflicts_with = "wayland")]
    x11_monitor: Option<String>,
    #[arg(long)]
    wayland: bool,
    #[arg(long, requires = "wayland")]
    hyprland_input: bool,
    /// Save the local ScreenCast approval here on first use and restore it on reconnect.
    #[arg(long, requires = "hyprland_input")]
    monitor_permission: Option<PathBuf>,
    #[arg(long, default_value_t = 1280)]
    width: u16,
    #[arg(long, default_value_t = 720)]
    height: u16,
    #[arg(long, default_value_t = 30)]
    fps: u16,
    #[arg(long, default_value_t = 3000, value_parser = clap::value_parser!(u32).range(250..=30000))]
    bitrate: u32,
    #[arg(long, value_enum, default_value_t = media::Encoder::Auto)]
    encoder: media::Encoder,
    #[arg(long, value_enum, default_value_t = policy::Profile::Fixed)]
    profile: policy::Profile,
}

const RECOVERED_HOST_ENV: &str = "ZDESK_RECOVERED_HOST";

fn main() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let result = runtime.block_on(run());
    runtime.shutdown_timeout(Duration::from_secs(3));
    if result
        .as_ref()
        .is_err_and(|error| error.is::<tailscale::RestartAfterOutage>())
    {
        use std::os::unix::process::CommandExt;

        tracing::info!("restarting the embedded Tailscale host transport");
        return Err(std::process::Command::new(std::env::current_exe()?)
            .args(std::env::args_os().skip(1))
            .env(RECOVERED_HOST_ENV, "1")
            .exec())
        .context("restart the ZDesk host after the network changed");
    }
    result
}

async fn run() -> Result<()> {
    let cli = Cli::parse();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();
    match cli.command {
        Command::Identity { file } => println!("{}", Identity::load_or_generate(&file)?.public()),
        Command::LanLink { address, identity } => {
            println!(
                "{}",
                LanLink::new(address, Identity::load(&identity)?.public())?.encode()?
            );
        }
        Command::AuthorizeMonitor { token_file } => {
            ensure!(
                !rustix::process::geteuid().is_root(),
                "authorize monitors as the desktop user"
            );
            hyprland_input::socket_path()?;
            timeout(
                Duration::from_secs(60),
                portal::authorize_monitor(&token_file),
            )
            .await
            .context("monitor approval timed out")??;
            tracing::info!("saved portal authorization for the selected monitor");
        }
        Command::TailscaleLogin {
            config,
            hostname,
            json,
            auth_key_stdin,
        } => {
            if auth_key_stdin {
                enroll::with_auth_key(config, hostname).await?;
            } else {
                enroll::run(&config, &hostname, json).await?;
            }
        }
        Command::TailscaleForget { account } => {
            let identity = pairing::default_identity_path()?;
            let directory = identity
                .parent()
                .context("Invalid ZDesk configuration path")?;
            account_removal::forget(directory, &account)?;
        }
        Command::Probe { x11_display } => {
            gstreamer::init()?;
            let x11 = x11_display.as_deref().map(x11::capabilities).transpose()?;
            let monitors = x11_display.as_deref().map(x11::monitors).transpose()?;
            let wayland = timeout(Duration::from_secs(2), portal::probe()).await.ok();
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "architecture": std::env::consts::ARCH,
                    "session_type": std::env::var("XDG_SESSION_TYPE").ok(),
                    "wayland_display_present": std::env::var_os("WAYLAND_DISPLAY").is_some(),
                    "gstreamer_factories": media::installed_features().into_iter().collect::<std::collections::BTreeMap<_, _>>(),
                    "verified_x11_extensions": x11,
                    "x11_monitors": monitors,
                    "xdg_portal": wayland,
                }))?
            );
        }
        Command::Serve(args) => {
            let Serve {
                bind,
                show_lan_link,
                rendezvous,
                internet_profile,
                tailscale_config,
                tailscale_port,
                identity,
                pair,
                pair_workspace,
                pair_tailnet,
                pair_image,
                dashboard_socket,
                viewers,
                controllers,
                workspace,
                audio,
                x11_display,
                x11_monitor,
                wayland,
                hyprland_input,
                monitor_permission,
                width,
                height,
                fps,
                bitrate,
                encoder,
                profile,
            } = *args;
            ensure!(
                !rustix::process::geteuid().is_root(),
                "run ZDesk as the desktop user"
            );
            let bind = match bind {
                Some(address) => Some(address),
                None if (rendezvous.is_none() && tailscale_config.is_none())
                    || (pair.is_some() && !pair_tailnet) =>
                {
                    Some(pairing::default_bind()?)
                }
                None => None,
            };
            ensure!(
                bind.is_none_or(|address| private_address(address.ip())),
                "bind explicitly to a private interface or loopback"
            );
            let format = VideoFormat { width, height, fps }.validate()?;
            ensure!(
                !format.is_large() || fps <= 30,
                "stream resolutions above 1080p support up to 30 FPS"
            );
            let managed = identity.is_none();
            let identity_path = identity.map_or_else(pairing::default_identity_path, Ok)?;
            let roster = identity_path.with_extension("paired.json");
            let pairing_enabled = managed || pair.is_some() || roster.try_exists()?;
            let identity = Arc::new(if managed || pair.is_some() {
                Identity::load_or_generate(&identity_path)?
            } else {
                Identity::load(&identity_path)?
            });
            let link_certificate = show_lan_link.then(|| identity.public());
            let mut peers = Vec::new();
            for (files, control) in [(viewers, false), (controllers, true)] {
                for file in files {
                    let certificate = decode_certificate(
                        &std::fs::read_to_string(file)
                            .context("read trusted public certificate")?,
                    )?;
                    ensure!(
                        peers
                            .iter()
                            .all(|peer: &Trust| peer.certificate != certificate),
                        "duplicate trusted device"
                    );
                    peers.push(Trust {
                        certificate,
                        control,
                    });
                }
            }
            let invite_access = pairing::workspace_access(&pair_workspace)?;
            let (workspace_peers, file_root) = workspace.load()?;
            ensure!(
                !file_root
                    .as_deref()
                    .is_some_and(workspace::FileRoot::system)
                    || !invite_access.files
                    || invite_access.files_read_only,
                "System Files requires the files-read pairing capability"
            );
            let file_scope = file_root
                .as_deref()
                .map(workspace::FileRoot::scope)
                .transpose()?;
            ensure!(
                !invite_access.files || file_scope.is_some(),
                "pairing for file access requires --file-root"
            );
            let audio_source = audio.audio_source.map(audio::Source::monitor).transpose()?;
            let audio_listeners = audio
                .audio_listeners
                .iter()
                .map(|file| decode_certificate(&std::fs::read_to_string(file)?))
                .collect::<Result<Vec<_>>>()?;
            let mut has_desktop = !peers.is_empty() || pair.is_some();
            let mut has_controller = peers.iter().any(|peer| peer.control);
            let server = if pairing_enabled {
                let host = PairingHost::new(
                    identity.clone(),
                    peers,
                    workspace_peers,
                    audio_listeners,
                    roster,
                    file_scope.clone(),
                )?;
                has_desktop |= host.has_desktop_peer()?;
                has_controller |= host.has_controller()?;
                Authentication::Pairing(Arc::new(host))
            } else {
                Authentication::Static(Arc::new(
                    SignalingServer::with_workspace(&identity, peers, workspace_peers)?
                        .with_audio_access(audio_listeners)?,
                ))
            };
            has_controller |= pair == Some(Access::Control);
            ensure!(
                has_controller || !hyprland_input,
                "enable a controller grant for Hyprland input"
            );
            let input_socket = hyprland_input
                .then(hyprland_input::socket_path)
                .transpose()?;
            if let Some(path) = &monitor_permission {
                monitor_permission::load(path)?;
            }
            let backend = has_desktop
                .then(|| {
                    Backend::select(
                        x11_display.clone(),
                        x11_monitor,
                        wayland,
                        has_controller,
                        input_socket,
                        monitor_permission,
                    )
                })
                .transpose()?;
            if matches!(
                backend,
                Some(Backend::Wayland {
                    input_socket: None,
                    ..
                })
            ) && has_controller
            {
                match timeout(Duration::from_secs(2), portal::probe()).await {
                    Ok(capabilities) if capabilities["keyboard_and_pointer_available"] == false => {
                        tracing::warn!(
                            "Wayland RemoteDesktop portal does not currently provide keyboard and pointer control; controller sessions need a compatible compositor portal. Run zdesk-host probe for details."
                        );
                    }
                    Err(_) => tracing::warn!(
                        "Wayland portal capability check timed out; controller sessions need a RemoteDesktop portal with keyboard and pointer support."
                    ),
                    _ => {}
                }
            }
            let internet = rendezvous
                .zip(internet_profile)
                .map(|(address, path)| {
                    ensure!(
                        address.is_ipv4(),
                        "Internet sessions currently require IPv4"
                    );
                    let profile = Internet::parse(
                        &std::fs::read_to_string(path).context("read Internet profile")?,
                    )?;
                    internet::Registration::new(address, identity, profile)
                })
                .transpose()?;
            serve(
                bind,
                link_certificate,
                internet,
                tailscale_config.map(|path| (path, tailscale_port.unwrap_or(47950))),
                pair.map(|access| Invite {
                    access,
                    workspace: invite_access,
                    file_scope,
                    tailnet: pair_tailnet,
                    image: pair_image,
                    dashboard_socket,
                }),
                server,
                Sessions {
                    backend,
                    file_root,
                    clipboard_display: x11_display,
                    audio_source,
                    handoff: None,
                    media: media::Settings {
                        format,
                        bitrate,
                        encoder,
                        profile,
                    },
                },
            )
            .await?;
        }
    }
    Ok(())
}

#[derive(Clone)]
enum Backend {
    X11 {
        display: String,
        monitor: Option<String>,
    },
    Wayland {
        input_socket: Option<PathBuf>,
        monitor_permission: Option<Arc<tokio::sync::Mutex<PathBuf>>>,
    },
}

impl Backend {
    fn select(
        display: Option<String>,
        monitor: Option<String>,
        wayland: bool,
        control: bool,
        input_socket: Option<PathBuf>,
        monitor_permission: Option<PathBuf>,
    ) -> Result<Self> {
        if wayland
            || (display.is_none()
                && monitor.is_none()
                && std::env::var_os("WAYLAND_DISPLAY").is_some())
        {
            return Ok(Self::Wayland {
                input_socket,
                monitor_permission: monitor_permission
                    .map(tokio::sync::Mutex::new)
                    .map(Arc::new),
            });
        }
        let display = display
            .or_else(|| std::env::var("DISPLAY").ok())
            .context("select an authorized Wayland or X11 session")?;
        x11::validate_display(&display)?;
        if control {
            ensure!(
                x11::capabilities(&display)?.contains(&"XTEST"),
                "XTest is unavailable"
            );
        }
        if let Some(name) = &monitor {
            x11::select_monitor(&display, name)?;
        }
        Ok(Self::X11 { display, monitor })
    }
}

#[derive(Clone)]
struct Sessions {
    backend: Option<Backend>,
    file_root: Option<Arc<workspace::FileRoot>>,
    clipboard_display: Option<String>,
    audio_source: Option<audio::Source>,
    media: media::Settings,
    handoff: Option<Arc<handoff::Handoff>>,
}

impl Sessions {
    fn desktop_candidate<S>(
        &self,
        tls: &tokio_rustls::server::TlsStream<S>,
        grant: SessionGrant,
    ) -> Result<Option<handoff::Waiting<'_>>> {
        if !matches!(grant, SessionGrant::Desktop { .. }) {
            return Ok(None);
        }
        let Some(handoff) = &self.handoff else {
            return Ok(None);
        };
        handoff.queue(peer_id(tls)?).map(Some)
    }

    fn activate<'a, S>(
        &'a self,
        tls: &tokio_rustls::server::TlsStream<S>,
        waiting: Option<handoff::Waiting<'a>>,
    ) -> Result<Option<handoff::Active<'a>>> {
        match (waiting, &self.handoff) {
            (Some(waiting), _) => waiting.activate().map(Some),
            (None, Some(handoff)) => handoff.activate(peer_id(tls)?).map(Some),
            (None, None) => Ok(None),
        }
    }
}

fn peer_id<S>(tls: &tokio_rustls::server::TlsStream<S>) -> Result<String> {
    let certificate = tls
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|certificates| certificates.first())
        .context("Missing authorized device certificate")?;
    Ok(zdesk_core::pairing::device_id(certificate))
}

const SESSION_HANDOVER_WAIT: Duration = Duration::from_secs(8);

async fn admit_session(
    session: Arc<Semaphore>,
    signaling: &mut (impl AsyncWrite + Unpin),
) -> Result<OwnedSemaphorePermit> {
    if let Ok(Ok(permit)) = timeout(SESSION_HANDOVER_WAIT, session.acquire_owned()).await {
        return Ok(permit);
    }
    let _ = timeout(Duration::from_millis(300), signaling.shutdown()).await;
    anyhow::bail!("another ZDesk session is active");
}

async fn serve(
    bind: Option<SocketAddr>,
    link_certificate: Option<String>,
    internet: Option<internet::Registration>,
    tailnet: Option<(PathBuf, u16)>,
    invite: Option<Invite>,
    server: Authentication,
    mut sessions: Sessions,
) -> Result<()> {
    let listener = if let Some(bind) = bind {
        let listener = TcpListener::bind(bind).await?;
        let address = listener.local_addr()?;
        if let Some(certificate) = link_certificate {
            println!("{}", LanLink::new(address, certificate)?.encode()?);
        }
        tracing::info!(%address, "ZDesk LAN listener ready");
        Some(listener)
    } else {
        None
    };
    let handshakes = Arc::new(Semaphore::new(4));
    let session = Arc::new(Semaphore::new(1));
    let (stop, stopped) = watch::channel(false);
    let mut tasks = JoinSet::new();
    let lan_pairing = invite.as_ref().is_some_and(|invite| !invite.tailnet);
    let tailnet_pairing = invite.as_ref().is_some_and(|invite| invite.tailnet);
    let managed_dashboard = invite
        .as_ref()
        .is_some_and(|invite| invite.dashboard_socket.is_some());
    sessions.handoff = managed_dashboard.then(|| Arc::new(handoff::Handoff::default()));
    let tailnet_account = tailnet.as_ref().map(|(path, _)| {
        path.parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str())
            .filter(|name| account_removal::is_profile_id(name))
            .unwrap_or("legacy")
            .to_owned()
    });
    if let Some(internet) = internet {
        let registration = internet.run(
            server.clone(),
            Arc::clone(&session),
            sessions.clone(),
            stopped.clone(),
        );
        tasks.spawn(async move {
            registration.await;
            Ok(())
        });
    }
    let tailnet_address = if let Some((path, port)) = tailnet {
        let node = zdesk_core::tailscale::Node::start(path).await?;
        let listener = node.listen(port)?;
        let address = SocketAddr::from((node.address(), port));
        tracing::info!(%address, "ZDesk Tailscale listener ready");
        let server = server.clone();
        let session = Arc::clone(&session);
        let sessions = sessions.clone();
        let stopped = stopped.clone();
        tasks.spawn(async move {
            let result = tailscale::serve(
                node,
                listener,
                server,
                tailnet_pairing,
                session,
                sessions,
                stopped,
            )
            .await;
            if managed_dashboard
                || result
                    .as_ref()
                    .is_err_and(|error| error.is::<tailscale::RestartAfterOutage>())
            {
                result?;
            } else if let Err(error) = result {
                tracing::warn!(%error, "Tailscale listener stopped");
            }
            Ok(())
        });
        Some(address)
    } else {
        None
    };
    let invitation = if let Some(mut invite) = invite {
        let address = if invite.tailnet {
            tailnet_address.context("Tailscale pairing requires an active Tailscale listener")?
        } else {
            listener
                .as_ref()
                .context("LAN pairing requires a LAN listener")?
                .local_addr()?
        };
        if let Some(socket) = invite.dashboard_socket.take() {
            let Authentication::Pairing(pairs) = &server else {
                anyhow::bail!("dashboard pairing unavailable");
            };
            let dashboard = dashboard::Control::bind(
                socket,
                invite,
                address,
                tailnet_account,
                pairs.clone(),
                session.clone(),
                sessions
                    .handoff
                    .clone()
                    .context("Missing dashboard handoff control")?,
            )?
            .with_desktop(sessions.backend.as_ref())
            .await;
            tasks.spawn(dashboard.run(stopped.clone()));
            None
        } else if invite.image.is_some()
            && std::env::var_os(RECOVERED_HOST_ENV).as_deref() == Some("1".as_ref())
        {
            tracing::info!(
                "paired devices are ready; the previous QR image expired during host recovery"
            );
            None
        } else {
            invite.show(&server, address)?;
            Some((invite, address))
        }
    } else {
        None
    };
    let mut renew_invite = match &invitation {
        Some((invite, _)) => invite.renew_from_terminal()?,
        None => None,
    };
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let outcome = loop {
        tokio::select! {
            result = tokio::signal::ctrl_c() => break result.map_err(anyhow::Error::from),
            _ = terminate.recv() => break Ok(()),
            renewed = async {
                match &mut renew_invite {
                    Some(receive) => receive.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                if renewed.is_none() {
                    renew_invite = None;
                } else if let Some((invite, address)) = &invitation
                    && let Err(error) = invite.show(&server, *address)
                {
                    tracing::warn!(%error, "could not create a new pairing QR");
                }
            }
            Some(result) = tasks.join_next() => {
                if let Err(error) = result.context("host task stopped").and_then(|result| result) {
                    break Err(error);
                }
            },
            accepted = async {
                match &listener {
                    Some(listener) => listener.accept().await,
                    None => std::future::pending().await,
                }
            } => {
                let (socket, address) = accepted?;
                if !private_address(address.ip()) {
                    continue;
                }
                let Ok(handshake) = Arc::clone(&handshakes).try_acquire_owned() else { continue };
                let server = server.clone();
                let session = Arc::clone(&session);
                let sessions = sessions.clone();
                let mut stopped = stopped.clone();
                tasks.spawn(async move {
                    let authenticated = tokio::select! {
                        result = server.accept(socket, lan_pairing) => result,
                        _ = stopped.changed() => return Ok(()),
                    };
                    let (mut tls, previous_grant) = match authenticated {
                        Ok(Some(value)) => value,
                        Ok(None) => {
                            tracing::info!("a new ZDesk device was paired");
                            return Ok(());
                        }
                        Err(error) => {
                            tracing::debug!(%error, "connection rejected");
                            return Ok(());
                        }
                    };
                    let wait = match sessions.desktop_candidate(&tls, previous_grant) {
                        Ok(wait) => wait,
                        Err(error) => {
                            tracing::debug!(%error, "desktop admission rejected");
                            return Ok(());
                        }
                    };
                    let admitted = tokio::select! {
                        _ = stopped.changed() => return Ok(()),
                        result = admit_session(session, &mut tls) => result,
                    };
                    drop(handshake);
                    let Ok(_lease) = admitted else {
                        tracing::debug!("authorized connection timed out waiting for the active session");
                        return Ok(());
                    };
                    let active = sessions.activate(&tls, wait)?;
                    let Ok(grant) = server.signaling().and_then(|current| current.session_grant(&tls)) else {
                        tracing::debug!("paired permissions changed before session admission");
                        return Ok(());
                    };
                    let result = handoff::run(active, stopped, |mut stopped| async {
                    match grant {
                        SessionGrant::Desktop { control, audio } => {
                            let Some(backend) = sessions.backend.clone() else { return Ok(()); };
                            let peer = tokio::select! {
                                result = HostSession::accept_with_audio(tls, sessions.media.format, control, audio) => result,
                                _ = stopped.changed() => return Ok(()),
                            };
                            match peer {
                                Ok(peer) => stream(peer, backend, sessions.media, control, sessions.audio_source.clone(), stopped).await,
                                Err(error) => Err(error),
                            }
                        }
                        SessionGrant::Workspace { access } => {
                            let peer = tokio::select! {
                                result = WorkspaceSession::accept(tls, access) => result,
                                _ = stopped.changed() => return Ok(()),
                            };
                            match peer {
                                Ok(peer) => workspace::serve(peer, sessions.file_root.clone(), sessions.clipboard_display.clone(), stopped).await,
                                Err(error) => Err(error),
                            }
                        }
                    }
                    }).await;
                    if let Err(error) = result {
                        tracing::warn!(%error, "session closed");
                    }
                    Ok(())
                });
            }
        }
    };
    stop.send_replace(true);
    drop(listener);
    let cleanup = async {
        while let Some(result) = tasks.join_next().await {
            result??;
        }
        Ok::<_, anyhow::Error>(())
    };
    let cleanup = match timeout(Duration::from_secs(6), cleanup).await {
        Ok(result) => result,
        Err(_) => {
            tracing::warn!("host shutdown timed out while releasing sessions");
            Ok(())
        }
    };
    outcome.and(cleanup)
}

async fn stream(
    mut peer: HostSession,
    backend: Backend,
    mut settings: media::Settings,
    control: bool,
    audio_source: Option<audio::Source>,
    mut stopped: watch::Receiver<bool>,
) -> Result<()> {
    settings.format = peer.format;
    tracing::info!(connection_type = ?peer.connection_type, "WebRTC session established");
    let capture_backend = match backend {
        Backend::X11 { .. } => "x11",
        Backend::Wayland {
            input_socket: Some(_),
            ..
        } if control => "wayland-hyprland",
        Backend::Wayland { .. } => "wayland-portal",
    };
    let (source, mut x11, mut wayland, mut hyprland) = match backend {
        Backend::X11 { display, monitor } => {
            let monitor = monitor
                .as_deref()
                .map(|name| x11::select_monitor(&display, name))
                .transpose()?;
            let input = control
                .then(|| x11::Controller::new(&display, settings.format, monitor.as_ref()))
                .transpose()?;
            let source = media::Source::X11 { display, monitor };
            tracing::info!(
                backend = "x11",
                control,
                "opening authorized desktop session"
            );
            (source, input, None, None)
        }
        Backend::Wayland {
            input_socket,
            monitor_permission,
        } => {
            let input_socket = input_socket.filter(|_| control);
            let permission = monitor_permission
                .as_ref()
                .filter(|_| input_socket.is_some())
                .map(|file| {
                    file.try_lock()
                        .context("another monitor approval is in progress")
                })
                .transpose()?;
            let desktop = tokio::select! {
                result = timeout(Duration::from_secs(60), portal::Desktop::open(settings.format, control && input_socket.is_none(), permission.as_deref().map(PathBuf::as_path))) => result.context("Wayland approval timed out")??,
                _ = stopped.changed() => return Ok(()),
                result = peer.activity() => return Err(result.err().unwrap_or_else(|| anyhow::anyhow!("input received before Wayland approval"))),
            };
            drop(permission);
            let mut closure = desktop.closure().await?;
            let hyprland = if let Some(path) = input_socket {
                let (output, size) = desktop.approved_monitor()?;
                let bridge = tokio::select! {
                    biased;
                    _ = stopped.changed() => return Ok(()),
                    _ = closure.closed.wait_for(|closed| *closed) => return Ok(()),
                    result = hyprland_input::Bridge::open(&path, output, size, settings.format) => result?,
                };
                Some(bridge)
            } else {
                None
            };
            tracing::info!(
                backend = capture_backend,
                control,
                "opening authorized desktop session"
            );
            (
                media::Source::PipeWire(desktop.source()),
                None,
                Some((desktop, closure)),
                hyprland,
            )
        }
    };
    let monitor_input = match &source {
        media::Source::X11 {
            display,
            monitor: Some(monitor),
        } if control => Some((display.clone(), monitor.clone())),
        _ => None,
    };
    let media_origin_us = if peer.has_audio() {
        use gstreamer::prelude::ClockExt;
        gstreamer::init()?;
        Some(gstreamer::SystemClock::obtain().time().useconds())
    } else {
        None
    };
    let capture_us = |clock: Option<u64>| {
        clock
            .zip(media_origin_us)
            .map(|(clock, origin)| clock.saturating_sub(origin))
    };
    let packet_loss = (peer.connection_type != zdesk_core::rtc::ConnectionType::Lan)
        .then(|| peer.subscribe_packet_loss());
    let mut capture = media::spawn(source, settings, packet_loss);
    let mut audio = audio_source
        .filter(|_| peer.has_audio())
        .map(audio::Source::capture);
    let mut audio_open = audio.is_some();
    let mut last_audio_slot: Option<u64> = None;
    let started = Instant::now();
    let (mut frames, mut bytes) = (0u64, 0u64);
    let period = Duration::from_secs(1);
    let mut diagnostics = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    diagnostics.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let result = loop {
        tokio::select! {
            biased;
            _ = stopped.changed() => break Ok(()),
            _ = async {
                if let Some((_, closure)) = &mut wayland {
                    let _ = closure.closed.wait_for(|closed| *closed).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => break Ok(()),
            result = async {
                match &hyprland {
                    Some(bridge) => bridge.revoked().await,
                    None => std::future::pending().await,
                }
            } => break result,
            _ = capture.monitor_paused.changed(),
                if monitor_input.is_some() && capture.monitor_paused.has_changed().is_ok() => {
                    drop(x11.take());
                }
            activity = peer.activity() => match activity {
                Ok(event) => {
                    let result = if let Some(target) = &mut x11 {
                        target.apply(event)
                    } else if let Some(bridge) = &mut hyprland {
                        timeout(Duration::from_millis(500), bridge.apply(event))
                            .await
                            .context("Hyprland input delivery timed out")
                            .and_then(|result| result)
                    } else if let Some((target, _)) = &mut wayland {
                        match timeout(Duration::from_millis(500), target.apply(event)).await {
                            Ok(result) => result,
                            Err(error) => Err(error.into()),
                        }
                    } else {
                        Ok(())
                    };
                    if let Err(error) = result {
                        if error.is::<x11::MonitorUnavailable>() {
                            drop(x11.take());
                            continue;
                        }
                        break Err(error);
                    }
                    capture.pacing.mark_input();
                }
                Err(error) => break Err(error),
            },
            _ = diagnostics.tick() => {
                if let Some(status) = *capture.status.borrow() {
                    peer.send_stats(&HostStats {
                        capture_backend: capture_backend.into(),
                        encoder: status.encoder.into(),
                        profile: settings.profile.as_str().into(),
                        startup_ms: status.startup_ms,
                        fps_limit: status.budget.fps,
                        target_kbps: status.budget.bitrate,
                        frames,
                        skipped_frames: capture.pacing.skipped(),
                        bytes,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                    });
                }
            },
            packet = async {
                match &mut audio {
                    Some(audio) if audio_open => audio.packets.recv().await,
                    _ => std::future::pending().await,
                }
            } => match packet {
                Some(packet) => {
                    let skipped = last_audio_slot.replace(packet.slot)
                        .map_or(0, |last| packet.slot.saturating_sub(last).saturating_sub(1).min(250) as u16);
                    if let Err(error) = peer.send_audio_at(packet.encoded, skipped, capture_us(packet.clock_us)).await {
                        tracing::warn!(%error, "Audio delivery stopped");
                        audio_open = false;
                        if let Some(audio) = &mut audio {
                            audio.packets.close();
                        }
                    }
                }
                None => audio_open = false,
            },
            frame = capture.frames.recv() => match frame {
                Some(Ok(frame)) => {
                    if *capture.monitor_paused.borrow() {
                        continue;
                    }
                    if x11.is_none() && let Some((display, monitor)) = &monitor_input {
                        match x11::Controller::new(display, settings.format, Some(monitor)) {
                            Ok(input) => x11 = Some(input),
                            Err(error) if error.is::<x11::MonitorUnavailable>() => continue,
                            Err(error) => break Err(error),
                        }
                    }
                    bytes += frame.encoded.len() as u64;
                    frames += 1;
                    if let Err(error) = peer.send_frame_at(frame.encoded, frame.interval, capture_us(frame.clock_us)).await {
                        break Err(error);
                    }
                    if peer.take_keyframe_request() {
                        capture.keyframe.store(true, Ordering::Relaxed);
                    }
                }
                Some(Err(error)) => break Err(error),
                None => break Err(anyhow::anyhow!("capture stopped")),
            },
        }
    };
    drop(x11);
    drop(hyprland);
    if let Some((target, _)) = &mut wayland
        && let Err(error) = timeout(Duration::from_millis(500), target.release())
            .await
            .unwrap_or_else(|error| Err(error.into()))
    {
        tracing::warn!(%error, "Wayland input release failed");
    }
    drop(peer);
    drop(capture.frames);
    if let Some(audio) = audio {
        drop(audio.packets);
        audio.worker.await?;
    }
    capture.worker.await?;
    tracing::info!(
        frames,
        bytes,
        skipped_frames = capture.pacing.skipped(),
        elapsed_ms = started.elapsed().as_millis(),
        "session resources released"
    );
    result
}

fn coordinates(x: u16, y: u16, width: f64, height: f64, video: VideoFormat) -> (f64, f64) {
    let (vw, vh) = (f64::from(video.width), f64::from(video.height));
    let scale = (vw / width).min(vh / height);
    let map = |value: u16, canvas: f64, target: f64| {
        let pixel = f64::from(value) * canvas / f64::from(u16::MAX);
        ((pixel - (canvas - target * scale) / 2.0) / scale).clamp(0.0, target - 1.0)
    };
    (map(x, vw, width), map(y, vh, height))
}

#[cfg(test)]
mod admission_tests {
    use super::*;

    #[tokio::test]
    async fn authenticated_connection_waits_for_session_cleanup() -> Result<()> {
        let session = Arc::new(Semaphore::new(1));
        let active = session.clone().try_acquire_owned()?;
        let (mut signaling, _client) = tokio::io::duplex(16);
        let admitted = admit_session(session.clone(), &mut signaling);
        tokio::pin!(admitted);
        tokio::select! {
            biased;
            _ = &mut admitted => panic!("connection was admitted before session cleanup"),
            _ = std::future::ready(()) => {}
        }
        drop(active);
        let next = admitted.await?;
        assert_eq!(session.available_permits(), 0);
        drop(next);
        assert_eq!(session.available_permits(), 1);
        Ok(())
    }
}
