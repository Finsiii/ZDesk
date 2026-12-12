mod audio;
mod hyprland_input;
mod internet;
mod media;
mod monitor_permission;
mod pacing;
mod policy;
mod portal;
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
use tokio::{
    net::TcpListener,
    sync::{Semaphore, watch},
    task::JoinSet,
    time::timeout,
};
use tracing_subscriber::EnvFilter;
use zdesk_core::{
    identity::{Identity, decode_certificate},
    lan_link::LanLink,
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
    Serve(Box<Serve>),
}

#[derive(clap::Args)]
struct Serve {
    #[arg(long, required_unless_present = "rendezvous")]
    bind: Option<SocketAddr>,
    /// Print a connection link once the LAN listener is ready.
    #[arg(long, requires = "bind")]
    show_lan_link: bool,
    #[arg(long, requires = "internet_profile")]
    rendezvous: Option<SocketAddr>,
    #[arg(long, requires = "rendezvous")]
    internet_profile: Option<PathBuf>,
    #[arg(long)]
    identity: PathBuf,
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
    #[arg(long, requires_all = ["wayland", "controllers"])]
    hyprland_input: bool,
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

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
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
                identity,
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
            ensure!(
                bind.is_none_or(|address| private_address(address.ip())),
                "bind explicitly to a private interface or loopback"
            );
            let format = VideoFormat { width, height, fps }.validate()?;
            ensure!(
                width <= 1920 && height <= 1080,
                "this H.264 profile supports up to 1920x1080"
            );
            let input_socket = hyprland_input
                .then(hyprland_input::socket_path)
                .transpose()?;
            if let Some(path) = &monitor_permission {
                monitor_permission::load(path)?;
            }
            let backend = (!viewers.is_empty() || !controllers.is_empty())
                .then(|| {
                    Backend::select(
                        x11_display.clone(),
                        x11_monitor,
                        wayland,
                        !controllers.is_empty(),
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
            ) && !controllers.is_empty()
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
            let identity = Identity::load(&identity)?;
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
            let (workspace_peers, file_root) = workspace.load()?;
            let audio_source = audio.audio_source.map(audio::Source::monitor).transpose()?;
            let audio_listeners = audio
                .audio_listeners
                .iter()
                .map(|file| decode_certificate(&std::fs::read_to_string(file)?))
                .collect::<Result<Vec<_>>>()?;
            let server = Arc::new(
                SignalingServer::with_workspace(&identity, peers, workspace_peers)?
                    .with_audio_access(audio_listeners)?,
            );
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
                server,
                Sessions {
                    backend,
                    file_root,
                    clipboard_display: x11_display,
                    audio_source,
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
}

async fn serve(
    bind: Option<SocketAddr>,
    link_certificate: Option<String>,
    internet: Option<internet::Registration>,
    server: Arc<SignalingServer>,
    sessions: Sessions,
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
    if let Some(internet) = internet {
        tasks.spawn(internet.run(
            Arc::clone(&server),
            Arc::clone(&session),
            sessions.clone(),
            stopped.clone(),
        ));
    }
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        tokio::select! {
            result = tokio::signal::ctrl_c() => { result?; break; }
            _ = terminate.recv() => break,
            Some(result) = tasks.join_next() => result?,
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
                let server = Arc::clone(&server);
                let session = Arc::clone(&session);
                let sessions = sessions.clone();
                let mut stopped = stopped.clone();
                tasks.spawn(async move {
                    let authenticated = tokio::select! {
                        result = server.accept_session(socket) => result,
                        _ = stopped.changed() => return,
                    };
                    drop(handshake);
                    let (tls, grant) = match authenticated {
                        Ok(value) => value,
                        Err(error) => {
                            tracing::debug!(%error, "connection rejected");
                            return;
                        }
                    };
                    let Ok(_lease) = session.try_acquire_owned() else {
                        tracing::debug!("authorized connection arrived during an active session");
                        return;
                    };
                    let result = match grant {
                        SessionGrant::Desktop { control, audio } => {
                            let Some(backend) = sessions.backend else { return };
                            let peer = tokio::select! {
                                result = HostSession::accept_with_audio(tls, sessions.media.format, control, audio) => result,
                                _ = stopped.changed() => return,
                            };
                            match peer {
                                Ok(peer) => stream(peer, backend, sessions.media, control, sessions.audio_source, stopped).await,
                                Err(error) => Err(error),
                            }
                        }
                        SessionGrant::Workspace { access } => {
                            let peer = tokio::select! {
                                result = WorkspaceSession::accept(tls, access) => result,
                                _ = stopped.changed() => return,
                            };
                            match peer {
                                Ok(peer) => workspace::serve(peer, sessions.file_root, sessions.clipboard_display, stopped).await,
                                Err(error) => Err(error),
                            }
                        }
                    };
                    if let Err(error) = result {
                        tracing::warn!(%error, "session closed");
                    }
                });
            }
        }
    }
    stop.send_replace(true);
    drop(listener);
    while let Some(result) = tasks.join_next().await {
        result?;
    }
    Ok(())
}

async fn stream(
    mut peer: HostSession,
    backend: Backend,
    settings: media::Settings,
    control: bool,
    audio_source: Option<audio::Source>,
    mut stopped: watch::Receiver<bool>,
) -> Result<()> {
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
    let mut capture = media::spawn(source, settings);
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
                    if let Err(error) = peer.send_audio_with_gap(packet.encoded, skipped).await {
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
                Some(Ok((encoded, duration))) => {
                    bytes += encoded.len() as u64;
                    frames += 1;
                    if let Err(error) = peer.send_frame(encoded, duration).await {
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
