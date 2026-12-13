use std::time::Duration;

use anyhow::{Context, Result, bail};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval_at, sleep_until, timeout},
};
use tokio_util::codec::LengthDelimitedCodec;

use super::workspace::MAX_WORKSPACE_RECORD_BYTES;

const HEARTBEAT: Duration = Duration::from_secs(15);
const IDLE_DEADLINE: Duration = Duration::from_secs(45);
const WRITE_TIMEOUT: Duration = Duration::from_secs(8);

struct Outbound {
    payload: Bytes,
    sent: oneshot::Sender<()>,
}

pub(super) struct WorkspaceStream {
    outbound: mpsc::Sender<Outbound>,
    incoming: mpsc::Receiver<Bytes>,
    pub(super) ended: watch::Receiver<bool>,
    stop: oneshot::Sender<()>,
    worker: JoinHandle<()>,
}

impl WorkspaceStream {
    pub(super) fn new(tls: impl AsyncRead + AsyncWrite + Unpin + Send + 'static) -> Self {
        let (outbound, send) = mpsc::channel(2);
        let (deliver, incoming) = mpsc::channel(8);
        let (ended, status) = watch::channel(false);
        let (stop, stopping) = oneshot::channel();
        let worker = tokio::spawn(async move {
            if let Err(error) = run(tls, send, deliver, stopping).await {
                tracing::debug!(%error, "workspace stream ended");
            }
            ended.send_replace(true);
        });
        Self {
            outbound,
            incoming,
            ended: status,
            stop,
            worker,
        }
    }

    pub(super) async fn send(&self, record: &[u8]) -> Result<()> {
        let (sent, ack) = oneshot::channel();
        self.outbound
            .send(Outbound {
                payload: Bytes::copy_from_slice(record),
                sent,
            })
            .await
            .map_err(|_| anyhow::anyhow!("workspace stream closed"))?;
        ack.await
            .context("workspace stream could not send the record")
    }

    pub(super) async fn receive(&mut self) -> Result<Bytes> {
        self.incoming
            .recv()
            .await
            .context("workspace stream closed")
    }

    pub(super) async fn close(self) -> Result<()> {
        let _ = self.stop.send(());
        self.worker.await?;
        Ok(())
    }
}

async fn run(
    tls: impl AsyncRead + AsyncWrite + Unpin,
    mut outbound: mpsc::Receiver<Outbound>,
    deliver: mpsc::Sender<Bytes>,
    mut stop: oneshot::Receiver<()>,
) -> Result<()> {
    let mut stream = LengthDelimitedCodec::builder()
        .max_frame_length(MAX_WORKSPACE_RECORD_BYTES)
        .new_framed(tls);
    let now = Instant::now();
    let mut heartbeat = interval_at(now + HEARTBEAT, HEARTBEAT);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut last_receive = now;
    loop {
        let outbound = tokio::select! {
            biased;
            _ = &mut stop => break,
            _ = sleep_until(last_receive + IDLE_DEADLINE) => bail!("workspace stream heartbeat timed out"),
            record = stream.next() => {
                let Some(record) = record else { return Ok(()) };
                let record = record.context("read workspace stream")?;
                last_receive = Instant::now();
                // Empty frames are transport heartbeats and never reach the workspace dispatcher.
                if !record.is_empty() {
                    deliver.try_send(record.freeze())
                        .map_err(|_| anyhow::anyhow!("workspace receive queue unavailable"))?;
                }
                continue;
            }
            next = outbound.recv() => {
                let Some(next) = next else { break };
                Some(next)
            }
            _ = heartbeat.tick() => None,
        };
        let (payload, sent) = outbound.map_or_else(
            || (Bytes::new(), None),
            |record| (record.payload, Some(record.sent)),
        );
        tokio::select! {
            biased;
            _ = &mut stop => break,
            result = timeout(WRITE_TIMEOUT, stream.send(payload)) => result.context("workspace stream write timed out")??,
        }
        if let Some(sent) = sent {
            let _ = sent.send(());
        }
    }
    timeout(Duration::from_secs(1), SinkExt::<Bytes>::close(&mut stream)).await??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncWriteExt;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn stays_open_when_idle_and_rejects_an_oversized_frame() -> Result<()> {
        let (a, b) = tokio::io::duplex(64);
        let a = WorkspaceStream::new(a);
        let mut b = WorkspaceStream::new(b);
        tokio::time::sleep(IDLE_DEADLINE + HEARTBEAT).await;
        a.send(b"still connected").await?;
        assert_eq!(b.receive().await?.as_ref(), b"still connected");
        a.close().await?;
        b.close().await?;

        let (mut wire, side) = tokio::io::duplex(64);
        let mut channel = WorkspaceStream::new(side);
        wire.write_u32(MAX_WORKSPACE_RECORD_BYTES as u32 + 1)
            .await?;
        assert!(channel.receive().await.is_err());
        assert!(*channel.ended.borrow());
        channel.close().await
    }
}
