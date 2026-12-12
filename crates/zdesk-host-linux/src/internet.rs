use std::{net::SocketAddr, sync::Arc, time::Instant};

use anyhow::{Context, Result};
use tokio::sync::{Semaphore, watch};
use zdesk_core::{
    identity::Identity,
    rendezvous,
    rtc::{HostSession, Internet, WorkspaceSession},
    signaling::SessionGrant,
};

use crate::{Sessions, pairing::Authentication, stream, workspace};

pub(super) struct Registration {
    address: SocketAddr,
    identity: Arc<Identity>,
    profile: Internet,
}

impl Registration {
    pub(super) fn new(
        address: SocketAddr,
        identity: Arc<Identity>,
        profile: Internet,
    ) -> Result<Self> {
        profile.pin()?;
        Ok(Self {
            address,
            identity,
            profile,
        })
    }

    pub(super) async fn run(
        self,
        signaling: Authentication,
        session: Arc<Semaphore>,
        sessions: Sessions,
        mut stopped: watch::Receiver<bool>,
    ) {
        let mut failures = 0;
        loop {
            let started = Instant::now();
            let attempt = async {
                let pending =
                    rendezvous::register(self.address, &self.identity, self.profile.pin()?).await?;
                tracing::info!("ZDesk rendezvous registered");
                let stream = pending.wait().await?;
                let (tls, grant) = signaling.signaling()?.accept_session_stream(stream).await?;
                let lease = session
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| anyhow::anyhow!("another desktop session is active"))?;
                Ok((tls, grant, lease))
            };
            let result = tokio::select! {
                _ = stopped.changed() => break,
                result = attempt => result,
            };
            let result = match result {
                Ok((tls, grant, _lease)) => {
                    let result = self
                        .run_session(tls, grant, &sessions, stopped.clone())
                        .await;
                    failures = 0;
                    result
                }
                Err(error) => Err(error),
            };
            if *stopped.borrow() {
                break;
            }
            if let Err(error) = result {
                tracing::debug!(%error, "rendezvous session ended");
            }
            if started.elapsed().as_secs() >= 8 {
                failures = 0;
            }
            let delay = rendezvous::retry_delay(failures);
            failures = (failures + 1).min(5);
            tokio::select! {
                _ = stopped.changed() => break,
                _ = tokio::time::sleep(delay) => {}
            }
        }
    }

    async fn run_session(
        &self,
        tls: tokio_rustls::server::TlsStream<rendezvous::Tunnel>,
        grant: SessionGrant,
        sessions: &Sessions,
        mut stopped: watch::Receiver<bool>,
    ) -> Result<()> {
        match grant {
            SessionGrant::Desktop { control, audio } => {
                let backend = sessions.backend.clone().context("desktop unavailable")?;
                let peer = tokio::select! {
                    _ = stopped.changed() => return Ok(()),
                    result = HostSession::accept_internet_with_audio(tls, sessions.media.format, control, audio, &self.profile.ice) => result?,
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
                    result = WorkspaceSession::accept_internet(tls, access, &self.profile.ice) => result?,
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
}
