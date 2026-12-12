use std::{
    fs::{File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::{identity::decode_certificate, rtc::WorkspaceAccess, signaling::Trust};

const MAX_PEERS: usize = 32;
const MAX_BYTES: u64 = 288 * 1024;

pub(super) struct Roster {
    path: PathBuf,
    _lock: File,
    peers: Vec<PairedDevice>,
}

#[derive(Clone)]
pub(super) struct PairedDevice {
    pub desktop: Trust,
    pub workspace: WorkspaceAccess,
    pub file_scope: Option<PathBuf>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Device {
    certificate: String,
    control: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workspace: Option<WorkspaceAccess>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file_scope: Option<PathBuf>,
}

impl Roster {
    pub(super) fn open(path: PathBuf) -> Result<Self> {
        let mut lock_path = path.as_os_str().to_owned();
        lock_path.push(".lock");
        let lock = private_options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)
            .context("open pairing roster lock")?;
        check_private_file(&lock)?;
        lock.try_lock()
            .context("pairing roster is already in use")?;
        let peers = match private_options().open(&path) {
            Ok(file) => {
                check_private_file(&file)?;
                read_peers(file)?
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error).context("open pairing roster"),
        };
        Ok(Self {
            path,
            _lock: lock,
            peers,
        })
    }

    pub(super) fn peers(&self) -> &[PairedDevice] {
        &self.peers
    }

    pub(super) fn store(&mut self, peers: Vec<PairedDevice>) -> Result<()> {
        ensure!(peers.len() <= MAX_PEERS, "pairing roster is full");
        let parent = self
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        #[cfg(unix)]
        let directory = File::open(parent).context("open pairing roster directory")?;
        let mut file = NamedTempFile::new_in(parent).context("create pairing roster")?;
        let devices = peers
            .iter()
            .map(|peer| Device {
                certificate: STANDARD_NO_PAD.encode(&peer.desktop.certificate),
                control: peer.desktop.control,
                workspace: peer.workspace.has_any().then_some(peer.workspace),
                file_scope: peer.file_scope.clone(),
            })
            .collect::<Vec<_>>();
        let encoded = serde_json::to_vec(&devices)?;
        ensure!(
            encoded.len() as u64 <= MAX_BYTES,
            "pairing roster exceeds limit"
        );
        file.write_all(&encoded)?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(&self.path)
            .map_err(|error| error.error)
            .context("replace pairing roster")?;
        self.peers = peers;
        #[cfg(unix)]
        if let Err(error) = directory.sync_all() {
            tracing::warn!(%error, "failed to sync pairing roster directory");
        }
        Ok(())
    }
}

fn read_peers(file: File) -> Result<Vec<PairedDevice>> {
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "pairing roster exceeds limit"
    );
    let devices: Vec<Device> = serde_json::from_slice(&bytes).context("read pairing roster")?;
    ensure!(
        devices.len() <= MAX_PEERS,
        "pairing roster exceeds device limit"
    );
    let mut peers = Vec::<PairedDevice>::with_capacity(devices.len());
    for device in devices {
        let certificate = decode_certificate(&device.certificate)?;
        ensure!(
            !peers
                .iter()
                .any(|peer| peer.desktop.certificate == certificate),
            "duplicate device in pairing roster"
        );
        let workspace = device.workspace.unwrap_or_default();
        ensure!(
            workspace.files == device.file_scope.is_some()
                && device
                    .file_scope
                    .as_ref()
                    .is_none_or(|path| path.is_absolute())
                && (!workspace.files_read_only || workspace.files),
            "invalid workspace grant in pairing roster"
        );
        peers.push(PairedDevice {
            desktop: Trust {
                certificate,
                control: device.control,
            },
            workspace,
            file_scope: device.file_scope,
        });
    }
    Ok(peers)
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    options
}

fn check_private_file(file: &File) -> Result<()> {
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "pairing roster must be a regular file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "pairing roster must have owner-only permissions"
        );
    }
    Ok(())
}
