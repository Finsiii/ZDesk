use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail, ensure};
use bytes::Bytes;
use gstreamer::{self as gst, prelude::*};
use gstreamer_app::AppSink;
use tokio::{sync::mpsc, task::JoinHandle};

#[derive(clap::Args)]
pub(super) struct Options {
    #[arg(long, requires = "audio_listeners")]
    pub(super) audio_source: Option<String>,
    #[arg(
        long = "audio-listener",
        value_name = "CERTIFICATE",
        requires = "audio_source"
    )]
    pub(super) audio_listeners: Vec<PathBuf>,
}

#[derive(Clone)]
pub(super) struct Source(String);

impl Source {
    pub(super) fn monitor(name: String) -> Result<Self> {
        ensure!(
            name.len() <= 255
                && name.ends_with(".monitor")
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
            "Select a PulseAudio or PipeWire-Pulse output monitor ending in .monitor"
        );
        Ok(Self(name))
    }

    pub(super) fn capture(self) -> Capture {
        let (output, packets) = mpsc::channel(6);
        let worker = tokio::task::spawn_blocking(move || {
            if let Err(error) = run(&self, &output) {
                tracing::warn!(%error, "System audio stopped");
            }
        });
        Capture { packets, worker }
    }
}

pub(super) struct Packet {
    pub(super) encoded: Bytes,
    pub(super) slot: u64,
    pub(super) clock_us: Option<u64>,
}

#[derive(Default)]
struct CaptureClock {
    previous_pts: Option<u64>,
    slot: u64,
    started: bool,
}

impl CaptureClock {
    fn observe(&mut self, pts: Option<u64>) -> u64 {
        if self.started {
            let elapsed = pts
                .zip(self.previous_pts)
                .map_or(0, |(now, last)| now.saturating_sub(last));
            self.slot += (elapsed.saturating_add(10_000_000) / 20_000_000).max(1);
        }
        self.started = true;
        self.previous_pts = pts;
        self.slot
    }
}

pub(super) struct Capture {
    pub(super) packets: mpsc::Receiver<Packet>,
    pub(super) worker: JoinHandle<()>,
}

struct Pipeline(gst::Pipeline);

impl Drop for Pipeline {
    fn drop(&mut self) {
        if let Err(error) = self.0.set_state(gst::State::Null) {
            tracing::warn!(%error, "Audio capture shutdown failed");
        }
    }
}

fn run(source: &Source, output: &mpsc::Sender<Packet>) -> Result<()> {
    gst::init()?;
    if output.is_closed() {
        return Ok(());
    }
    let launch = concat!(
        "pulsesrc name=monitor buffer-time=40000 latency-time=10000 provide-clock=false ",
        "! audioconvert ! audioresample ! audio/x-raw,rate=48000,channels=2 ",
        "! opusenc bitrate=96000 frame-size=20 ",
        "! appsink name=encoded sync=false max-buffers=4 drop=true wait-on-eos=false",
    );
    let pipeline = Pipeline(
        gst::parse::launch(launch)?
            .downcast::<gst::Pipeline>()
            .map_err(|_| anyhow!("Invalid audio pipeline"))?,
    );
    pipeline
        .0
        .by_name("monitor")
        .context("Missing audio monitor source")?
        .set_property("device", &source.0);
    let encoded = pipeline
        .0
        .by_name("encoded")
        .context("Missing audio sink")?
        .downcast::<AppSink>()
        .map_err(|_| anyhow!("Invalid audio sink"))?;
    let bus = pipeline.0.bus().context("Missing audio capture bus")?;
    pipeline.0.use_clock(Some(&gst::SystemClock::obtain()));
    pipeline.0.set_state(gst::State::Playing)?;
    let mut flowing = false;
    let mut clock = CaptureClock::default();
    while !output.is_closed() {
        while let Some(message) = bus.pop() {
            match message.view() {
                gst::MessageView::Error(_) => bail!("Audio monitor unavailable"),
                gst::MessageView::Eos(_) => return Ok(()),
                _ => {}
            }
        }
        let Some(sample) = encoded.try_pull_sample(gst::ClockTime::from_mseconds(100)) else {
            continue;
        };
        let buffer = sample.buffer_owned().context("Missing audio packet")?;
        let slot = clock.observe(buffer.pts().map(gst::ClockTime::nseconds));
        let clock_us = crate::media::sample_clock_us(&sample, &pipeline.0);
        let mapped = buffer
            .into_mapped_buffer_readable()
            .map_err(|_| anyhow!("Could not map audio packet"))?;
        if !flowing {
            tracing::info!(encoder = "opusenc", "System audio running");
            flowing = true;
        }
        let _ = output.try_send(Packet {
            encoded: Bytes::from_owner(mapped),
            slot,
            clock_us,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_clock_counts_missing_slots_and_handles_reset() {
        let mut clock = CaptureClock::default();
        assert_eq!(clock.observe(Some(1_000_000)), 0);
        assert_eq!(clock.observe(Some(21_500_000)), 1);
        assert_eq!(clock.observe(Some(81_000_000)), 4);
        assert_eq!(clock.observe(Some(2_000_000)), 5);
        assert_eq!(clock.observe(None), 6);
    }

    #[test]
    fn audio_source_requires_an_explicit_output_monitor() {
        assert!(Source::monitor("zdesk_test.monitor".into()).is_ok());
        assert!(Source::monitor("default".into()).is_err());
        assert!(Source::monitor("input ! pipewire.monitor".into()).is_err());
    }
}
