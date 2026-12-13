use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, AtomicU64, Ordering},
    },
    time::Instant,
};

use gstreamer::{self as gst, prelude::*};
use gstreamer_video::{VideoFormat, VideoFrameExt, VideoFrameRef, VideoInfo};

use crate::policy::{Pacer, Profile};

const MOTION_HOLD_NS: u64 = 500_000_000;
const INPUT_HOLD_MS: u64 = 650;
const GRID_WIDTH: usize = 16;
const GRID_HEIGHT: usize = 12;
type Sample = [[u8; 3]; GRID_WIDTH * GRID_HEIGHT];

pub struct Control {
    start: Instant,
    input_until_ms: AtomicU64,
    fps: AtomicU16,
    active_fps: AtomicU16,
    skipped: AtomicU64,
}

impl Control {
    pub fn new(fps: u16) -> Self {
        Self {
            start: Instant::now(),
            input_until_ms: AtomicU64::new(0),
            fps: AtomicU16::new(fps),
            active_fps: AtomicU16::new(fps),
            skipped: AtomicU64::new(0),
        }
    }

    pub fn mark_input(&self) {
        self.input_until_ms
            .store(self.elapsed_ms() + INPUT_HOLD_MS, Ordering::Relaxed);
    }

    pub fn set_fps(&self, fps: u16) {
        self.fps.store(fps, Ordering::Relaxed);
    }

    pub fn skipped(&self) -> u64 {
        self.skipped.load(Ordering::Relaxed)
    }

    pub fn active_fps(&self, profile: Profile) -> u16 {
        if profile == Profile::Fixed {
            self.fps.load(Ordering::Relaxed)
        } else {
            self.active_fps.load(Ordering::Relaxed)
        }
    }

    fn elapsed_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
}

#[derive(Default)]
struct StreamPacing {
    pacing: Pacer,
    previous: Option<Sample>,
    format: Option<VideoInfo>,
    moving_until: u64,
}

pub fn attach(pad: &gst::Pad, control: Arc<Control>, profile: Profile) {
    let stream = Mutex::new(StreamPacing::default());
    pad.add_probe(
        gst::PadProbeType::BUFFER | gst::PadProbeType::EVENT_DOWNSTREAM,
        move |_, probe| {
            let Ok(mut stream) = stream.lock() else {
                return gst::PadProbeReturn::Remove;
            };
            if let Some(event) = probe.event() {
                if let gst::EventView::Caps(caps) = event.view() {
                    let caps = caps.caps();
                    let mapped = caps
                        .features(0)
                        .is_some_and(|f| f.contains("memory:SystemMemory"));
                    stream.format = mapped.then(|| VideoInfo::from_caps(caps).ok()).flatten();
                    stream.previous = None;
                }
                return gst::PadProbeReturn::Ok;
            }
            let Some(buffer) = probe.buffer() else {
                return gst::PadProbeReturn::Ok;
            };
            let ns = buffer
                .pts()
                .map(gst::ClockTime::nseconds)
                .unwrap_or_else(|| control.start.elapsed().as_nanos() as u64);
            let image = stream
                .format
                .as_ref()
                .and_then(|format| sample(buffer, format));
            let moving = match (&image, &stream.previous) {
                (Some(new), Some(old)) => changed(new, old),
                _ => true,
            };
            stream.previous = image;
            if moving {
                stream.moving_until = ns.saturating_add(MOTION_HOLD_NS);
            }
            let limit = control.fps.load(Ordering::Relaxed);
            let interactive = control.elapsed_ms() < control.input_until_ms.load(Ordering::Relaxed);
            let fps = if interactive || ns < stream.moving_until {
                limit
            } else {
                limit.min(profile.quiet_fps())
            };
            control.active_fps.store(fps, Ordering::Relaxed);
            if stream.pacing.admit(ns, fps) {
                gst::PadProbeReturn::Ok
            } else {
                control.skipped.fetch_add(1, Ordering::Relaxed);
                gst::PadProbeReturn::Drop
            }
        },
    );
}

fn sample(buffer: &gst::Buffer, info: &VideoInfo) -> Option<Sample> {
    use VideoFormat::*;
    let (step, offset) = match info.format() {
        Bgrx | Rgbx | Bgra | Rgba => (4, 0),
        Xbgr | Xrgb | Abgr | Argb => (4, 1),
        Bgr | Rgb => (3, 0),
        I420 | Yv12 | Nv12 | Nv21 | Gray8 => (1, 0),
        _ => return None,
    };
    let frame = VideoFrameRef::from_buffer_ref_readable(buffer, info).ok()?;
    let data = frame.plane_data(0).ok()?;
    let stride = usize::try_from(frame.plane_stride()[0]).ok()?;
    let width = frame.width() as usize;
    let height = frame.height() as usize;
    let mut samples = [[0; 3]; GRID_WIDTH * GRID_HEIGHT];
    for (index, output) in samples.iter_mut().enumerate() {
        let x = (2 * (index % GRID_WIDTH) + 1) * width / (2 * GRID_WIDTH);
        let y = (2 * (index / GRID_WIDTH) + 1) * height / (2 * GRID_HEIGHT);
        let start = y * stride + x * step + offset;
        if step == 1 {
            output[0] = *data.get(start)?;
        } else {
            output.copy_from_slice(data.get(start..start + 3)?);
        }
    }
    Some(samples)
}

fn changed(current: &Sample, previous: &Sample) -> bool {
    let mut changes = 0;
    for (a, b) in current.iter().zip(previous) {
        let peak = a[0]
            .abs_diff(b[0])
            .max(a[1].abs_diff(b[1]))
            .max(a[2].abs_diff(b[2]));
        if peak >= 32 {
            return true;
        }
        changes += usize::from(peak >= 10);
        if changes >= 3 {
            return true;
        }
    }
    false
}
