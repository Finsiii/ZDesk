use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use tokio::{
    sync::{mpsc, watch},
    time::{MissedTickBehavior, interval, timeout},
};
use zdesk_core::rtc::{
    ConnectionType, MAX_WORKSPACE_RECORD_BYTES, WorkspaceAccess, WorkspaceSession,
};

use crate::{
    connection::{Provider, Route, Selection, config_path},
    session::{self, Handle},
};

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum State {
    Connecting,
    Connected {
        access: WorkspaceAccess,
        connection_type: ConnectionType,
        connect_ms: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        tailscale_path: Option<&'static str>,
    },
    Closed,
    Failed {
        message: String,
    },
}

enum Exchange {
    Idle,
    Pending,
    Reply(String),
}

pub(crate) struct Session {
    state: Mutex<State>,
    provider: Provider,
    exchange: Mutex<Exchange>,
    requests: mpsc::Sender<String>,
    pub(crate) stop: watch::Sender<bool>,
}

pub(crate) fn open(
    identity: &Path,
    address: &str,
    profile: &str,
    selection: Selection,
) -> Result<i64> {
    let config = config_path(identity);
    let (identity, address, profile, provider) =
        session::endpoint(identity, address, profile, selection)?;
    let runtime = session::runtime()?;
    let (stop, mut stopped) = watch::channel(false);
    let (requests, mut queued) = mpsc::channel(1);
    let session = Arc::new(Session {
        state: Mutex::new(State::Connecting),
        provider,
        exchange: Mutex::new(Exchange::Idle),
        requests,
        stop,
    });
    let handle = session::insert(Handle::Workspace(Arc::clone(&session)))?;
    runtime.spawn(async move {
        let start = Instant::now();
        let result = tokio::select! {
            _ = stopped.changed() => return,
            result = async {
                let route = Route::start(provider, address, config).await?;
                let peer = route.workspace(&identity, &profile).await?;
                Ok::<_, anyhow::Error>((peer, route))
            } => result,
        };
        let (mut peer, route) = match result {
            Ok(value) => value,
            Err(error) => {
                session.update(State::Failed {
                    message: format!("{error:#}"),
                });
                return;
            }
        };
        session.update(State::Connected {
            access: peer.access,
            connection_type: peer.connection_type,
            connect_ms: start.elapsed().as_millis() as u64,
            tailscale_path: None,
        });
        let result = tokio::select! {
            result = session.run(&mut peer, &mut queued, &mut stopped) => result,
            result = session.observe_tailscale_path(&route), if provider == Provider::Tailscale => result,
        };
        session.update(match result {
            Ok(()) => State::Closed,
            Err(error) => State::Failed {
                message: format!("{error:#}"),
            },
        });
        if let Err(error) = peer.close().await {
            tracing::debug!(%error, "workspace network cleanup");
        }
    });
    Ok(handle)
}

impl Session {
    async fn observe_tailscale_path(&self, route: &Route) -> Result<()> {
        let mut samples = interval(Duration::from_secs(3));
        samples.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            samples.tick().await;
            let observed = route.observed_path().await;
            let mut state = self
                .state
                .lock()
                .map_err(|_| anyhow::anyhow!("workspace diagnostics unavailable"))?;
            let State::Connected { tailscale_path, .. } = &mut *state else {
                return Ok(());
            };
            *tailscale_path = observed;
        }
    }

    async fn run(
        &self,
        peer: &mut WorkspaceSession,
        requests: &mut mpsc::Receiver<String>,
        stopped: &mut watch::Receiver<bool>,
    ) -> Result<()> {
        loop {
            let request = tokio::select! {
                biased;
                _ = stopped.changed() => return Ok(()),
                reply = peer.receive() => {
                    reply?;
                    bail!("unexpected workspace reply");
                }
                request = requests.recv() => request.context("workspace request queue closed")?,
            };
            let reply = tokio::select! {
                biased;
                _ = stopped.changed() => return Ok(()),
                reply = async {
                    peer.send(request.as_bytes()).await?;
                    timeout(Duration::from_secs(15), peer.receive())
                        .await.context("workspace reply timed out")?
                } => reply?,
            };
            let reply = verified_reply(&reply)?;
            let mut exchange = self
                .exchange
                .lock()
                .map_err(|_| anyhow::anyhow!("workspace reply unavailable"))?;
            *exchange = Exchange::Reply(reply.to_owned());
        }
    }

    fn update(&self, next: State) {
        if let Ok(mut state) = self.state.lock() {
            *state = next;
        }
    }

    pub(crate) fn details(&self) -> Option<String> {
        let state = self.state.lock().ok()?;
        let mut details = serde_json::to_value(&*state).ok()?;
        details["provider"] = serde_json::to_value(self.provider).ok()?;
        Some(details.to_string())
    }

    pub(crate) fn request(&self, message: &str) -> bool {
        if !(1..=MAX_WORKSPACE_RECORD_BYTES).contains(&message.len())
            || !self
                .state
                .lock()
                .is_ok_and(|state| matches!(*state, State::Connected { .. }))
        {
            return false;
        }
        let Ok(mut exchange) = self.exchange.lock() else {
            return false;
        };
        if !matches!(*exchange, Exchange::Idle) {
            return false;
        }
        if self.requests.try_send(message.to_owned()).is_err() {
            return false;
        }
        *exchange = Exchange::Pending;
        true
    }

    pub(crate) fn take_reply(&self, max_bytes: usize) -> std::result::Result<Option<String>, ()> {
        let mut exchange = self.exchange.lock().map_err(|_| ())?;
        match &*exchange {
            Exchange::Reply(text) if text.len() > max_bytes => Err(()),
            Exchange::Reply(_) => match std::mem::replace(&mut *exchange, Exchange::Idle) {
                Exchange::Reply(text) => Ok(Some(text)),
                _ => unreachable!(),
            },
            _ => Ok(None),
        }
    }
}

fn verified_reply(reply: &[u8]) -> Result<&str> {
    let text = std::str::from_utf8(reply).context("invalid workspace reply")?;
    let value: serde_json::Value = serde_json::from_str(text).context("invalid workspace reply")?;
    ensure!(value["ok"].is_boolean(), "invalid workspace reply status");
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_workspace_replies_cannot_reach_the_native_json_parser() {
        for reply in [b"{}".as_slice(), b"plain text", b"[true]", br#"{"ok":1}"#] {
            assert!(verified_reply(reply).is_err());
        }
        assert!(verified_reply(br#"{"ok":true,"text":"data"}"#).is_ok());
    }
}
