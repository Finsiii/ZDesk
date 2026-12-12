use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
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
    recovery::Recovery,
    session::{self, Handle},
};

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum State {
    Connecting,
    Reconnecting {
        attempt: u32,
    },
    Connected {
        access: WorkspaceAccess,
        connection_type: ConnectionType,
        connect_ms: u64,
        generation: u32,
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
    reply_ms: AtomicU64,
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
        reply_ms: AtomicU64::new(0),
        requests,
        stop,
    });
    let handle = session::insert(Handle::Workspace(Arc::clone(&session)))?;
    runtime.spawn(async move {
        let mut route = None;
        let mut generation = 0u32;
        let mut recovery = Recovery::new();
        loop {
            if generation != 0 || recovery.attempt != 0 || !recovery.is_online() {
                session.update(State::Reconnecting { attempt: recovery.attempt });
            }
            if !recovery.wait_online(&mut stopped).await {
                break;
            }
            let started = Instant::now();
            let connect = async {
                let active = match &mut route {
                    Some(active) => active,
                    vacant => vacant.insert(Route::start(provider, address, config.clone()).await?),
                };
                active.workspace(&identity, &profile, recovery.fast_dial()).await
            };
            let connected = tokio::select! {
                _ = stopped.changed() => break,
                result = recovery.connect(connect) => result,
            };
            let mut peer = match connected {
                Ok(peer) => peer,
                Err(error) if !recovery.should_retry(provider, generation, &error) => {
                    session.update(State::Failed { message: format!("{error:#}") });
                    return;
                }
                Err(_) => {
                    if !recovery.retry_route(provider, route.as_ref(), &mut stopped).await {
                        break;
                    }
                    continue;
                }
            };
            let Some(active) = route.as_ref() else { break };
            recovery.attempt = 0;
            generation = generation.wrapping_add(1).max(1);
            session.update(State::Connected {
                access: peer.access,
                connection_type: peer.connection_type,
                connect_ms: started.elapsed().as_millis() as u64,
                generation,
                tailscale_path: None,
            });
            session.reply_ms.store(0, Ordering::Relaxed);
            let result = tokio::select! {
                biased;
                _ = recovery.lost_connection() => Err(std::io::Error::from(std::io::ErrorKind::NetworkUnreachable).into()),
                result = session.run(&mut peer, &mut queued, &mut stopped) => result,
                result = session.observe_tailscale_path(active), if provider == Provider::Tailscale => result,
            };
            if result.is_err() {
                session.update(State::Reconnecting { attempt: 0 });
                if let Ok(mut exchange) = session.exchange.lock() {
                    *exchange = Exchange::Idle;
                    while queued.try_recv().is_ok() {}
                }
            }
            if let Err(error) = peer.close().await {
                tracing::debug!(%error, "workspace network cleanup");
            }
            if result.is_ok() || !recovery.next_attempt(&mut stopped).await {
                break;
            }
        }
        session.update(State::Closed);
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
            let measure = serde_json::from_str::<serde_json::Value>(&request).is_ok_and(|record| {
                matches!(record["op"].as_str(), Some("metrics" | "terminal_poll"))
            });
            let started = Instant::now();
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
            if measure {
                self.reply_ms.store(
                    (started.elapsed().as_millis() as u64).max(1),
                    Ordering::Relaxed,
                );
            }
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
        details["workspace_reply_ms"] = self.reply_ms.load(Ordering::Relaxed).into();
        Some(details.to_string())
    }

    pub(crate) fn request(&self, generation: Option<u32>, message: &str) -> bool {
        let Ok(state) = self.state.lock() else {
            return false;
        };
        if !(1..=MAX_WORKSPACE_RECORD_BYTES).contains(&message.len())
            || !matches!(*state, State::Connected { generation: active, .. }
                if generation.is_none_or(|generation| generation == active))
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

    #[tokio::test]
    async fn workspace_recovers_from_initial_tls_eof_and_reconnects_without_replay() -> Result<()> {
        use zdesk_core::{
            identity::{Identity, decode_certificate},
            signaling::{SessionGrant, SignalingServer, WorkspaceTrust},
        };

        let host = Identity::generate()?;
        let client = Identity::generate()?;
        let access = WorkspaceAccess {
            terminal: true,
            ..Default::default()
        };
        let server = SignalingServer::with_workspace(
            &host,
            vec![],
            vec![WorkspaceTrust {
                certificate: decode_certificate(&client.public())?,
                access,
            }],
        )?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let identity = std::env::temp_dir().join(format!(
            "zdesk-workspace-reconnect-{}-{}.identity",
            std::process::id(),
            address.port(),
        ));
        client.write_new(&identity)?;
        let opened = open(
            &identity,
            &address.to_string(),
            &host.public(),
            Selection::NativeLan,
        );
        std::fs::remove_file(identity)?;
        let handle = opened?;
        let result = timeout(Duration::from_secs(10), async {
            let (socket, _) = listener.accept().await?;
            let (tls, grant) = server.accept_session(socket).await?;
            assert_eq!(grant, SessionGrant::Workspace { access });
            drop(tls);

            let accept = || async {
                let (socket, _) = listener.accept().await?;
                let (tls, grant) = server.accept_session(socket).await?;
                ensure!(
                    grant == SessionGrant::Workspace { access },
                    "wrong workspace grant"
                );
                WorkspaceSession::accept(tls, access).await
            };
            let wait_generation = |expected| async move {
                let connection =
                    session::get_workspace(handle).context("missing workspace session")?;
                loop {
                    let details = connection.details().context("missing workspace status")?;
                    let state: serde_json::Value = serde_json::from_str(&details)?;
                    if state["generation"] == expected {
                        return Ok(connection);
                    }
                    ensure!(
                        state["state"] != "failed",
                        "workspace failed: {}",
                        state["message"]
                    );
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let (mut peer, connection) = tokio::try_join!(accept(), wait_generation(1))?;
            let input = r#"{"op":"terminal_send","text":"example"}"#;
            assert!(connection.request(Some(1), input));
            assert_eq!(peer.receive().await?.as_ref(), input.as_bytes());
            peer.close().await?;

            let (mut peer, connection) = tokio::try_join!(accept(), wait_generation(2))?;
            assert!(!connection.request(Some(1), input));
            let poll = r#"{"op":"terminal_poll"}"#;
            assert!(connection.request(Some(2), poll));
            assert_eq!(peer.receive().await?.as_ref(), poll.as_bytes());
            peer.close().await?;
            Ok::<_, anyhow::Error>(())
        })
        .await;
        session::close(handle);
        result?
    }
}
