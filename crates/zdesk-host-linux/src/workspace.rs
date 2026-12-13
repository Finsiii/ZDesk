mod clipboard;
mod files;
mod metrics;
mod processes;
mod terminal;

use std::{
    fs,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::sync::watch;
use zdesk_core::{
    identity::decode_certificate,
    rtc::{MAX_WORKSPACE_RECORD_BYTES, WorkspaceAccess, WorkspaceSession},
    signaling::WorkspaceTrust,
};

use clipboard::Clipboard;
pub(super) use files::FileRoot;
use files::Files;
use metrics::Metrics;
use terminal::Terminal;

#[derive(clap::Args)]
pub(super) struct Grants {
    #[arg(long = "metrics", value_name = "CERTIFICATE")]
    metrics: Vec<PathBuf>,
    #[arg(long = "files", requires = "file_root", value_name = "CERTIFICATE")]
    files: Vec<PathBuf>,
    /// Shared directory for explicit file grants, including persisted paired grants.
    #[arg(long)]
    file_root: Option<PathBuf>,
    #[arg(long = "terminal", value_name = "CERTIFICATE")]
    terminal: Vec<PathBuf>,
    #[arg(long = "clipboard", value_name = "CERTIFICATE")]
    clipboard: Vec<PathBuf>,
}

impl Grants {
    pub(super) fn load(self) -> Result<(Vec<WorkspaceTrust>, Option<Arc<FileRoot>>)> {
        let mut peers: Vec<WorkspaceTrust> = Vec::new();
        for (kind, files) in [
            ("metrics", self.metrics),
            ("files", self.files),
            ("terminal", self.terminal),
            ("clipboard", self.clipboard),
        ] {
            for file in files {
                let certificate = decode_certificate(&fs::read_to_string(file)?)?;
                let index = match peers
                    .iter()
                    .position(|peer| peer.certificate == certificate)
                {
                    Some(index) => index,
                    None => {
                        let index = peers.len();
                        peers.push(WorkspaceTrust {
                            certificate,
                            access: WorkspaceAccess::default(),
                        });
                        index
                    }
                };
                let access = &mut peers[index].access;
                let enabled = match kind {
                    "metrics" => &mut access.metrics,
                    "files" => &mut access.files,
                    "terminal" => &mut access.terminal,
                    _ => &mut access.clipboard,
                };
                ensure!(!*enabled, "duplicate workspace grant");
                *enabled = true;
            }
        }
        let root = self
            .file_root
            .as_deref()
            .map(FileRoot::open)
            .transpose()?
            .map(Arc::new);
        if root.as_deref().is_some_and(FileRoot::system) {
            for peer in &mut peers {
                peer.access.files_read_only = peer.access.files;
            }
        }
        Ok((peers, root))
    }
}

pub(super) async fn serve(
    mut peer: WorkspaceSession,
    file_root: Option<Arc<FileRoot>>,
    clipboard_display: Option<String>,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let access = peer.access;
    let mut state = Operations {
        access,
        metrics: Metrics::default(),
        processes: processes::Sampler::default(),
        files: file_root.filter(|_| access.files).map(Files::new),
        terminal: Terminal::default(),
        clipboard_display,
        clipboard: None,
        stopped: stop.clone(),
        lease_ended: peer.lease_status(),
    };
    let mut request_window = Instant::now();
    let mut requests = 0;
    tracing::info!(
        path = ?peer.connection_type, transport = peer.transport_name(), access.metrics, access.files, access.terminal, access.clipboard,
        "Zero Video session opened"
    );
    let result = loop {
        let request = tokio::select! {
            biased;
            _ = stop.changed() => break Ok(()),
            result = peer.receive() => match result {
                Ok(request) => request,
                Err(error) => break Err(error),
            },
            result = state.terminal.read_ready() => match result {
                Ok(()) => continue,
                Err(error) => break Err(error),
            },
        };
        if request_window.elapsed() >= Duration::from_secs(1) {
            request_window = Instant::now();
            requests = 0;
        }
        requests += 1;
        if requests > 160 {
            break Err(anyhow::anyhow!("workspace request rate exceeded"));
        }
        let (next_state, response) = tokio::task::spawn_blocking(move || {
            let response = state.request(&request);
            (state, response)
        })
        .await?;
        state = next_state;
        if *stop.borrow() {
            break Ok(());
        }
        if let Err(error) = peer.send(&response).await {
            break Err(error);
        }
    };
    tokio::task::spawn_blocking(move || drop(state)).await?;
    let _ = peer.close().await;
    tracing::info!("Zero Video session closed");
    result
}

struct Operations {
    access: WorkspaceAccess,
    metrics: Metrics,
    processes: processes::Sampler,
    files: Option<Files>,
    terminal: Terminal,
    clipboard_display: Option<String>,
    clipboard: Option<Clipboard>,
    stopped: watch::Receiver<bool>,
    lease_ended: watch::Receiver<bool>,
}

impl Operations {
    fn request(&mut self, request: &[u8]) -> Vec<u8> {
        let result = serde_json::from_slice::<Value>(request)
            .context("Invalid workspace request")
            .and_then(|request| self.execute(&request));
        let mut reply = match result {
            Ok(value) if value.is_object() => value,
            Ok(_) => json!({}),
            Err(error)
                if error.chain().any(|cause| {
                    cause
                        .downcast_ref::<rustix::io::Errno>()
                        .is_some_and(|errno| {
                            matches!(*errno, rustix::io::Errno::ACCESS | rustix::io::Errno::PERM)
                        })
                        || cause.downcast_ref::<std::io::Error>().is_some_and(|error| {
                            error.kind() == std::io::ErrorKind::PermissionDenied
                        })
                }) =>
            {
                json!({"ok": false, "error": error.to_string(), "code": "permission_denied"})
            }
            Err(error) => json!({"ok": false, "error": error.to_string()}),
        };
        if reply.get("ok").is_none() {
            reply["ok"] = true.into();
        }
        match serde_json::to_vec(&reply) {
            Ok(encoded) if encoded.len() <= MAX_WORKSPACE_RECORD_BYTES => encoded,
            _ => br#"{"ok":false,"error":"Workspace reply exceeds size limit"}"#.to_vec(),
        }
    }

    fn execute(&mut self, request: &Value) -> Result<Value> {
        let ensure_open = || {
            ensure!(
                !*self.stopped.borrow() && !*self.lease_ended.borrow(),
                "Workspace session closed"
            );
            Ok(())
        };
        ensure_open()?;
        let op = request["op"]
            .as_str()
            .context("Missing workspace operation")?;
        match op {
            "metrics" => {
                ensure!(self.access.metrics, "System metrics are not authorized");
                Ok(serde_json::to_value(self.metrics.sample()?)?)
            }
            "processes" => {
                ensure!(self.access.metrics, "System metrics are not authorized");
                Ok(serde_json::to_value(self.processes.sample(ensure_open)?)?)
            }
            "list" | "preview" | "mkdir" | "rename" | "delete" | "download_start"
            | "download_chunk" | "upload_start" | "upload_chunk" | "upload_finish"
            | "cancel_transfer" => {
                let files = self
                    .files
                    .as_mut()
                    .context("File access is not authorized")?;
                ensure!(
                    !self.access.files_read_only
                        || matches!(
                            op,
                            "list"
                                | "preview"
                                | "download_start"
                                | "download_chunk"
                                | "cancel_transfer"
                        ),
                    "File access is read-only"
                );
                files.handle(op, request, ensure_open)
            }
            "terminal_open" | "terminal_send" | "terminal_poll" | "terminal_history"
            | "terminal_resize" | "terminal_close" => {
                ensure!(self.access.terminal, "Terminal access is not authorized");
                self.terminal.handle(op, request)
            }
            "clipboard_read" | "clipboard_write" => {
                ensure!(self.access.clipboard, "Clipboard access is not authorized");
                if self.clipboard.is_none() {
                    self.clipboard = Some(Clipboard::new(self.clipboard_display.as_deref())?);
                }
                self.clipboard
                    .as_mut()
                    .context("Clipboard unavailable")?
                    .handle(op, request)
            }
            _ => bail!("Unknown workspace operation"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics_grant_keeps_terminal_and_files_closed() {
        let mut state = Operations {
            access: WorkspaceAccess {
                metrics: true,
                ..Default::default()
            },
            metrics: Metrics::default(),
            processes: processes::Sampler::default(),
            files: None,
            terminal: Terminal::default(),
            clipboard_display: None,
            clipboard: None,
            stopped: watch::channel(false).1,
            lease_ended: watch::channel(false).1,
        };
        let report = state.execute(&json!({"op":"metrics"})).unwrap();
        assert!(report["memory_total_kib"].as_u64().unwrap() > 0);
        assert!(report["logical_cpus"].as_u64().unwrap_or(0) > 0);
        assert!(report["load_5"].as_f64().is_some());
        assert!(report["load_15"].as_f64().is_some());
        assert!(report["storage"]["total_bytes"].as_u64().unwrap_or(0) > 0);
        assert_eq!(report["architecture"], std::env::consts::ARCH);
        assert!(serde_json::to_vec(&report).unwrap().len() < MAX_WORKSPACE_RECORD_BYTES);
        let processes = state.execute(&json!({"op":"processes"})).unwrap();
        assert!(processes["processes"].is_array());
        assert!(serde_json::to_vec(&processes).unwrap().len() < MAX_WORKSPACE_RECORD_BYTES);
        assert!(state.execute(&json!({"op":"list", "path":""})).is_err());
        assert!(
            state
                .execute(&json!({"op":"terminal_open", "rows":24, "cols":80}))
                .is_err()
        );
    }

    #[test]
    fn read_only_files_allow_listing_and_download_but_deny_writes() -> Result<()> {
        let directory = tempfile::tempdir()?;
        fs::write(directory.path().join("hello.txt"), b"hello world")?;
        let mut state = Operations {
            access: WorkspaceAccess {
                files: true,
                files_read_only: true,
                ..Default::default()
            },
            metrics: Metrics::default(),
            processes: processes::Sampler::default(),
            files: Some(Files::new(Arc::new(FileRoot::open(directory.path())?))),
            terminal: Terminal::default(),
            clipboard_display: None,
            clipboard: None,
            stopped: watch::channel(false).1,
            lease_ended: watch::channel(false).1,
        };
        assert!(state.execute(&json!({"op":"processes"})).is_err());
        assert_eq!(
            state.execute(&json!({"op":"list", "path":""}))?["entries"][0]["name"],
            "hello.txt"
        );
        assert_eq!(
            state.execute(&json!({"op":"download_start", "path":"hello.txt"}))?["size"],
            11
        );
        for operation in [
            "mkdir",
            "rename",
            "delete",
            "upload_start",
            "upload_chunk",
            "upload_finish",
        ] {
            assert_eq!(
                state
                    .execute(&json!({"op":operation, "path":"hello.txt"}))
                    .unwrap_err()
                    .to_string(),
                "File access is read-only"
            );
        }
        assert!(directory.path().join("hello.txt").is_file());
        Ok(())
    }
}
