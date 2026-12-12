use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use bytes::Bytes;
use gstreamer::{self as gst, prelude::*};
use gstreamer_app::AppSink;
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};
use zdesk_core::protocol::VideoFormat;

use crate::{
    pacing,
    policy::{Budget, NetworkBudget, Policy, PressureMeter, Profile},
    portal::PipeWireStream,
    x11::{Monitor, MonitorUnavailable, MonitorWatch},
};

const PIPEWIRE_SOURCE: &str = "zdesk_portal_capture";
const PIPEWIRE_RESTART_LIMIT: u8 = 3;
const PIPEWIRE_RESTART_RESET: Duration = Duration::from_secs(30);
const MONITOR_RECHECK: Duration = Duration::from_millis(250);
const AUTO_ENCODERS: &[&str] = &["vah264enc", "nvh264enc", "x264enc"];
const VULKAN_ENCODER: &str = "vulkanh264enc";

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum Encoder {
    Auto,
    Vaapi,
    Nvenc,
    Vulkan,
    Software,
}

#[derive(Clone, Copy)]
pub struct Settings {
    pub format: VideoFormat,
    pub bitrate: u32,
    pub encoder: Encoder,
    pub profile: Profile,
}

pub struct Capture {
    pub frames: mpsc::Receiver<Result<EncodedFrame>>,
    pub worker: JoinHandle<()>,
    pub keyframe: Arc<AtomicBool>,
    pub pacing: Arc<pacing::Control>,
    pub status: watch::Receiver<Option<EncoderStatus>>,
    pub monitor_paused: watch::Receiver<bool>,
}

pub(super) struct EncodedFrame {
    pub(super) encoded: Bytes,
    pub(super) interval: Duration,
    pub(super) clock_us: Option<u64>,
}

#[derive(Clone, Copy)]
pub struct EncoderStatus {
    pub encoder: &'static str,
    pub startup_ms: u64,
    pub budget: Budget,
}

pub enum Source {
    X11 {
        display: String,
        monitor: Option<Monitor>,
    },
    PipeWire(Arc<PipeWireStream>),
}

pub fn installed_features() -> Vec<(&'static str, bool)> {
    ["ximagesrc", "pipewiresrc", "h264parse", "appsink"]
        .into_iter()
        .chain(AUTO_ENCODERS.iter().copied())
        .chain([VULKAN_ENCODER])
        .map(|name| (name, gst::ElementFactory::find(name).is_some()))
        .collect()
}

pub fn spawn(
    source: Source,
    settings: Settings,
    packet_loss: Option<watch::Receiver<Option<u8>>>,
) -> Capture {
    let (sender, frames) = mpsc::channel(2);
    let keyframe = Arc::new(AtomicBool::new(false));
    let requested = Arc::clone(&keyframe);
    let pacing = Arc::new(pacing::Control::new(settings.format.fps));
    let pacing_worker = Arc::clone(&pacing);
    let (publish, status) = watch::channel(None);
    let (pause_monitor, monitor_paused) = watch::channel(false);
    let worker = tokio::task::spawn_blocking(move || {
        let mut last_sample = None;
        let mut run = || {
            capture(
                &source,
                settings,
                &sender,
                &requested,
                Arc::clone(&pacing_worker),
                (&publish, packet_loss.clone()),
                &mut last_sample,
            )
        };
        let mut recovery = PipeWireRecovery::default();
        while let Err(error) = run() {
            if sender.is_closed() {
                break;
            }
            if error.is::<MonitorUnavailable>()
                && let Source::X11 {
                    display,
                    monitor: Some(monitor),
                } = &source
            {
                pause_monitor.send_replace(true);
                publish.send_replace(None);
                tracing::info!("waiting for the authorized X11 monitor and its original geometry");
                loop {
                    if sender.is_closed() {
                        return;
                    }
                    std::thread::park_timeout(MONITOR_RECHECK);
                    match MonitorWatch::new(display, monitor) {
                        Ok(_) => break,
                        Err(error) if error.is::<MonitorUnavailable>() => {}
                        Err(error) => {
                            let _ = sender.blocking_send(Err(error));
                            return;
                        }
                    }
                }
                tracing::info!("reopening the authorized X11 monitor");
                pause_monitor.send_replace(false);
                continue;
            }
            if !matches!(&source, Source::PipeWire(_)) || !error.is::<PipeWireLinkLost>() {
                let _ = sender.blocking_send(Err(error));
                break;
            }
            let Some(attempt) = recovery.next_restart(Instant::now()) else {
                tracing::warn!(%error, "authorized PipeWire stream exhausted its restart limit");
                let _ = sender.blocking_send(Err(error));
                break;
            };
            tracing::warn!(%error, attempt, "reopening the authorized PipeWire stream");
            publish.send_replace(None);
        }
    });
    Capture {
        frames,
        worker,
        keyframe,
        pacing,
        status,
        monitor_paused,
    }
}

struct Pipeline(gst::Pipeline);

impl Drop for Pipeline {
    fn drop(&mut self) {
        if let Err(error) = self.0.set_state(gst::State::Null) {
            tracing::warn!(%error, "capture shutdown failed");
        }
    }
}

fn capture(
    source: &Source,
    settings: Settings,
    sender: &mpsc::Sender<Result<EncodedFrame>>,
    requested: &AtomicBool,
    pacing: Arc<pacing::Control>,
    (publish, packet_loss): (
        &watch::Sender<Option<EncoderStatus>>,
        Option<watch::Receiver<Option<u8>>>,
    ),
    last_sample: &mut Option<Instant>,
) -> Result<()> {
    gst::init()?;
    let monitor_watch = match source {
        Source::X11 {
            display,
            monitor: Some(monitor),
        } => Some(MonitorWatch::new(display, monitor)?),
        _ => None,
    };
    let candidates = match settings.encoder {
        Encoder::Auto => AUTO_ENCODERS,
        Encoder::Vaapi => &["vah264enc"],
        Encoder::Nvenc => &["nvh264enc"],
        Encoder::Vulkan => &[VULKAN_ENCODER],
        Encoder::Software => &["x264enc"],
    };
    let mut failures = Vec::new();
    let mut policy = Policy::new(settings.profile, settings.format.fps, settings.bitrate);
    policy.update_battery(settings.profile);
    pacing.set_fps(policy.budget().fps);
    for &encoder in candidates {
        if sender.is_closed() {
            return Ok(());
        }
        if let Some(monitor) = &monitor_watch {
            monitor.check()?;
        }
        if gst::ElementFactory::find(encoder).is_none() {
            failures.push(format!("{encoder} missing"));
            continue;
        }
        let (launch, _remote) = match source {
            Source::X11 { display, monitor } => (x11_source(display, monitor.as_ref()), None),
            Source::PipeWire(stream) => {
                let (launch, fd) = tokio::runtime::Handle::current().block_on(async {
                    tokio::time::timeout(Duration::from_secs(3), stream.connect(PIPEWIRE_SOURCE))
                        .await
                })??;
                (launch, Some(fd))
            }
        };
        match start(
            &launch,
            settings,
            encoder,
            policy.budget().bitrate,
            Arc::clone(&pacing),
            sender,
        ) {
            Ok(mut capture) => {
                if let Some(monitor) = &monitor_watch {
                    monitor.check()?;
                }
                capture.monitor = monitor_watch;
                let status = EncoderStatus {
                    encoder,
                    startup_ms: capture.startup.as_millis() as u64,
                    budget: policy.budget(),
                };
                tracing::info!(encoder, profile = ?settings.profile, startup_ms = status.startup_ms, "capture running");
                publish.send_replace(Some(status));
                return capture.stream(
                    settings,
                    policy,
                    &pacing,
                    sender,
                    requested,
                    (publish, status),
                    last_sample,
                    packet_loss,
                );
            }
            Err(error) if error.is::<PipeWireLinkLost>() => return Err(error),
            Err(error) => {
                tracing::warn!(encoder, %error, "encoder initialization failed");
                failures.push(format!("{encoder}: {error:#}"));
            }
        }
    }
    bail!("no usable H.264 encoder: {}", failures.join("; "))
}

pub(super) fn x11_source(display: &str, monitor: Option<&Monitor>) -> String {
    let source = format!("ximagesrc display-name=\"{display}\" use-damage=true show-pointer=true");
    let Some(monitor) = monitor else {
        return source;
    };
    let region = monitor.region;
    let endx = i32::from(region.x) + i32::from(region.width) - 1;
    let endy = i32::from(region.y) + i32::from(region.height) - 1;
    // ximagesrc uses inclusive endpoints and falls back to fullscreen if invalid.
    format!(
        "{source} startx={} starty={} endx={endx} endy={endy} ! video/x-raw,width={},height={}",
        region.x, region.y, region.width, region.height
    )
}

struct RunningCapture {
    pipeline: Pipeline,
    sink: AppSink,
    encoder: gst::Element,
    first: Option<gst::Sample>,
    startup: Duration,
    monitor: Option<MonitorWatch>,
}

fn start(
    source: &str,
    settings: Settings,
    encoder: &str,
    bitrate: u32,
    pacing: Arc<pacing::Control>,
    sender: &mpsc::Sender<Result<EncodedFrame>>,
) -> Result<RunningCapture> {
    let started = Instant::now();
    let VideoFormat { width, height, fps } = settings.format;
    let configuration = match encoder {
        "vah264enc" => {
            format!(
                "vah264enc name=encoder rate-control=cbr bitrate={bitrate} key-int-max={fps} b-frames=0"
            )
        }
        "nvh264enc" => format!(
            "nvh264enc name=encoder preset=p4 tune=ultra-low-latency rc-mode=cbr bitrate={bitrate} gop-size={fps} bframes=0 zerolatency=true"
        ),
        VULKAN_ENCODER => format!(
            "vulkanupload ! vulkanh264enc name=encoder rate-control=cbr bitrate={bitrate} idr-period={fps} num-ref-frames=1 b-frames=0"
        ),
        "x264enc" => format!(
            "x264enc name=encoder tune=zerolatency speed-preset=ultrafast bitrate={bitrate} key-int-max={fps} bframes=0"
        ),
        _ => bail!("unsupported encoder"),
    };
    let raw = if encoder == "x264enc" { "I420" } else { "NV12" };
    let adaptive = settings.profile != Profile::Fixed;
    let gate = if adaptive {
        "identity name=gate ! "
    } else {
        ""
    };
    let launch = format!(
        "{source} ! {gate}videoconvertscale add-borders=true ! video/x-raw,format={raw},width={width},height={height},framerate={fps}/1 ! {configuration} ! h264parse config-interval=-1 ! video/x-h264,alignment=au,stream-format=byte-stream,profile=constrained-baseline ! appsink name=encoded sync=false max-buffers=2 wait-on-eos=false"
    );
    let pipeline = Pipeline(
        gst::parse::launch(&launch)?
            .downcast::<gst::Pipeline>()
            .map_err(|_| anyhow!("invalid capture pipeline"))?,
    );
    let sink = pipeline
        .0
        .by_name("encoded")
        .context("missing app sink")?
        .downcast::<AppSink>()
        .map_err(|_| anyhow!("invalid app sink"))?;
    let encoder = pipeline.0.by_name("encoder").context("missing encoder")?;
    pipeline.0.use_clock(Some(&gst::SystemClock::obtain()));
    if adaptive {
        let pad = pipeline
            .0
            .by_name("gate")
            .and_then(|gate| gate.static_pad("sink"))
            .context("missing raw video pacing gate")?;
        pacing::attach(&pad, pacing, settings.profile);
    }
    pipeline.0.set_state(gst::State::Playing)?;
    while started.elapsed() < Duration::from_secs(4) && !sender.is_closed() {
        if let Some(sample) = sink.try_pull_sample(gst::ClockTime::from_mseconds(100)) {
            return Ok(RunningCapture {
                pipeline,
                sink,
                encoder,
                first: Some(sample),
                startup: started.elapsed(),
                monitor: None,
            });
        }
        check_bus(&pipeline)?;
    }
    bail!("no encoded frame before startup deadline")
}

impl RunningCapture {
    #[allow(clippy::too_many_arguments)]
    fn stream(
        &mut self,
        settings: Settings,
        mut policy: Policy,
        pacing: &pacing::Control,
        sender: &mpsc::Sender<Result<EncodedFrame>>,
        requested: &AtomicBool,
        (publish, mut status): (&watch::Sender<Option<EncoderStatus>>, EncoderStatus),
        last_sample: &mut Option<Instant>,
        mut packet_loss: Option<watch::Receiver<Option<u8>>>,
    ) -> Result<()> {
        let adaptive = settings.profile != Profile::Fixed;
        let mutable_bitrate = self
            .encoder
            .find_property("bitrate")
            .is_some_and(|property| {
                property.value_type() == u32::static_type()
                    && property.flags().contains(gst::PARAM_FLAG_MUTABLE_PLAYING)
            });
        let default_duration = Duration::from_secs_f64(1.0 / f64::from(settings.format.fps));
        let mut previous_pts = None;
        let mut last_frame = Instant::now();
        let mut last_keyframe = last_frame;
        let mut last_keyframe_request = last_frame;
        let mut pressure = PressureMeter::new();
        let mut last_poll = last_frame;
        let mut last_battery_poll = last_frame;
        let mut budget = policy.budget();
        let mut network = NetworkBudget::default();
        while !sender.is_closed() {
            check_bus(&self.pipeline)?;
            if (adaptive || packet_loss.is_some()) && last_poll.elapsed() >= Duration::from_secs(1)
            {
                last_poll = Instant::now();
                if adaptive && last_battery_poll.elapsed() >= Duration::from_secs(5) {
                    last_battery_poll = last_poll;
                    policy.update_battery(settings.profile);
                }
                if adaptive && let Some(sample) = pressure.sample() {
                    policy.observe(sample);
                }
                let mut next = policy.budget();
                let recent_loss = packet_loss
                    .as_mut()
                    .filter(|loss| matches!(loss.has_changed(), Ok(true)))
                    .and_then(|loss| *loss.borrow_and_update());
                if let Some(loss) = recent_loss {
                    network.observe(loss);
                }
                if mutable_bitrate {
                    next.bitrate = network.bitrate(next.bitrate);
                }
                if next != budget {
                    if mutable_bitrate && next.bitrate != budget.bitrate {
                        self.encoder.set_property("bitrate", next.bitrate);
                        status.budget.bitrate = next.bitrate;
                    }
                    pacing.set_fps(next.fps);
                    status.budget.fps = next.fps;
                    publish.send_replace(Some(status));
                    tracing::info!(
                        fps = next.fps,
                        requested_kbps = next.bitrate,
                        applied_kbps = status.budget.bitrate,
                        loss_percent = ?recent_loss.map(|value| f32::from(value) * 100.0 / 256.0),
                        "updated streaming budget"
                    );
                    budget = next;
                }
            }
            if last_keyframe_request.elapsed() >= Duration::from_millis(400)
                && (requested.swap(false, Ordering::Relaxed)
                    || adaptive && last_keyframe.elapsed() >= Duration::from_secs(2))
            {
                let event = gstreamer_video::UpstreamForceKeyUnitEvent::builder()
                    .all_headers(true)
                    .build();
                if let Some(pad) = self.sink.static_pad("sink") {
                    pad.push_event(event);
                }
                last_keyframe_request = Instant::now();
            }
            let sample = self.first.take().or_else(|| {
                self.sink
                    .try_pull_sample(gst::ClockTime::from_mseconds(100))
            });
            if let Some(monitor) = &self.monitor {
                monitor.check()?;
            }
            let Some(sample) = sample else {
                ensure!(
                    last_frame.elapsed() < Duration::from_secs(5),
                    "capture stopped producing frames"
                );
                continue;
            };
            last_frame = Instant::now();
            let buffer = sample.buffer_owned().context("missing encoded buffer")?;
            let clock_us = sample_clock_us(&sample, &self.pipeline.0);
            if !buffer.flags().contains(gst::BufferFlags::DELTA_UNIT) {
                last_keyframe = last_frame;
            }
            let pts = buffer.pts().map(gst::ClockTime::nseconds);
            let source_duration = pts
                .zip(previous_pts)
                .and_then(|(now, last)| now.checked_sub(last))
                .filter(|value| *value > 0)
                .map(Duration::from_nanos);
            let wall_duration = last_sample
                .replace(last_frame)
                .map(|at| last_frame.duration_since(at));
            let duration = source_duration
                .or(wall_duration)
                .unwrap_or(default_duration);
            previous_pts = pts;
            let mapped = buffer
                .into_mapped_buffer_readable()
                .map_err(|_| anyhow!("could not map encoded data"))?;
            if sender
                .blocking_send(Ok(EncodedFrame {
                    encoded: Bytes::from_owner(mapped),
                    interval: duration,
                    clock_us,
                }))
                .is_err()
            {
                return Ok(());
            }
        }
        Ok(())
    }
}

pub(super) fn sample_clock_us(sample: &gst::Sample, pipeline: &gst::Pipeline) -> Option<u64> {
    let pts = sample.buffer()?.pts()?;
    let segment = sample.segment()?.downcast_ref::<gst::ClockTime>()?;
    let start = pipeline.base_time()?.nseconds();
    let running = segment.to_running_time(pts)?.nseconds();
    start.checked_add(running).map(|nanos| nanos / 1_000)
}

#[derive(Default)]
struct PipeWireRecovery {
    attempts: u8,
    last_restart: Option<Instant>,
}

impl PipeWireRecovery {
    fn next_restart(&mut self, now: Instant) -> Option<u8> {
        if self
            .last_restart
            .is_some_and(|previous| now.duration_since(previous) >= PIPEWIRE_RESTART_RESET)
        {
            self.attempts = 0;
        }
        if self.attempts == PIPEWIRE_RESTART_LIMIT {
            return None;
        }
        self.last_restart = Some(now);
        self.attempts += 1;
        Some(self.attempts)
    }
}

#[derive(Debug)]
struct PipeWireLinkLost;

impl std::fmt::Display for PipeWireLinkLost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PipeWire disconnected the authorized capture source")
    }
}

impl std::error::Error for PipeWireLinkLost {}

fn bus_error(error: &gst::message::Error) -> anyhow::Error {
    let cause = error.error();
    let source = error.src().map(|object| object.name());
    if source.as_deref() == Some(PIPEWIRE_SOURCE) && cause.matches(gst::ResourceError::NotFound) {
        return PipeWireLinkLost.into();
    }
    anyhow!("{cause}").context(format!(
        "capture element {}",
        source.as_deref().unwrap_or("unknown")
    ))
}

fn check_bus(pipeline: &Pipeline) -> Result<()> {
    let bus = pipeline.0.bus().context("missing capture bus")?;
    while let Some(message) = bus.pop() {
        match message.view() {
            gst::MessageView::Error(error) => return Err(bus_error(error)),
            gst::MessageView::Eos(_) => bail!("capture source ended"),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipewire_retries_are_bounded_and_reset_after_an_uninterrupted_interval() {
        let mut recovery = PipeWireRecovery::default();
        let start = Instant::now();
        let mut now = start;
        for attempt in 1..=PIPEWIRE_RESTART_LIMIT {
            now = start + Duration::from_secs(u64::from(attempt));
            assert_eq!(recovery.next_restart(now), Some(attempt));
        }
        assert_eq!(recovery.next_restart(now + Duration::from_secs(1)), None);
        assert_eq!(recovery.next_restart(now + PIPEWIRE_RESTART_RESET), Some(1));
    }

    #[test]
    fn only_lost_portal_source_links_allow_recovery() {
        gst::init().unwrap();
        let source = gst::Pipeline::with_name(PIPEWIRE_SOURCE);
        let encoder = gst::Pipeline::with_name("encoder");
        for (origin, code, recoverable) in [
            (&source, gst::ResourceError::NotFound, true),
            (&source, gst::ResourceError::Busy, false),
            (&encoder, gst::ResourceError::NotFound, false),
        ] {
            let message = gst::message::Error::builder(code, "fixture failure")
                .src(origin)
                .build();
            let gst::MessageView::Error(error) = message.view() else {
                panic!("expected an error message");
            };
            assert_eq!(bus_error(error).is::<PipeWireLinkLost>(), recoverable);
        }
    }
}
