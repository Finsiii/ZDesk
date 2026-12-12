use std::{collections::BTreeSet, fmt};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        randr::{ConnectionExt as _, MonitorInfo, NotifyMask},
        xproto::{self, Atom, ChangeWindowAttributesAux, ConnectionExt as _, EventMask, Window},
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};
use zdesk_core::protocol::{Button, Input, VideoFormat};

const MAX_MONITORS: usize = 32;
const MAX_PENDING_EVENTS: usize = 128;

pub fn validate_display(display: &str) -> Result<()> {
    let display = display
        .strip_prefix(':')
        .context("use a local X11 display such as :99")?;
    let (server, screen) = display.split_once('.').unwrap_or((display, "0"));
    ensure!(
        server.parse::<u16>().is_ok() && screen.parse::<u8>().is_ok(),
        "invalid X11 display"
    );
    Ok(())
}

pub fn connect(display: &str) -> Result<(RustConnection, usize)> {
    validate_display(display)?;
    let connection =
        x11rb::connect(Some(display)).context("connect to the authorized X11 server")?;
    Ok(connection)
}

pub fn capabilities(display: &str) -> Result<Vec<&'static str>> {
    let (connection, _) = connect(display)?;
    ["XTEST", "DAMAGE", "MIT-SHM", "XFIXES", "RANDR"]
        .into_iter()
        .filter_map(|name| {
            match connection
                .query_extension(name.as_bytes())
                .and_then(|cookie| {
                    cookie
                        .reply()
                        .map_err(|_| x11rb::errors::ConnectionError::UnknownError)
                }) {
                Ok(reply) if reply.present => Some(Ok(name)),
                Ok(_) => None,
                Err(error) => Some(Err(error.into())),
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(super) struct Region {
    pub(super) x: i16,
    pub(super) y: i16,
    pub(super) width: u16,
    pub(super) height: u16,
}

impl Region {
    fn validate(self, root_width: u16, root_height: u16) -> Result<()> {
        let limit = i32::from(i16::MAX) + 1;
        let right = i32::from(self.x) + i32::from(self.width);
        let bottom = i32::from(self.y) + i32::from(self.height);
        ensure!(
            self.x >= 0
                && self.y >= 0
                && self.width >= 2
                && self.height >= 2
                && right <= i32::from(root_width).min(limit)
                && bottom <= i32::from(root_height).min(limit),
            "X11 monitor geometry exceeds the addressable root screen"
        );
        Ok(())
    }

    fn coordinates(self, x: u16, y: u16, video: VideoFormat) -> (i16, i16) {
        let (x, y) = crate::coordinates(x, y, f64::from(self.width), f64::from(self.height), video);
        (
            (x + f64::from(self.x)) as i16,
            (y + f64::from(self.y)) as i16,
        )
    }

    fn clamp_point(self, x: i32, y: i32) -> (i16, i16) {
        let (left, top) = (i32::from(self.x), i32::from(self.y));
        (
            x.clamp(left, left + i32::from(self.width) - 1) as i16,
            y.clamp(top, top + i32::from(self.height) - 1) as i16,
        )
    }
}

impl From<&MonitorInfo> for Region {
    fn from(info: &MonitorInfo) -> Self {
        Self {
            x: info.x,
            y: info.y,
            width: info.width,
            height: info.height,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Monitor {
    pub name: String,
    #[serde(flatten)]
    pub(super) region: Region,
    primary: bool,
    #[serde(skip)]
    atom: Atom,
}

fn randr_monitors(connection: &RustConnection, root: Window) -> Result<Vec<MonitorInfo>> {
    let reply = connection.randr_get_monitors(root, true)?.reply()?;
    ensure!(
        reply.monitors.len() <= MAX_MONITORS,
        "too many active X11 monitors"
    );
    Ok(reply.monitors)
}

pub fn monitors(display: &str) -> Result<Vec<Monitor>> {
    let (connection, screen) = connect(display)?;
    if !connection.query_extension(b"RANDR")?.reply()?.present {
        return Ok(Vec::new());
    }
    let version = connection.randr_query_version(1, 5)?.reply()?;
    if (version.major_version, version.minor_version) < (1, 5) {
        return Ok(Vec::new());
    }
    let root = connection.setup().roots[screen].root;
    let entries = randr_monitors(&connection, root)?;
    let mut monitors = Vec::with_capacity(entries.len());
    for entry in &entries {
        let name = connection.get_atom_name(entry.name)?.reply()?.name;
        let Ok(name) = String::from_utf8(name) else {
            continue;
        };
        if (1..=128).contains(&name.len()) && !name.chars().any(char::is_control) {
            monitors.push(Monitor {
                name,
                region: Region::from(entry),
                primary: entry.primary,
                atom: entry.name,
            });
        }
    }
    Ok(monitors)
}

pub fn select_monitor(display: &str, name: &str) -> Result<Monitor> {
    let available = monitors(display)?;
    ensure!(!available.is_empty(), "no active RandR 1.5 monitors");
    let monitor = available
        .into_iter()
        .find(|monitor| monitor.name == name)
        .context("unknown active X11 monitor; list names with probe --x11-display")?;
    let (connection, screen) = connect(display)?;
    verify_monitor(&connection, connection.setup().roots[screen].root, &monitor)?;
    Ok(monitor)
}

fn verify_monitor(connection: &RustConnection, root: Window, monitor: &Monitor) -> Result<()> {
    let geometry = connection.get_geometry(root)?.reply()?;
    if monitor
        .region
        .validate(geometry.width, geometry.height)
        .is_err()
        || !randr_monitors(connection, root)?
            .into_iter()
            .any(|entry| entry.name == monitor.atom && Region::from(&entry) == monitor.region)
    {
        return Err(MonitorUnavailable.into());
    }
    Ok(())
}

#[derive(Debug)]
pub(super) struct MonitorUnavailable;

impl fmt::Display for MonitorUnavailable {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str("the authorized X11 monitor or its original geometry is unavailable")
    }
}

impl std::error::Error for MonitorUnavailable {}

fn subscribe_monitor(connection: &RustConnection, root: Window, monitor: &Monitor) -> Result<()> {
    connection
        .change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
        )?
        .check()?;
    connection
        .randr_select_input(
            root,
            NotifyMask::SCREEN_CHANGE
                | NotifyMask::CRTC_CHANGE
                | NotifyMask::OUTPUT_CHANGE
                | NotifyMask::RESOURCE_CHANGE,
        )?
        .check()?;
    verify_monitor(connection, root, monitor)
}

fn check_events(
    connection: &RustConnection,
    root: Window,
    monitor: Option<&Monitor>,
) -> Result<()> {
    let mut layout_changed = false;
    for _ in 0..MAX_PENDING_EVENTS {
        match connection.poll_for_event()? {
            None => {
                if layout_changed && let Some(monitor) = monitor {
                    verify_monitor(connection, root, monitor)?;
                }
                return Ok(());
            }
            Some(Event::Error(_)) => anyhow::bail!("X11 server rejected a request"),
            Some(
                Event::ConfigureNotify(_)
                | Event::RandrNotify(_)
                | Event::RandrScreenChangeNotify(_),
            ) => layout_changed = true,
            _ => {}
        }
    }
    anyhow::bail!("X11 event backlog exceeded limit")
}

pub(super) struct MonitorWatch {
    connection: RustConnection,
    root: Window,
    monitor: Monitor,
}

impl MonitorWatch {
    pub(super) fn new(display: &str, monitor: &Monitor) -> Result<Self> {
        let (connection, screen) = connect(display)?;
        let root = connection.setup().roots[screen].root;
        subscribe_monitor(&connection, root, monitor)?;
        Ok(Self {
            connection,
            root,
            monitor: monitor.clone(),
        })
    }

    pub(super) fn check(&self) -> Result<()> {
        check_events(&self.connection, self.root, Some(&self.monitor))
    }
}

pub struct Controller {
    connection: RustConnection,
    root: Window,
    region: Region,
    monitor: Option<Monitor>,
    format: VideoFormat,
    keys: BTreeSet<u8>,
    buttons: BTreeSet<u8>,
}

impl Controller {
    pub fn new(display: &str, format: VideoFormat, monitor: Option<&Monitor>) -> Result<Self> {
        let (connection, screen) = connect(display)?;
        connection
            .xtest_get_version(2, 2)?
            .reply()
            .context("XTest remote input unavailable")?;
        let root = connection.setup().roots[screen].root;
        let region = if let Some(monitor) = monitor {
            subscribe_monitor(&connection, root, monitor)?;
            monitor.region
        } else {
            let geometry = connection.get_geometry(root)?.reply()?;
            Region {
                x: 0,
                y: 0,
                width: geometry.width,
                height: geometry.height,
            }
        };
        Ok(Self {
            connection,
            root,
            region,
            monitor: monitor.cloned(),
            format,
            keys: BTreeSet::new(),
            buttons: BTreeSet::new(),
        })
    }

    pub fn apply(&mut self, input: Input) -> Result<()> {
        check_events(&self.connection, self.root, self.monitor.as_ref())?;
        match input {
            Input::Move { x, y } => {
                let (x, y) = self.region.coordinates(x, y, self.format);
                self.fake(xproto::MOTION_NOTIFY_EVENT, 0, x, y)?;
            }
            Input::Relative { x, y } if self.monitor.is_some() => {
                let pointer = self.connection.query_pointer(self.root)?.reply()?;
                let (x, y) = self.region.clamp_point(
                    i32::from(pointer.root_x) + i32::from(x),
                    i32::from(pointer.root_y) + i32::from(y),
                );
                self.fake(xproto::MOTION_NOTIFY_EVENT, 0, x, y)?;
            }
            Input::Relative { x, y } => {
                self.connection
                    .xtest_fake_input(xproto::MOTION_NOTIFY_EVENT, 1, 0, 0, x, y, 0)?;
            }
            Input::Button { button, down } => {
                let button = match button {
                    Button::Left => 1,
                    Button::Middle => 2,
                    Button::Right => 3,
                };
                if down {
                    if !self.pointer_in_capture()? {
                        return Ok(());
                    }
                    self.buttons.insert(button);
                } else if !self.buttons.remove(&button) && self.monitor.is_some() {
                    return Ok(());
                }
                self.fake(
                    if down {
                        xproto::BUTTON_PRESS_EVENT
                    } else {
                        xproto::BUTTON_RELEASE_EVENT
                    },
                    button,
                    0,
                    0,
                )?;
            }
            Input::Key { code, down } => {
                let key = (code + 8) as u8;
                if down {
                    self.keys.insert(key);
                } else {
                    self.keys.remove(&key);
                }
                self.fake(
                    if down {
                        xproto::KEY_PRESS_EVENT
                    } else {
                        xproto::KEY_RELEASE_EVENT
                    },
                    key,
                    0,
                    0,
                )?;
            }
            Input::Scroll { x, y } => {
                if !self.pointer_in_capture()? {
                    return Ok(());
                }
                for (steps, negative, positive) in [(x, 6, 7), (y, 4, 5)] {
                    let button = if steps < 0 { negative } else { positive };
                    for _ in 0..steps.unsigned_abs() {
                        self.fake(xproto::BUTTON_PRESS_EVENT, button, 0, 0)?;
                        self.fake(xproto::BUTTON_RELEASE_EVENT, button, 0, 0)?;
                    }
                }
            }
            Input::Release => return self.release(),
        }
        self.connection.flush()?;
        Ok(())
    }

    fn pointer_in_capture(&self) -> Result<bool> {
        if self.monitor.is_none() {
            return Ok(true);
        }
        let pointer = self.connection.query_pointer(self.root)?.reply()?;
        let (x, y) = (pointer.root_x, pointer.root_y);
        Ok(pointer.same_screen && self.region.clamp_point(i32::from(x), i32::from(y)) == (x, y))
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<()> {
        self.connection
            .xtest_fake_input(kind, detail, 0, self.root, x, y, 0)?;
        Ok(())
    }

    fn release(&mut self) -> Result<()> {
        for key in std::mem::take(&mut self.keys) {
            self.fake(xproto::KEY_RELEASE_EVENT, key, 0, 0)?;
        }
        for button in std::mem::take(&mut self.buttons) {
            self.fake(xproto::BUTTON_RELEASE_EVENT, button, 0, 0)?;
        }
        self.connection.flush()?;
        Ok(())
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        if let Err(error) = self.release() {
            tracing::warn!(%error, "X11 input release failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_padding_and_extremes_map_to_source() {
        let format = VideoFormat {
            width: 1280,
            height: 720,
            fps: 30,
        };
        let root = Region {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        };
        assert_eq!(root.coordinates(0, 0, format), (0, 0));
        assert_eq!(root.coordinates(u16::MAX, u16::MAX, format), (799, 599));
        let (x, y) = root.coordinates(32768, 32768, format);
        assert_eq!((x, y), (400, 300));
    }

    #[test]
    fn cropped_coordinates_are_offset_and_stay_inside_the_monitor() {
        let format = VideoFormat {
            width: 800,
            height: 600,
            fps: 30,
        };
        let region = Region {
            x: 400,
            y: 80,
            width: 320,
            height: 240,
        };
        region.validate(960, 540).unwrap();
        assert_eq!(region.coordinates(0, 0, format), (400, 80));
        assert_eq!(region.coordinates(32768, 32768, format), (560, 200));
        assert_eq!(region.coordinates(u16::MAX, u16::MAX, format), (719, 319));
        assert_eq!(region.clamp_point(900, 0), (719, 80));
        assert!(region.validate(640, 480).is_err());
        assert!(Region { x: -1, ..region }.validate(960, 540).is_err());
    }

    #[tokio::test]
    #[ignore = "run through scripts/test-x11-monitor.sh"]
    async fn isolated_x11_monitor_capture_and_input() -> Result<()> {
        use gstreamer::{self as gst, prelude::*};
        use gstreamer_app::AppSink;
        use gstreamer_video::{VideoFrameExt, VideoFrameRef, VideoInfo};
        use std::time::Duration;
        use tokio::{net::TcpListener, sync::watch, time::timeout};
        use x11rb::protocol::xproto::{CreateWindowAux, KeyButMask, WindowClass};
        use zdesk_core::{
            identity::Identity,
            rtc::{ClientSession, HostSession},
            signaling::{SignalingServer, Trust},
        };

        let display = std::env::var("ZDESK_ISOLATED_MONITOR_DISPLAY")?;
        let (connection, screen) = connect(&display)?;
        let screen = &connection.setup().roots[screen];
        let root = screen.root;
        let geometry = connection.get_geometry(root)?.reply()?;
        let width = geometry.width / 2;
        let height = geometry.height;
        let x = i16::try_from(width)?;
        for (name, x, color) in [
            ("ZDesk-Monitor-Left", 0, screen.black_pixel),
            ("ZDesk-Monitor-Right", x, screen.white_pixel),
        ] {
            let atom = connection
                .intern_atom(false, name.as_bytes())?
                .reply()?
                .atom;
            connection
                .randr_set_monitor(
                    root,
                    MonitorInfo {
                        name: atom,
                        x,
                        y: 0,
                        width,
                        height,
                        width_in_millimeters: u32::from(width) / 4,
                        height_in_millimeters: u32::from(height) / 4,
                        ..Default::default()
                    },
                )?
                .check()?;
            let window = connection.generate_id()?;
            connection
                .create_window(
                    x11rb::COPY_DEPTH_FROM_PARENT,
                    window,
                    root,
                    x,
                    0,
                    width,
                    height,
                    0,
                    WindowClass::INPUT_OUTPUT,
                    screen.root_visual,
                    &CreateWindowAux::new()
                        .background_pixel(color)
                        .event_mask(EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE),
                )?
                .check()?;
            connection.map_window(window)?.check()?;
        }
        let monitor = select_monitor(&display, "ZDesk-Monitor-Right")?;
        assert_eq!(
            monitor.region,
            Region {
                x,
                y: 0,
                width,
                height
            }
        );
        assert!(select_monitor(&display, "ZDesk-Missing-Monitor").is_err());
        let watch = MonitorWatch::new(&display, &monitor)?;
        let format = VideoFormat {
            width,
            height,
            fps: 30,
        };
        let mut input = Controller::new(&display, format, Some(&monitor))?;
        let move_pointer_left = || -> Result<()> {
            connection
                .warp_pointer(x11rb::NONE, root, 0, 0, 0, 0, x / 2, height as i16 / 2)?
                .check()?;
            Ok(())
        };
        let left_button = |down| Input::Button {
            button: Button::Left,
            down,
        };
        move_pointer_left()?;
        input.apply(left_button(true))?;
        let pointer = input.connection.query_pointer(root)?.reply()?;
        assert_eq!(pointer.root_x, x / 2);
        assert_eq!(pointer.mask & KeyButMask::BUTTON1, KeyButMask::default());
        input.apply(left_button(false))?;
        input.apply(Input::Scroll { x: -1, y: 1 })?;
        input.connection.query_pointer(root)?.reply()?;
        connection.get_input_focus()?.reply()?;
        assert!(
            connection.poll_for_event()?.is_none(),
            "event reached unshared monitor"
        );

        input.apply(Input::Move { x: 32768, y: 32768 })?;
        let pointer = input.connection.query_pointer(root)?.reply()?;
        assert_eq!(
            (pointer.root_x, pointer.root_y),
            (x + x / 2, height as i16 / 2)
        );
        input.apply(left_button(true))?;
        let pointer = input.connection.query_pointer(root)?.reply()?;
        assert_eq!(pointer.mask & KeyButMask::BUTTON1, KeyButMask::BUTTON1);
        move_pointer_left()?;
        input.apply(left_button(false))?;
        let pointer = input.connection.query_pointer(root)?.reply()?;
        assert_eq!(pointer.root_x, x / 2);
        assert_eq!(pointer.mask & KeyButMask::BUTTON1, KeyButMask::default());
        input.apply(Input::Relative { x: -2048, y: 0 })?;
        let pointer = input.connection.query_pointer(root)?.reply()?;
        assert_eq!(pointer.root_x, x);

        gst::init()?;
        let source = crate::media::x11_source(&display, Some(&monitor));
        let pipeline = gst::parse::launch(&format!(
            "{source} ! videoconvert ! video/x-raw,format=RGB ! appsink name=output sync=false max-buffers=1"
        ))?
        .downcast::<gst::Pipeline>()
        .expect("test pipeline");
        let sink = pipeline
            .by_name("output")
            .expect("appsink")
            .downcast::<AppSink>()
            .unwrap();
        pipeline.set_state(gst::State::Playing)?;
        let sample = sink.try_pull_sample(gst::ClockTime::from_seconds(4));
        pipeline.set_state(gst::State::Null)?;
        let sample = sample.context("no cropped X11 frame")?;
        let video = VideoInfo::from_caps(sample.caps().context("missing frame caps")?)?;
        assert_eq!(
            (video.width(), video.height()),
            (u32::from(width), u32::from(height))
        );
        let frame = VideoFrameRef::from_buffer_ref_readable(
            sample.buffer().context("missing frame buffer")?,
            &video,
        )?;
        let offset =
            (height as usize / 2) * frame.plane_stride()[0] as usize + 3 * (width as usize / 2);
        assert_eq!(&frame.plane_data(0)?[offset..offset + 3], &[255, 255, 255]);

        let other = select_monitor(&display, "ZDesk-Monitor-Left")?;
        connection.randr_delete_monitor(root, other.atom)?.check()?;
        watch.check()?;
        input.apply(Input::Move { x: 32768, y: 32768 })?;

        let host_identity = Identity::generate()?;
        let client_identity = Identity::generate()?;
        let server = SignalingServer::new(
            &host_identity,
            vec![Trust {
                certificate: client_identity.certificate(),
                control: true,
            }],
        )?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let backend = crate::Backend::X11 {
            display,
            monitor: Some(monitor.name.clone()),
        };
        let settings = crate::media::Settings {
            format,
            bitrate: 1000,
            encoder: crate::media::Encoder::Software,
            profile: crate::policy::Profile::Fixed,
        };
        let (stop, stopped) = watch::channel(false);
        let host = tokio::spawn(async move {
            let (socket, _) = listener.accept().await?;
            let (tls, control) = server.accept(socket).await?;
            let session = HostSession::accept(tls, format, control).await?;
            crate::stream(session, backend, settings, control, None, stopped).await
        });
        let mut client =
            ClientSession::connect(address, &client_identity, host_identity.certificate()).await?;
        let deadline = Duration::from_secs(6);
        let initial = timeout(deadline, client.next_frame()).await??;
        let original = randr_monitors(&connection, root)?
            .into_iter()
            .find(|entry| entry.name == monitor.atom)
            .context("missing selected monitor")?;
        connection
            .randr_delete_monitor(root, monitor.atom)?
            .check()?;
        assert!(watch.check().unwrap_err().is::<MonitorUnavailable>());
        assert!(
            input
                .apply(Input::Move { x: 32768, y: 32768 })
                .unwrap_err()
                .is::<MonitorUnavailable>()
        );
        timeout(deadline, async {
            while let Ok(frame) = timeout(Duration::from_millis(400), client.next_frame()).await {
                frame?;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        connection.randr_set_monitor(root, original)?.check()?;
        let frame = timeout(deadline, client.next_frame()).await??;
        assert!(!frame.encoded.is_empty());
        assert!(frame.keyframe && frame.presentation_us > initial.presentation_us + 400_000);
        client
            .send_input(Input::Move { x: 32768, y: 32768 })
            .await?;
        stop.send_replace(true);
        timeout(deadline, host).await???;
        Ok(())
    }
}
