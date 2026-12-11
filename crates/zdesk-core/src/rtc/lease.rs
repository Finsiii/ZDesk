use std::time::Duration;

use anyhow::{Result, ensure};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::{Instant, Interval, interval_at, timeout, timeout_at},
};

const PULSE: Duration = Duration::from_secs(15);
const PULSE_DEADLINE: Duration = Duration::from_secs(45);

trait Duplex: AsyncRead + AsyncWrite + Unpin + Send + Sync {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + Sync> Duplex for T {}

pub(super) struct Lease {
    socket: Box<dyn Duplex>,
    pulse: Option<Interval>,
    last_receive: Instant,
}

impl Lease {
    pub(super) fn new(
        socket: impl AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
        internet: bool,
    ) -> Self {
        let now = Instant::now();
        Self {
            socket: Box::new(socket),
            pulse: internet.then(|| interval_at(now + PULSE, PULSE)),
            last_receive: now,
        }
    }

    pub(super) async fn ended(&mut self) -> Result<()> {
        let Some(pulse) = &mut self.pulse else {
            let _ = self.socket.read_u8().await?;
            anyhow::bail!("unexpected LAN signaling message");
        };
        loop {
            let deadline = self.last_receive + PULSE_DEADLINE;
            tokio::select! {
                message = timeout_at(deadline, self.socket.read_u8()) => {
                    ensure!(message?? == 1, "unexpected signaling message");
                    self.last_receive = Instant::now();
                }
                _ = pulse.tick() => {
                    timeout(Duration::from_secs(3), async {
                        self.socket.write_u8(1).await?;
                        self.socket.flush().await
                    }).await??;
                }
            }
        }
    }

    pub(super) async fn close(&mut self) -> Result<()> {
        timeout(Duration::from_secs(3), self.socket.shutdown()).await??;
        Ok(())
    }
}
