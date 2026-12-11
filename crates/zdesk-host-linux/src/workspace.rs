mod clipboard;
mod files;
mod terminal;

use std::{
    fs::{self, File},
    io::{BufRead, BufReader},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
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
use terminal::Terminal;

#[derive(clap::Args)]
pub(super) struct Grants {
    #[arg(long = "metrics", value_name = "CERTIFICATE")]
    metrics: Vec<PathBuf>,
    #[arg(long = "files", requires = "file_root", value_name = "CERTIFICATE")]
    files: Vec<PathBuf>,
    #[arg(long, requires = "files")]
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
        path = ?peer.connection_type, access.metrics, access.files, access.terminal, access.clipboard,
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
            "list" | "mkdir" | "rename" | "delete" | "download_start" | "download_chunk"
            | "upload_start" | "upload_chunk" | "upload_finish" | "cancel_transfer" => self
                .files
                .as_mut()
                .context("File access is not authorized")?
                .handle(op, request, ensure_open),
            "terminal_open" | "terminal_send" | "terminal_poll" | "terminal_resize"
            | "terminal_close" => {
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

#[derive(Clone, Copy, Serialize)]
struct Snapshot {
    cpu_percent: Option<f64>,
    memory_total_kib: u64,
    memory_available_kib: u64,
    uptime_seconds: u64,
    load_1: f64,
}

#[derive(Clone, Copy)]
struct Cpu {
    idle: u64,
    total: u64,
}

impl Cpu {
    fn read() -> Result<Self> {
        let mut first = String::new();
        BufReader::new(File::open("/proc/stat")?).read_line(&mut first)?;
        let mut columns = first.split_ascii_whitespace();
        ensure!(columns.next() == Some("cpu"), "CPU metrics unavailable");
        let mut idle = 0u64;
        let mut total = 0u64;
        for (index, column) in columns.take(8).enumerate() {
            let ticks: u64 = column.parse()?;
            total = total.saturating_add(ticks);
            if matches!(index, 3 | 4) {
                idle = idle.saturating_add(ticks);
            }
        }
        ensure!(total > 0, "CPU metrics unavailable");
        Ok(Self { idle, total })
    }

    fn used_since(self, before: Self) -> Option<f64> {
        let total = self.total.checked_sub(before.total)?;
        let idle = self.idle.checked_sub(before.idle)?;
        (total > 0).then(|| 100.0 * total.saturating_sub(idle) as f64 / total as f64)
    }
}

#[derive(Default)]
struct Metrics {
    last: Option<(Instant, Cpu, Snapshot)>,
}

impl Metrics {
    fn sample(&mut self) -> Result<Snapshot> {
        let now = Instant::now();
        if let Some((last, _, snapshot)) = self.last
            && now.duration_since(last) < Duration::from_secs(1)
        {
            return Ok(snapshot);
        }
        let cpu = Cpu::read()?;
        let memory = fs::read_to_string("/proc/meminfo")?;
        let memory_kib = |label| -> Result<u64> {
            let amount = memory
                .lines()
                .find_map(|line| line.strip_prefix(label))
                .and_then(|value| value.split_ascii_whitespace().next())
                .context("Memory metrics unavailable")?;
            Ok(amount.parse()?)
        };
        let uptime = fs::read_to_string("/proc/uptime")?;
        let uptime_seconds = uptime
            .split('.')
            .next()
            .context("Uptime unavailable")?
            .parse()?;
        let load = fs::read_to_string("/proc/loadavg")?;
        let load_1: f64 = load
            .split_ascii_whitespace()
            .next()
            .context("Load unavailable")?
            .parse()?;
        let snapshot = Snapshot {
            cpu_percent: self.last.and_then(|(_, before, _)| cpu.used_since(before)),
            memory_total_kib: memory_kib("MemTotal:")?,
            memory_available_kib: memory_kib("MemAvailable:")?,
            uptime_seconds,
            load_1,
        };
        self.last = Some((now, cpu, snapshot));
        Ok(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_usage_is_normalized_to_ticks_between_samples() {
        let before = Cpu {
            idle: 300,
            total: 500,
        };
        assert_eq!(
            Cpu {
                idle: 375,
                total: 600
            }
            .used_since(before),
            Some(25.0)
        );
        assert_eq!(before.used_since(before), None);
    }

    #[test]
    fn metrics_grant_keeps_terminal_and_files_closed() {
        let mut state = Operations {
            access: WorkspaceAccess {
                metrics: true,
                ..Default::default()
            },
            metrics: Metrics::default(),
            files: None,
            terminal: Terminal::default(),
            clipboard_display: None,
            clipboard: None,
            stopped: watch::channel(false).1,
            lease_ended: watch::channel(false).1,
        };
        let report = state.execute(&json!({"op":"metrics"})).unwrap();
        assert!(report["memory_total_kib"].as_u64().unwrap() > 0);
        assert!(state.execute(&json!({"op":"list", "path":""})).is_err());
        assert!(
            state
                .execute(&json!({"op":"terminal_open", "rows":24, "cols":80}))
                .is_err()
        );
    }
}
