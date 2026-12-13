use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use tokio::{
    net::UnixStream,
    sync::{Semaphore, watch},
    task::JoinSet,
    time::{MissedTickBehavior, interval, sleep, timeout, timeout_at},
};
use zdesk_core::{
    rtc::{HostSession, OverlayTransport, WorkspaceSession},
    signaling::SessionGrant,
    tailscale::{Listener, Node},
};

use crate::{Sessions, admit_session, handoff, pairing::Authentication, stream, workspace};

pub(super) async fn serve(
    node: Arc<Node>,
    mut listener: Listener,
    signaling: Authentication,
    allow_pairing: bool,
    session: Arc<Semaphore>,
    sessions: Sessions,
    mut stopped: watch::Receiver<bool>,
) -> Result<()> {
    let handshakes = Arc::new(Semaphore::new(4));
    let port = listener.port();
    let outage_epoch = node.outage_epoch();
    let session_stop = watch::channel(false).0;
    let mut network = interval(Duration::from_secs(1));
    network.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut tasks = JoinSet::new();
    let result = loop {
        tokio::select! {
            biased;
            _ = stopped.changed() => break Ok(()),
            _ = network.tick() => {
                if node.outage_epoch() != outage_epoch {
                    break Err(RestartAfterOutage.into());
                }
            }
            Some(result) = tasks.join_next() => result?,
            accepted = listener.accept() => {
                let (socket, remote) = match accepted {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        tracing::warn!(%error, "reopening the Tailscale listener");
                        if let Err(error) = close_listener(listener).await {
                            session_stop.send_replace(true);
                            let _ = drain(&mut tasks).await;
                            tokio::task::spawn_blocking(move || drop(node));
                            return Err(error);
                        }
                        match reopen_listener(&node, port, &mut stopped).await {
                            Ok(Some(reopened)) => listener = reopened,
                            result => {
                                session_stop.send_replace(true);
                                let cleanup = drain(&mut tasks).await;
                                tokio::task::spawn_blocking(move || drop(node));
                                return result.map(|_| ()).and(cleanup);
                            }
                        }
                        continue;
                    }
                };
                let Ok(handshake) = handshakes.clone().try_acquire_owned() else { continue };
                let signaling = signaling.clone();
                let node = node.clone();
                let session = session.clone();
                let sessions = sessions.clone();
                let mut stopped = session_stop.subscribe();
                tasks.spawn(async move {
                    let accepted = tokio::select! {
                        _ = stopped.changed() => return,
                        result = signaling.accept_overlay(socket, allow_pairing) => result,
                    };
                    let (mut tls, previous_grant) = match accepted {
                        Ok(Some(value)) => value,
                        Ok(None) => {
                            tracing::info!("a new ZDesk device was paired over Tailscale");
                            return;
                        }
                        Err(error) => {
                            tracing::debug!(%error, "connection rejected");
                            return;
                        }
                    };
                    let wait = match sessions.prepare_admission(&tls, previous_grant) {
                        Ok(wait) => wait,
                        Err(error) => {
                            tracing::debug!(%error, "session admission rejected");
                            return;
                        }
                    };
                    let admitted = tokio::select! {
                        _ = stopped.changed() => return,
                        result = admit_session(session, &mut tls) => result,
                    };
                    drop(handshake);
                    let Ok(_lease) = admitted else {
                        tracing::debug!("authorized Tailscale connection timed out waiting for the active session");
                        return;
                    };
                    let active = match sessions.activate(&tls, wait) {
                        Ok(active) => active,
                        Err(error) => {
                            tracing::warn!(%error, "Tailscale session admission failed");
                            return;
                        }
                    };
                    let Ok(grant) = signaling.signaling().and_then(|current| current.session_grant(&tls)) else {
                        tracing::debug!("paired permissions changed before Tailscale session admission");
                        return;
                    };
                    let result = async {
                        handoff::run(active, stopped, |stopped| {
                            run_session(tls, grant, || OverlayTransport::new(remote, node.datagrams(remote)?), &sessions, stopped)
                        }).await
                    }.await;
                    if let Err(error) = result {
                        tracing::warn!(%error, "Tailscale session closed");
                    }
                });
            }
        }
    };
    session_stop.send_replace(true);
    let (closed, cleaned) = tokio::join!(close_listener(listener), drain(&mut tasks));
    tokio::task::spawn_blocking(move || drop(node));
    result.and(closed).and(cleaned)
}

#[derive(Debug)]
pub(super) struct RestartAfterOutage;

impl std::fmt::Display for RestartAfterOutage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Tailscale host transport requires a fresh process")
    }
}

impl std::error::Error for RestartAfterOutage {}

async fn drain(tasks: &mut JoinSet<()>) -> Result<()> {
    timeout(Duration::from_secs(4), async {
        while let Some(result) = tasks.join_next().await {
            result?;
        }
        Ok(())
    })
    .await
    .map_err(|_| RestartAfterOutage)?
}

async fn close_listener(listener: Listener) -> Result<()> {
    timeout(
        Duration::from_secs(1),
        tokio::task::spawn_blocking(move || drop(listener)),
    )
    .await
    .map_err(|_| RestartAfterOutage)??;
    Ok(())
}

async fn reopen_listener(
    node: &Arc<Node>,
    port: u16,
    stopped: &mut watch::Receiver<bool>,
) -> Result<Option<Listener>> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut delay = Duration::from_millis(250);
    loop {
        tokio::select! {
            biased;
            _ = stopped.changed() => return Ok(None),
            _ = sleep(delay) => {}
        }
        let node = node.clone();
        let result = tokio::select! {
            biased;
            _ = stopped.changed() => return Ok(None),
            result = timeout_at(deadline, tokio::task::spawn_blocking(move || node.listen(port))) => {
                result.map_err(|_| RestartAfterOutage)??
            }
        };
        match result {
            Ok(listener) => {
                tracing::info!("Tailscale listener restored");
                return Ok(Some(listener));
            }
            Err(error) => tracing::debug!(%error, "Tailscale listener reopening deferred"),
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(RestartAfterOutage.into());
        }
        delay = (delay * 2).min(Duration::from_secs(1));
    }
}

async fn run_session(
    tls: tokio_rustls::server::TlsStream<UnixStream>,
    grant: SessionGrant,
    overlay: impl FnOnce() -> Result<OverlayTransport>,
    sessions: &Sessions,
    mut stopped: watch::Receiver<bool>,
) -> Result<()> {
    match grant {
        SessionGrant::Desktop { control, audio } => {
            let backend = sessions.backend.clone().context("desktop unavailable")?;
            let peer = tokio::select! {
                _ = stopped.changed() => return Ok(()),
                result = HostSession::accept_overlay(tls, sessions.media.format, control, audio, overlay()?) => result?,
            };
            stream(
                peer,
                backend,
                sessions.media,
                control,
                sessions.audio_source.clone(),
                stopped,
            )
            .await
        }
        SessionGrant::Workspace { access } => {
            let accept = async {
                if WorkspaceSession::uses_tailnet_stream(&tls) {
                    WorkspaceSession::accept_tailnet_stream(tls, access).await
                } else {
                    WorkspaceSession::accept_overlay(tls, access, overlay()?).await
                }
            };
            let peer = tokio::select! {
                _ = stopped.changed() => return Ok(()),
                result = accept => result?,
            };
            workspace::serve(
                peer,
                sessions.file_root.clone(),
                sessions.clipboard_display.clone(),
                stopped,
            )
            .await
        }
    }
}
