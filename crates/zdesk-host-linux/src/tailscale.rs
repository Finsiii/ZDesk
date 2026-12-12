use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::{
    net::UnixStream,
    sync::{Semaphore, watch},
    task::JoinSet,
};
use zdesk_core::{
    rtc::{HostSession, OverlayTransport, WorkspaceSession},
    signaling::SessionGrant,
    tailscale::{Listener, Node},
};

use crate::{Sessions, admit_session, pairing::Authentication, stream, workspace};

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
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = stopped.changed() => break,
            Some(result) = tasks.join_next() => result?,
            accepted = listener.accept() => {
                let (socket, remote) = accepted?;
                let Ok(handshake) = handshakes.clone().try_acquire_owned() else { continue };
                let signaling = signaling.clone();
                let node = node.clone();
                let session = session.clone();
                let sessions = sessions.clone();
                let mut stopped = stopped.clone();
                tasks.spawn(async move {
                    let accepted = tokio::select! {
                        _ = stopped.changed() => return,
                        result = signaling.accept(socket, allow_pairing) => result,
                    };
                    let (mut tls, grant) = match accepted {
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
                    let admitted = tokio::select! {
                        _ = stopped.changed() => return,
                        result = admit_session(session, &mut tls) => result,
                    };
                    drop(handshake);
                    let Ok(_lease) = admitted else {
                        tracing::debug!("authorized Tailscale connection timed out waiting for the active session");
                        return;
                    };
                    let result = async {
                        let overlay = OverlayTransport::new(remote, node.datagrams(remote)?)?;
                        run_session(tls, grant, overlay, &sessions, stopped).await
                    }.await;
                    if let Err(error) = result {
                        tracing::warn!(%error, "Tailscale session closed");
                    }
                });
            }
        }
    }
    drop(listener);
    while let Some(result) = tasks.join_next().await {
        result?;
    }
    Ok(())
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
