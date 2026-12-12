use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, bail};
use tokio::{
    net::UnixStream,
    sync::{Semaphore, watch},
    task::JoinSet,
    time::{MissedTickBehavior, interval, sleep},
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
    let mut listener_epoch = node.listener_epoch();
    let mut outage_epoch = node.outage_epoch();
    let mut session_stop = watch::channel(false).0;
    let mut network = interval(Duration::from_secs(1));
    network.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = stopped.changed() => break,
            Some(result) = tasks.join_next() => result?,
            accepted = async {
                loop {
                    tokio::select! {
                        result = listener.accept() => return result,
                        _ = network.tick() => {
                            let current = node.listener_epoch();
                            if current != listener_epoch {
                                listener_epoch = current;
                                bail!("host network route restored");
                            }
                        }
                    }
                }
            } => {
                let (socket, remote) = match accepted {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        tracing::warn!(%error, "reopening the Tailscale listener");
                        let current_outage = node.outage_epoch();
                        if current_outage != outage_epoch {
                            outage_epoch = current_outage;
                            session_stop.send_replace(true);
                            session_stop = watch::channel(false).0;
                            tracing::info!("released stale Tailscale sessions after the host network recovered");
                        }
                        drop(listener);
                        let Some(reopened) = reopen_listener(&node, port, &mut stopped).await else {
                            session_stop.send_replace(true);
                            while let Some(result) = tasks.join_next().await {
                                result?;
                            }
                            return Ok(());
                        };
                        listener = reopened;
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
                        result = signaling.accept(socket, allow_pairing) => result,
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
                    let wait = match sessions.desktop_candidate(&tls, previous_grant) {
                        Ok(wait) => wait,
                        Err(error) => {
                            tracing::debug!(%error, "desktop admission rejected");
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
                    let Ok(grant) = signaling.signaling().and_then(|current| current.session_grant(&tls)) else {
                        tracing::debug!("paired permissions changed before Tailscale session admission");
                        return;
                    };
                    let result = async {
                        let overlay = OverlayTransport::new(remote, node.datagrams(remote)?)?;
                        let active = wait.map(handoff::Waiting::activate).transpose()?;
                        handoff::run(active, stopped, |stopped| {
                            run_session(tls, grant, overlay, &sessions, stopped)
                        }).await
                    }.await;
                    if let Err(error) = result {
                        tracing::warn!(%error, "Tailscale session closed");
                    }
                });
            }
        }
    }
    session_stop.send_replace(true);
    drop(listener);
    while let Some(result) = tasks.join_next().await {
        result?;
    }
    Ok(())
}

async fn reopen_listener(
    node: &Arc<Node>,
    port: u16,
    stopped: &mut watch::Receiver<bool>,
) -> Option<Listener> {
    let mut delay = Duration::from_millis(250);
    loop {
        tokio::select! {
            biased;
            _ = stopped.changed() => return None,
            _ = sleep(delay) => {}
        }
        match node.listen(port) {
            Ok(listener) => {
                tracing::info!("Tailscale listener restored");
                return Some(listener);
            }
            Err(error) => tracing::debug!(%error, "Tailscale listener reopening deferred"),
        }
        delay = (delay * 2).min(Duration::from_secs(10));
    }
}

async fn run_session(
    tls: tokio_rustls::server::TlsStream<UnixStream>,
    grant: SessionGrant,
    overlay: OverlayTransport,
    sessions: &Sessions,
    mut stopped: watch::Receiver<bool>,
) -> Result<()> {
    match grant {
        SessionGrant::Desktop { control, audio } => {
            let backend = sessions.backend.clone().context("desktop unavailable")?;
            let peer = tokio::select! {
                _ = stopped.changed() => return Ok(()),
                result = HostSession::accept_overlay(tls, sessions.media.format, control, audio, overlay) => result?,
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
            let peer = tokio::select! {
                _ = stopped.changed() => return Ok(()),
                result = WorkspaceSession::accept_overlay(tls, access, overlay) => result?,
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
