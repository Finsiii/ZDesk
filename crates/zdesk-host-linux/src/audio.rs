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

pub(super) struct Capture {
    pub(super) packets: mpsc::Receiver<Bytes>,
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

fn run(source: &Source, output: &mpsc::Sender<Bytes>) -> Result<()> {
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
    pipeline.0.set_state(gst::State::Playing)?;
    let mut flowing = false;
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
        let mapped = sample
            .buffer_owned()
            .context("Missing audio packet")?
            .into_mapped_buffer_readable()
            .map_err(|_| anyhow!("Could not map audio packet"))?;
        if !flowing {
            tracing::info!(encoder = "opusenc", "System audio running");
            flowing = true;
        }
        let _ = output.try_send(Bytes::from_owner(mapped));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_source_requires_an_explicit_output_monitor() {
        assert!(Source::monitor("zdesk_test.monitor".into()).is_ok());
        assert!(Source::monitor("default".into()).is_err());
        assert!(Source::monitor("input ! pipewire.monitor".into()).is_err());
    }
}
