use std::time::Duration;

use anyhow::{Context, Result, ensure};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::oneshot,
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval_at, timeout, timeout_at},
};

const PULSE: Duration = Duration::from_secs(15);
const PULSE_DEADLINE: Duration = Duration::from_secs(45);

pub(super) struct Lease {
    shutdown: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<Result<()>>>,
}

impl Lease {
    pub(super) fn new(
        socket: impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
        internet: bool,
    ) -> Self {
        let (shutdown, stop) = oneshot::channel();
        let task = tokio::spawn(run(socket, internet, stop));
        Self {
            shutdown: Some(shutdown),
            task: Some(task),
        }
    }

    pub(super) async fn ended(&mut self) -> Result<()> {
        let result = self.task.as_mut().context("signaling lease closed")?.await;
        self.task = None;
        result?
    }

    pub(super) async fn close(&mut self) -> Result<()> {
        if let Some(stop) = self.shutdown.take() {
            let _ = stop.send(());
        }
        if self.task.is_some() {
            self.ended().await?;
        }
        Ok(())
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

async fn run(
    mut socket: impl AsyncRead + AsyncWrite + Unpin,
    heartbeat: bool,
    stop: oneshot::Receiver<()>,
) -> Result<()> {
    tokio::select! {
        biased;
        _ = stop => timeout(Duration::from_secs(3), socket.shutdown()).await?.context("close signaling stream"),
        result = monitor(&mut socket, heartbeat) => result,
    }
}

async fn monitor(
    socket: &mut (impl AsyncRead + AsyncWrite + Unpin),
    heartbeat: bool,
) -> Result<()> {
    if !heartbeat {
        let _ = socket.read_u8().await.context("read signaling stream")?;
        anyhow::bail!("unexpected LAN signaling message");
    }
    let mut last_receive = Instant::now();
    let mut pulse = interval_at(last_receive + PULSE, PULSE);
    pulse.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            message = timeout_at(last_receive + PULSE_DEADLINE, socket.read_u8()) => {
                ensure!(
                    message.context("signaling heartbeat timed out")?.context("read signaling heartbeat")? == 1,
                    "unexpected signaling message"
                );
                last_receive = Instant::now();
            }
            _ = pulse.tick() => {
                timeout(Duration::from_secs(3), async {
                    socket.write_u8(1).await?;
                    socket.flush().await
                }).await.context("signaling heartbeat write timed out")??;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, duplex};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn heartbeat_runs_when_media_is_busy() {
        let (socket, mut remote) = duplex(4);
        let _lease = Lease::new(socket, true);
        let pulse = timeout(PULSE + Duration::from_secs(1), remote.read_u8()).await;
        assert_eq!(pulse.expect("heartbeat was not sent").unwrap(), 1);
    }
}
