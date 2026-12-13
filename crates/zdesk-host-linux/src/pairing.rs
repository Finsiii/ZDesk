use std::{
    fs::{DirBuilder, OpenOptions},
    io::{self, BufRead, IsTerminal, Write},
    net::{SocketAddr, UdpSocket},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use qrcode::{Color, QrCode, render::unicode};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::mpsc,
};
use tokio_rustls::server::TlsStream;
use zdesk_core::{
    pairing::PairingHost,
    rtc::{WorkspaceAccess, private_address},
    signaling::{SessionGrant, SignalingServer},
};

#[derive(Clone)]
pub(super) enum Authentication {
    Static(Arc<SignalingServer>),
    Pairing(Arc<PairingHost>),
}

impl Authentication {
    pub(super) async fn accept<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: S,
        allow_pairing: bool,
    ) -> Result<Option<(TlsStream<S>, SessionGrant)>> {
        if let Self::Pairing(host) = self
            && allow_pairing
        {
            return host.accept(stream).await;
        }
        self.signaling()?
            .accept_session_stream(stream)
            .await
            .map(Some)
    }

    pub(super) async fn accept_overlay<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: S,
        allow_pairing: bool,
    ) -> Result<Option<(TlsStream<S>, SessionGrant)>> {
        if let Self::Pairing(host) = self
            && allow_pairing
        {
            return host.accept_overlay(stream).await;
        }
        self.signaling()?.accept_overlay(stream).await.map(Some)
    }

    pub(super) fn signaling(&self) -> Result<Arc<SignalingServer>> {
        match self {
            Self::Static(server) => Ok(server.clone()),
            Self::Pairing(host) => host.signaling(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(super) enum Access {
    View,
    Control,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(super) enum WorkspaceCapability {
    Metrics,
    Terminal,
    FilesRead,
    FilesWrite,
    Clipboard,
}

pub(super) fn workspace_access(capabilities: &[WorkspaceCapability]) -> Result<WorkspaceAccess> {
    let mut access = WorkspaceAccess::default();
    for capability in capabilities {
        let enabled = match capability {
            WorkspaceCapability::Metrics => &mut access.metrics,
            WorkspaceCapability::Terminal => &mut access.terminal,
            WorkspaceCapability::FilesRead | WorkspaceCapability::FilesWrite => &mut access.files,
            WorkspaceCapability::Clipboard => &mut access.clipboard,
        };
        ensure!(
            !*enabled,
            "duplicate or conflicting workspace pairing capabilities"
        );
        *enabled = true;
        if *capability == WorkspaceCapability::FilesRead {
            access.files_read_only = true;
        }
    }
    Ok(access)
}

pub(super) struct Invite {
    pub access: Access,
    pub workspace: WorkspaceAccess,
    pub file_scope: Option<PathBuf>,
    pub tailnet: bool,
    pub image: Option<PathBuf>,
    pub dashboard_socket: Option<PathBuf>,
}

impl Invite {
    pub(super) fn show(&self, authentication: &Authentication, address: SocketAddr) -> Result<()> {
        let Authentication::Pairing(host) = authentication else {
            anyhow::bail!("pairing is unavailable");
        };
        let link = host.invite(address, self.access == Access::Control, self.workspace)?;
        let code =
            QrCode::with_error_correction_level(link.encode()?.as_bytes(), qrcode::EcLevel::L)?;
        let mut output = io::stdout().lock();
        writeln!(
            output,
            "Open ZDesk on your phone and scan this one-time QR to {}.",
            match self.access {
                Access::View => "view the desktop",
                Access::Control => "control the desktop",
            },
        )?;
        if self.workspace.has_any() {
            writeln!(output, "Workspace permissions for this QR:")?;
            if self.workspace.metrics {
                writeln!(output, "  System metrics")?;
            }
            if self.workspace.terminal {
                writeln!(
                    output,
                    "  Terminal (runs with your Linux user's permissions)"
                )?;
            }
            if self.workspace.clipboard {
                writeln!(output, "  Clipboard")?;
            }
            if let Some(path) = self.file_scope.as_deref().filter(|_| self.workspace.files) {
                let mode = if self.workspace.files_read_only {
                    "read only"
                } else {
                    "read and write"
                };
                writeln!(output, "  Files ({mode}): {}", path.display())?;
            }
        }
        if let Some(path) = &self.image {
            write_png(path, &code)?;
            writeln!(output, "Pairing QR image written to {}", path.display())?;
        } else {
            let image = code.render::<unicode::Dense1x2>().build();
            for row in image.lines() {
                writeln!(output, "\x1b[30;107m{row}\x1b[0m")?;
            }
        }
        output.flush()?;
        Ok(())
    }

    pub(super) fn renew_from_terminal(&self) -> Result<Option<mpsc::Receiver<()>>> {
        if self.image.is_some() || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Ok(None);
        }
        println!("Press Enter to replace the pairing QR.");
        let (send, receive) = mpsc::channel(1);
        std::thread::Builder::new()
            .name("zdesk-pairing-terminal".into())
            .spawn(move || {
                for line in io::stdin().lock().lines() {
                    let Ok(line) = line else { break };
                    if line.trim().is_empty() && send.blocking_send(()).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Some(receive))
    }
}

pub(super) fn default_identity_path() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .context("set HOME or pass --identity")?;
    let directory = base.join("zdesk");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)?;
    Ok(directory.join("host-identity.json"))
}

pub(super) fn default_bind() -> Result<SocketAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket
        .connect("192.0.2.1:9")
        .context("could not find a LAN route; pass --bind with the local network address")?;
    let mut local = socket.local_addr()?;
    ensure!(
        private_address(local.ip()) && !local.ip().is_loopback(),
        "could not find a private LAN address; pass --bind with the local network address"
    );
    local.set_port(47950);
    Ok(local)
}

pub(super) fn encode_png(output: impl Write, code: &QrCode) -> Result<()> {
    const BORDER: usize = 4;
    const MODULE_PIXELS: usize = 6;
    let modules = code.width();
    let dimension = (modules + 2 * BORDER) * MODULE_PIXELS;
    let margin = BORDER * MODULE_PIXELS;
    let mut pixels = vec![255; dimension * dimension];
    for y in 0..modules {
        for x in 0..modules {
            if code[(x, y)] == Color::Dark {
                let left = margin + x * MODULE_PIXELS;
                let top = margin + y * MODULE_PIXELS;
                for row in top..top + MODULE_PIXELS {
                    let start = row * dimension + left;
                    pixels[start..start + MODULE_PIXELS].fill(0);
                }
            }
        }
    }
    let mut encoder = png::Encoder::new(output, dimension as u32, dimension as u32);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&pixels)?;
    writer.finish()?;
    Ok(())
}

fn write_png(path: &Path, code: &QrCode) -> Result<()> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .context("create private pairing QR image")?;
    let result = encode_png(file, code);
    if result.is_err() {
        std::fs::remove_file(path).context("remove incomplete pairing QR image")?;
    }
    result
}
