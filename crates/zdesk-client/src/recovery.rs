use std::{future::Future, sync::OnceLock, time::Duration};

use anyhow::{Context, Result};
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};
use zdesk_core::rendezvous::retry_delay;

use crate::connection::{Provider, Route, is_transient};

pub(crate) struct Recovery {
    pub attempt: u32,
    online: watch::Receiver<bool>,
}

fn connectivity() -> &'static watch::Sender<bool> {
    static ONLINE: OnceLock<watch::Sender<bool>> = OnceLock::new();
    ONLINE.get_or_init(|| watch::channel(true).0)
}

#[cfg(target_os = "android")]
pub(crate) fn set_online(online: bool) {
    connectivity().send_if_modified(|current| {
        let changed = *current != online;
        *current = online;
        changed
    });
}

impl Recovery {
    pub(crate) fn new() -> Self {
        Self {
            attempt: 0,
            online: connectivity().subscribe(),
        }
    }

    pub(crate) fn should_retry(
        &self,
        provider: Provider,
        generation: u32,
        error: &anyhow::Error,
    ) -> bool {
        !self.is_online()
            || (is_transient(error)
                && (provider == Provider::Tailscale || generation != 0 || self.attempt < 2))
    }

    pub(crate) fn is_online(&self) -> bool {
        *self.online.borrow()
    }

    pub(crate) fn fast_dial(&self) -> bool {
        !self.attempt.is_multiple_of(3)
    }

    pub(crate) async fn wait_online(&mut self, stop: &mut watch::Receiver<bool>) -> bool {
        if *stop.borrow() {
            return false;
        }
        tokio::select! {
            biased;
            _ = stop.changed() => false,
            result = self.online.wait_for(|online| *online) => result.is_ok(),
        }
    }

    pub(crate) async fn lost_connection(&self) {
        let mut online = self.online.clone();
        let _ = online.wait_for(|online| !*online).await;
    }

    pub(crate) async fn lost_connection_after(&self, grace: Duration) {
        let mut online = self.online.clone();
        loop {
            if online.wait_for(|online| !*online).await.is_err() {
                return;
            }
            if !matches!(
                timeout(grace, online.wait_for(|online| *online)).await,
                Ok(Ok(_))
            ) {
                return;
            }
        }
    }

    pub(crate) async fn connect<T>(&self, attempt: impl Future<Output = Result<T>>) -> Result<T> {
        tokio::select! {
            biased;
            _ = self.lost_connection() => Err(std::io::Error::from(std::io::ErrorKind::NetworkUnreachable).into()),
            result = async {
                if self.attempt == 0 {
                    attempt.await
                } else {
                    timeout(Duration::from_secs(25), attempt).await.context("Reconnect attempt timed out")?
                }
            } => result,
        }
    }

    pub(crate) async fn next_attempt(&mut self, stop: &mut watch::Receiver<bool>) -> bool {
        let delay = retry_delay(self.attempt.min(3));
        self.attempt = self.attempt.saturating_add(1);
        tokio::select! {
            biased;
            _ = stop.changed() => false,
            _ = self.lost_connection() => true,
            _ = sleep(delay) => true,
        }
    }

    pub(crate) async fn retry_route(
        &mut self,
        provider: Provider,
        route: &mut Option<Route>,
        stop: &mut watch::Receiver<bool>,
    ) -> bool {
        if provider == Provider::Tailscale && self.is_online() {
            if self.attempt == 1
                && let Some(active) = route.as_ref()
            {
                tokio::select! {
                    biased;
                    _ = stop.changed() => return false,
                    _ = timeout(Duration::from_secs(2), active.refresh_overlay()) => {}
                }
            } else if self.attempt == 3
                && let Some(stale) = route.take()
            {
                tokio::select! {
                    biased;
                    _ = stop.changed() => return false,
                    _ = timeout(Duration::from_secs(3), stale.close()) => {}
                }
            }
        }
        self.next_attempt(stop).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn waits_for_the_phone_to_regain_a_network() {
        let (online, link) = watch::channel(false);
        let mut recovery = Recovery {
            attempt: 0,
            online: link,
        };
        let (_stop, mut stopped) = watch::channel(false);
        let waiting = recovery.wait_online(&mut stopped);
        tokio::pin!(waiting);
        tokio::select! {
            biased;
            _ = &mut waiting => panic!("dial started while offline"),
            _ = std::future::ready(()) => {}
        }
        online.send_replace(true);
        assert!(waiting.await);
    }

    #[test]
    fn tailnet_outage_remains_recoverable_without_retrying_bad_pins() {
        let recovery = Recovery {
            attempt: 50,
            online: connectivity().subscribe(),
        };
        let timeout = std::io::Error::from(std::io::ErrorKind::TimedOut).into();
        assert!(recovery.should_retry(Provider::Tailscale, 0, &timeout));
        assert!(recovery.should_retry(Provider::Tailscale, 1, &timeout));
        assert!(!recovery.should_retry(
            Provider::Tailscale,
            1,
            &anyhow::anyhow!("Invalid host certificate")
        ));
    }
}
