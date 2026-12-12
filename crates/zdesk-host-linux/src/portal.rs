use std::{
    collections::BTreeSet,
    os::fd::{AsRawFd, OwnedFd},
    path::Path,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use ashpd::{
    desktop::{
        PersistMode, Session,
        remote_desktop::{Axis, DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions},
        screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType, Stream},
    },
    zbus::Connection,
};
use futures_util::StreamExt;
use tokio::{
    sync::{oneshot, watch},
    task::JoinHandle,
    time::timeout,
};
use zdesk_core::protocol::{Button, Input, VideoFormat};

use crate::monitor_permission;

const DEVICES: DeviceType = DeviceType::KEYBOARD.union(DeviceType::POINTER);

pub async fn probe() -> serde_json::Value {
    let screencast = Screencast::new().await.ok();
    let remote = RemoteDesktop::new().await.ok();
    let controls = match &remote {
        Some(portal) => portal
            .available_device_types()
            .await
            .is_ok_and(|devices| devices.contains(DEVICES)),
        None => false,
    };
    serde_json::json!({
        "screencast_version": screencast.as_ref().map(Screencast::version),
        "remote_desktop_version": remote.as_ref().map(RemoteDesktop::version),
        "keyboard_and_pointer_available": controls,
    })
}

#[derive(Clone)]
enum Grant {
    View(Arc<Session<Screencast>>),
    Control(Arc<Session<RemoteDesktop>>),
}

struct Authorization {
    connection: Connection,
    grant: Option<Grant>,
}

impl Drop for Authorization {
    fn drop(&mut self) {
        let grant = self.grant.take();
        let connection = self.connection.clone();
        tokio::spawn(async move {
            if let Some(grant) = grant {
                let operation = async move {
                    match grant {
                        Grant::View(session) => session.close().await,
                        Grant::Control(session) => session.close().await,
                    }
                };
                match timeout(Duration::from_secs(2), operation).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => tracing::debug!(%error, "portal session close"),
                    Err(_) => tracing::warn!("portal session close timed out"),
                }
            }
            if let Err(error) = connection.close().await {
                tracing::debug!(%error, "portal connection close");
            }
        });
    }
}

pub struct Desktop {
    authorization: Authorization,
    remote: Option<RemoteDesktop>,
    stream: Arc<PipeWireStream>,
    format: VideoFormat,
    keys: BTreeSet<u16>,
    buttons: BTreeSet<i32>,
}

pub struct PipeWireStream {
    screencast: Screencast,
    grant: Grant,
    stream: Stream,
}

impl PipeWireStream {
    pub async fn connect(&self, source_name: &str) -> Result<(String, OwnedFd)> {
        let fd = match &self.grant {
            Grant::View(session) => {
                self.screencast
                    .open_pipe_wire_remote(session.as_ref(), Default::default())
                    .await?
            }
            Grant::Control(session) => {
                self.screencast
                    .open_pipe_wire_remote(session.as_ref(), Default::default())
                    .await?
            }
        };
        let target = match self.stream.pipewire_serial() {
            Some(serial) => format!("target-object={serial}"),
            None => format!("path={}", self.stream.pipe_wire_node_id()),
        };
        let pipeline = format!(
            "pipewiresrc name={source_name} fd={} {target} client-name=ZDesk keepalive-time=1000 on-disconnect=error ! videorate drop-only=true",
            fd.as_raw_fd()
        );
        Ok((pipeline, fd))
    }
}

pub struct Closure {
    pub closed: watch::Receiver<bool>,
    worker: JoinHandle<()>,
}

impl Drop for Closure {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

impl Desktop {
    pub async fn open(
        format: VideoFormat,
        control: bool,
        permission: Option<&Path>,
    ) -> Result<Self> {
        let token = permission
            .map(monitor_permission::load)
            .transpose()?
            .flatten();
        if permission.is_some() && token.is_none() {
            tracing::info!("select a monitor and enable Allow a restore token in the local dialog");
        }
        let (desktop, replacement) =
            Self::open_with_token(format, control, permission.is_some(), token.as_deref()).await?;
        if let Some(path) = permission {
            desktop.approved_monitor()?;
            let replacement = replacement
                .context("select a monitor and allow a restore token in the local dialog")?;
            monitor_permission::store(path, &replacement, token.is_some())?;
            tracing::info!("saved portal authorization for the selected monitor");
        }
        Ok(desktop)
    }

    async fn open_with_token(
        format: VideoFormat,
        control: bool,
        remember: bool,
        token: Option<&str>,
    ) -> Result<(Self, Option<String>)> {
        let mut authorization = Authorization {
            connection: Connection::session()
                .await
                .context("connect to the session bus")?,
            grant: None,
        };
        let screencast = Screencast::with_connection(authorization.connection.clone())
            .await
            .context("Wayland ScreenCast portal unavailable")?;
        ensure!(
            !remember || !control && screencast.version() >= 4,
            "monitor permission requires a ScreenCast portal with restore support"
        );
        ensure!(
            screencast
                .available_source_types()
                .await?
                .contains(SourceType::MONITOR),
            "Wayland ScreenCast portal does not offer monitor sharing"
        );
        let cursor_mode = if screencast.version() >= 2 {
            let cursors = screencast.available_cursor_modes().await?;
            if cursors.contains(CursorMode::EMBEDDED) {
                Some(CursorMode::EMBEDDED)
            } else {
                ensure!(
                    cursors.contains(CursorMode::HIDDEN),
                    "Wayland ScreenCast portal offers no supported cursor mode"
                );
                Some(CursorMode::HIDDEN)
            }
        } else {
            None
        };
        let persist = if remember {
            PersistMode::ExplicitlyRevoked
        } else {
            PersistMode::DoNot
        };
        let options = SelectSourcesOptions::default()
            .set_sources(SourceType::MONITOR)
            .set_cursor_mode(cursor_mode)
            .set_multiple(false)
            .set_persist_mode((!control && screencast.version() >= 4).then_some(persist))
            .set_restore_token(token);
        let (remote, stream, replacement) = if control {
            let remote = RemoteDesktop::with_connection(authorization.connection.clone())
                .await
                .context("Wayland RemoteDesktop portal unavailable")?;
            ensure!(
                remote.available_device_types().await?.contains(DEVICES),
                "compositor does not expose portal keyboard and pointer control"
            );
            let session = Arc::new(
                remote
                    .create_session(Default::default())
                    .await
                    .context("create the Wayland RemoteDesktop session")?,
            );
            authorization.grant = Some(Grant::Control(Arc::clone(&session)));
            remote
                .select_devices(
                    &session,
                    SelectDevicesOptions::default().set_devices(DEVICES),
                )
                .await
                .context("request Wayland keyboard and pointer devices")?
                .response()
                .context("Wayland portal declined the requested input devices")?;
            screencast
                .select_sources(session.as_ref(), options)
                .await
                .context("request a monitor for the Wayland control session")?
                .response()
                .context("Wayland portal declined the requested monitor source")?;
            let selected = remote
                .start(&session, None, Default::default())
                .await
                .context("start the Wayland RemoteDesktop portal request")?
                .response()
                .context("Wayland RemoteDesktop approval or stream initialization failed")?;
            ensure!(
                selected.devices().contains(DEVICES),
                "host did not approve Wayland input"
            );
            let stream = one_stream(selected.streams())?;
            ensure!(
                stream.size().is_some_and(|(w, h)| w > 0 && h > 0),
                "portal did not provide the monitor coordinate space"
            );
            (Some(remote), stream, None)
        } else {
            let session = Arc::new(screencast.create_session(Default::default()).await?);
            authorization.grant = Some(Grant::View(Arc::clone(&session)));
            screencast
                .select_sources(session.as_ref(), options)
                .await?
                .response()?;
            let selected = screencast
                .start(session.as_ref(), None, Default::default())
                .await?
                .response()?;
            let stream = one_stream(selected.streams())?;
            (None, stream, selected.restore_token().map(str::to_owned))
        };
        let grant = authorization
            .grant
            .clone()
            .context("missing portal authorization")?;
        let stream = Arc::new(PipeWireStream {
            screencast,
            grant,
            stream,
        });
        let desktop = Self {
            authorization,
            remote,
            stream,
            format,
            keys: BTreeSet::new(),
            buttons: BTreeSet::new(),
        };
        Ok((desktop, replacement))
    }

    pub fn source(&self) -> Arc<PipeWireStream> {
        Arc::clone(&self.stream)
    }

    pub fn approved_monitor(&self) -> Result<(&str, (i32, i32))> {
        let stream = &self.stream.stream;
        ensure!(
            stream.source_type() == Some(SourceType::MONITOR),
            "Hyprland input requires a monitor grant"
        );
        let name = stream
            .mapping_id()
            .context("portal did not identify the selected monitor")?;
        let size = stream
            .size()
            .context("portal did not describe the selected monitor size")?;
        Ok((name, size))
    }

    pub async fn closure(&self) -> Result<Closure> {
        let (message, closed) = watch::channel(false);
        let worker = match &self.authorization.grant {
            Some(Grant::View(session)) => listen(Arc::clone(session), message).await?,
            Some(Grant::Control(session)) => listen(Arc::clone(session), message).await?,
            None => anyhow::bail!("portal session already closed"),
        };
        Ok(Closure { closed, worker })
    }

    pub async fn apply(&mut self, event: Input) -> Result<()> {
        if event == Input::Release {
            return self.release().await;
        }
        let (Some(remote), Some(Grant::Control(session))) =
            (&self.remote, &self.authorization.grant)
        else {
            anyhow::bail!("Wayland control has not been authorized");
        };
        match event {
            Input::Move { x, y } => {
                let (width, height) = self
                    .stream
                    .stream
                    .size()
                    .context("missing monitor coordinate space")?;
                let (x, y) =
                    crate::coordinates(x, y, f64::from(width), f64::from(height), self.format);
                remote
                    .notify_pointer_motion_absolute(
                        session,
                        self.stream.stream.pipe_wire_node_id(),
                        x,
                        y,
                        Default::default(),
                    )
                    .await?;
            }
            Input::Relative { x, y } => {
                remote
                    .notify_pointer_motion(session, f64::from(x), f64::from(y), Default::default())
                    .await?
            }
            Input::Scroll { x, y } => {
                for (steps, axis) in [(x, Axis::Horizontal), (y, Axis::Vertical)] {
                    if steps != 0 {
                        remote
                            .notify_pointer_axis_discrete(
                                session,
                                axis,
                                i32::from(steps),
                                Default::default(),
                            )
                            .await?;
                    }
                }
            }
            Input::Key { code, down } => {
                if down {
                    self.keys.insert(code);
                }
                remote
                    .notify_keyboard_keycode(
                        session,
                        i32::from(code),
                        state(down),
                        Default::default(),
                    )
                    .await?;
                if !down {
                    self.keys.remove(&code);
                }
            }
            Input::Button { button, down } => {
                let code = match button {
                    Button::Left => 272,
                    Button::Right => 273,
                    Button::Middle => 274,
                };
                if down {
                    self.buttons.insert(code);
                }
                remote
                    .notify_pointer_button(session, code, state(down), Default::default())
                    .await?;
                if !down {
                    self.buttons.remove(&code);
                }
            }
            Input::Release => unreachable!(),
        }
        Ok(())
    }

    pub async fn release(&mut self) -> Result<()> {
        if let (Some(remote), Some(Grant::Control(session))) =
            (&self.remote, &self.authorization.grant)
        {
            for key in std::mem::take(&mut self.keys) {
                remote
                    .notify_keyboard_keycode(
                        session,
                        i32::from(key),
                        KeyState::Released,
                        Default::default(),
                    )
                    .await?;
            }
            for button in std::mem::take(&mut self.buttons) {
                remote
                    .notify_pointer_button(session, button, KeyState::Released, Default::default())
                    .await?;
            }
        }
        Ok(())
    }
}

pub async fn authorize_monitor(path: &Path) -> Result<()> {
    ensure!(
        monitor_permission::load(path)?.is_none(),
        "monitor permission already exists; choose a new token file to authorize another monitor"
    );
    let format = VideoFormat {
        width: 1280,
        height: 720,
        fps: 30,
    };
    let (desktop, replacement) = Desktop::open_with_token(format, false, true, None).await?;
    desktop.approved_monitor()?;
    let token =
        replacement.context("select a monitor and allow a restore token in the local dialog")?;
    monitor_permission::store(path, &token, false)
}

async fn listen<T>(session: Arc<Session<T>>, closed: watch::Sender<bool>) -> Result<JoinHandle<()>>
where
    T: ashpd::desktop::SessionPortal + Send + Sync + 'static,
{
    let (ready, subscribed) = oneshot::channel();
    let task = tokio::spawn(async move {
        match session.receive_closed().await {
            Ok(mut signals) => {
                if ready.send(Ok(())).is_ok() {
                    let _ = signals.next().await;
                    closed.send_replace(true);
                }
            }
            Err(error) => {
                let _ = ready.send(Err(error));
            }
        }
    });
    match timeout(Duration::from_secs(2), subscribed).await {
        Ok(result) => {
            result??;
        }
        Err(error) => {
            task.abort();
            return Err(error.into());
        }
    }
    Ok(task)
}

fn one_stream(streams: &[Stream]) -> Result<Stream> {
    ensure!(
        streams.len() == 1,
        "select one monitor in the Wayland permission dialog"
    );
    Ok(streams[0].clone())
}

fn state(down: bool) -> KeyState {
    if down {
        KeyState::Pressed
    } else {
        KeyState::Released
    }
}
