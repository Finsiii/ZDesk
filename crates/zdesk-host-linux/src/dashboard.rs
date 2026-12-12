use std::{
    net::SocketAddr,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use qrcode::QrCode;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::{Semaphore, watch},
    time::timeout,
};
use zdesk_core::{pairing::PairingHost, rtc::WorkspaceAccess};

use crate::{
    handoff::Handoff,
    pairing::{Access, Invite, encode_png},
};

const MAX_REQUEST: u64 = 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Status,
    Pair {
        control: bool,
        metrics: bool,
        files: bool,
        terminal: bool,
    },
    Cancel,
    Revoke {
        id: String,
    },
    Handoff {
        id: String,
    },
}

pub(super) struct Control {
    listener: UnixListener,
    socket: PathBuf,
    invite: Invite,
    address: SocketAddr,
    tailnet_account: Option<String>,
    pairing: Arc<PairingHost>,
    session: Arc<Semaphore>,
    handoff: Arc<Handoff>,
}

impl Control {
    pub(super) fn bind(
        socket: PathBuf,
        invite: Invite,
        address: SocketAddr,
        tailnet_account: Option<String>,
        pairing: Arc<PairingHost>,
        session: Arc<Semaphore>,
        handoff: Arc<Handoff>,
    ) -> Result<Self> {
        let parent = socket
            .parent()
            .context("dashboard socket needs a directory")?;
        let directory = std::fs::symlink_metadata(parent)?;
        ensure!(
            socket.is_absolute()
                && directory.is_dir()
                && directory.uid() == rustix::process::geteuid().as_raw()
                && directory.mode() & 0o077 == 0,
            "dashboard socket needs a private directory owned by the host user"
        );
        let listener = UnixListener::bind(&socket).context("open dashboard socket")?;
        if let Err(error) =
            std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))
        {
            let _ = std::fs::remove_file(&socket);
            return Err(error.into());
        }
        Ok(Self {
            listener,
            socket,
            invite,
            address,
            tailnet_account,
            pairing,
            session,
            handoff,
        })
    }

    pub(super) async fn run(self, mut stopped: watch::Receiver<bool>) -> Result<()> {
        loop {
            tokio::select! {
                biased;
                _ = stopped.changed() => return Ok(()),
                accepted = self.listener.accept() => {
                    let (peer, _) = accepted?;
                    if peer.peer_cred().is_ok_and(|credentials| credentials.uid() == rustix::process::geteuid().as_raw()) {
                        let _ = timeout(REQUEST_TIMEOUT, self.handle(peer)).await;
                    }
                }
            }
        }
    }

    async fn handle(&self, mut stream: UnixStream) -> Result<()> {
        let mut line = Vec::new();
        BufReader::new(&mut stream)
            .take(MAX_REQUEST)
            .read_until(b'\n', &mut line)
            .await?;
        ensure!(line.last() == Some(&b'\n'), "incomplete dashboard request");
        let reply = match serde_json::from_slice(&line)
            .context("Invalid dashboard request")
            .and_then(|request| self.reply(request))
        {
            Ok(reply) => reply,
            Err(error) => json!({"ok": false, "error": error.to_string()}),
        };
        let mut message = serde_json::to_vec(&reply)?;
        message.push(b'\n');
        stream.write_all(&message).await?;
        stream.shutdown().await?;
        Ok(())
    }

    fn reply(&self, request: Request) -> Result<Value> {
        match request {
            Request::Status => self.status(),
            Request::Cancel => {
                self.pairing.cancel_invitation()?;
                self.status()
            }
            Request::Revoke { id } => {
                let _idle = self
                    .session
                    .try_acquire()
                    .context("End the active session before removing a pairing")?;
                self.pairing.revoke(&id)?;
                self.status()
            }
            Request::Handoff { id } => {
                self.handoff.approve(&id)?;
                self.status()
            }
            Request::Pair {
                control,
                metrics,
                files,
                terminal,
            } => {
                let allowed = self.invite.workspace;
                ensure!(
                    (!control || self.invite.access == Access::Control)
                        && (!metrics || allowed.metrics)
                        && (!files || allowed.files)
                        && (!terminal || allowed.terminal),
                    "The requested permission is disabled on the host"
                );
                let access = WorkspaceAccess {
                    metrics,
                    files,
                    terminal,
                    files_read_only: files && allowed.files_read_only,
                    ..Default::default()
                };
                let link = self.pairing.invite(self.address, control, access)?;
                let code = QrCode::with_error_correction_level(
                    link.encode()?.as_bytes(),
                    qrcode::EcLevel::L,
                )?;
                let mut png = Vec::new();
                encode_png(&mut png, &code)?;
                let mut status = self.status()?;
                status["qr"] = json!(STANDARD.encode(png));
                Ok(status)
            }
        }
    }

    fn status(&self) -> Result<Value> {
        let (devices, invitation) = self.pairing.local_status()?;
        Ok(json!({
            "ok": true,
            "transport": if self.invite.tailnet { "tailnet" } else { "lan" },
            "tailnet_account": self.tailnet_account,
            "address": self.address,
            "paired": devices.len(),
            "devices": devices,
            "in_use": self.session.available_permits() == 0,
            "handoff_device": self.handoff.candidate(),
            "invitation_seconds": invitation.map_or(0, |time| time.as_millis().div_ceil(1000)),
            "file_root": self.invite.file_scope,
        }))
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}
