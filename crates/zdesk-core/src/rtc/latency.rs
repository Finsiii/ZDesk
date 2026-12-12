use std::{
    sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use bytes::Bytes;
use tokio::{
    sync::watch,
    time::{Instant, timeout},
};
use webrtc::data_channel::{RTCDataChannel, data_channel_state::RTCDataChannelState};

const TAG: &[u8] = b"ZDeskRTT";
const SAMPLE_TIMEOUT: Duration = Duration::from_millis(1_500);

#[derive(Default)]
pub(super) struct Probe {
    channel: OnceLock<Weak<RTCDataChannel>>,
    replies: watch::Sender<u64>,
    sequence: AtomicU64,
}

impl Probe {
    pub(super) fn attach(&self, channel: &Arc<RTCDataChannel>) {
        let _ = self.channel.set(Arc::downgrade(channel));
    }

    pub(super) fn receive(&self, record: &[u8]) -> bool {
        let Some(sequence) = probe_sequence(record) else {
            return false;
        };
        self.replies.send_replace(sequence);
        true
    }

    pub(super) async fn measure(&self) -> Option<Duration> {
        let channel = self.channel.get()?.upgrade()?;
        let sequence = self
            .sequence
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        let mut record = [0; TAG.len() + 8];
        record[..TAG.len()].copy_from_slice(TAG);
        record[TAG.len()..].copy_from_slice(&sequence.to_be_bytes());
        let mut replies = self.replies.subscribe();
        let started = Instant::now();
        timeout(SAMPLE_TIMEOUT, async {
            if channel.ready_state() != RTCDataChannelState::Open
                || channel.buffered_amount().await != 0
            {
                return None;
            }
            channel.send(&Bytes::copy_from_slice(&record)).await.ok()?;
            replies.wait_for(|reply| *reply == sequence).await.ok()?;
            Some(started.elapsed())
        })
        .await
        .ok()
        .flatten()
    }
}

pub(super) fn respond(channel: &Arc<RTCDataChannel>) {
    let channel_ref = Arc::downgrade(channel);
    let mut previous = None;
    channel.on_message(Box::new(move |message| {
        let now = Instant::now();
        let channel = channel_ref.upgrade().filter(|_| {
            !message.is_string
                && probe_sequence(&message.data).is_some()
                && previous.is_none_or(|last| now - last >= Duration::from_millis(250))
        });
        if channel.is_some() {
            previous = Some(now);
        }
        Box::pin(async move {
            if let Some(channel) = channel {
                let _ = timeout(Duration::from_millis(100), channel.send(&message.data)).await;
            }
        })
    }));
}

fn probe_sequence(record: &[u8]) -> Option<u64> {
    let sequence = record.strip_prefix(TAG)?.try_into().ok()?;
    Some(u64::from_be_bytes(sequence))
}
