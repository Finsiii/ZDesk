use std::{
    fmt::Write as _,
    fs::File,
    io::{Read, Seek, Write},
    os::fd::{AsRawFd, OwnedFd},
    path::Path,
    sync::Arc,
};

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::{
    digest::{self, SHA256},
    rand::{SecureRandom, SystemRandom},
};
use rustix::{
    fs::{
        AtFlags, Dir, FileType, Mode, OFlags, RenameFlags, ResolveFlags, Stat, fstat, mkdirat,
        open, openat, openat2, renameat_with, unlinkat,
    },
    io::Errno,
};
use serde_json::{Value, json};

const RESOLVE: ResolveFlags = ResolveFlags::BENEATH
    .union(ResolveFlags::NO_SYMLINKS)
    .union(ResolveFlags::NO_XDEV);
const CHUNK: usize = 8 * 1024;
const MAX_TRANSFER: u64 = 64 * 1024 * 1024;
const MAX_LIST_BYTES: usize = 14 * 1024;
const MAX_LIST_SCAN: usize = 4096;
const TEMP_PREFIX: &str = ".zdesk-upload-";

pub(crate) struct FileRoot(OwnedFd);

impl FileRoot {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let root = open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .context("Open the workspace directory")?;
        openat2(
            &root,
            ".",
            OFlags::PATH | OFlags::DIRECTORY,
            Mode::empty(),
            RESOLVE,
        )
        .context("Workspace paths require Linux openat2 confinement")?;
        Ok(Self(root))
    }

    fn directory(&self, path: &str) -> Result<OwnedFd> {
        validate_path(path, true)?;
        let path = if path.is_empty() { "." } else { path };
        openat2(
            &self.0,
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            RESOLVE,
        )
        .context("Open workspace directory")
    }

    fn parent<'a>(&self, path: &'a str) -> Result<(OwnedFd, &'a str)> {
        validate_path(path, false)?;
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        Ok((self.directory(parent)?, name))
    }
}

pub(super) struct Files {
    root: Arc<FileRoot>,
    transfer: Option<Transfer>,
}

enum Transfer {
    Upload(Box<Upload>),
    Download(Download),
}

struct Upload {
    directory: OwnedFd,
    path: String,
    temp_name: String,
    file: File,
    size: u64,
    offset: u64,
    expected_hash: String,
    hash: digest::Context,
    committed: bool,
}

impl Drop for Upload {
    fn drop(&mut self) {
        if !self.committed
            && let Err(error) = unlinkat(&self.directory, self.temp_name.as_str(), AtFlags::empty())
            && error != Errno::NOENT
        {
            tracing::warn!(%error, "Failed to remove incomplete workspace upload");
        }
    }
}

struct Download {
    file: File,
    size: u64,
    offset: u64,
}

impl Files {
    pub(super) fn new(root: Arc<FileRoot>) -> Self {
        Self {
            root,
            transfer: None,
        }
    }

    pub(super) fn handle(
        &mut self,
        op: &str,
        request: &Value,
        ensure_open: impl Fn() -> Result<()>,
    ) -> Result<Value> {
        ensure_open()?;
        match op {
            "list" => self.list(required_str(request, "path")?),
            "mkdir" => {
                let (directory, name) = self.root.parent(required_str(request, "path")?)?;
                ensure_open()?;
                mkdirat(&directory, name, Mode::RWXU).context("Create workspace directory")?;
                Ok(json!({}))
            }
            "rename" => {
                let (directory, name) = self.root.parent(required_str(request, "path")?)?;
                let (target, new_name) = self.root.parent(required_str(request, "to")?)?;
                inspect(&directory, name)?;
                ensure_open()?;
                renameat_with(&directory, name, &target, new_name, RenameFlags::NOREPLACE)
                    .context("Rename workspace entry without overwriting")?;
                Ok(json!({}))
            }
            "delete" => {
                let (directory, name) = self.root.parent(required_str(request, "path")?)?;
                let (_, stat) = inspect(&directory, name)?;
                let flags = if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
                    AtFlags::REMOVEDIR
                } else {
                    AtFlags::empty()
                };
                ensure_open()?;
                unlinkat(&directory, name, flags).context("Remove workspace entry")?;
                Ok(json!({}))
            }
            "download_start" => self.download_start(required_str(request, "path")?, ensure_open),
            "download_chunk" => self.download_chunk(required_u64(request, "offset")?),
            "upload_start" => self.upload_start(
                required_str(request, "path")?,
                required_u64(request, "size")?,
                required_str(request, "sha256")?,
            ),
            "upload_chunk" => self.upload_chunk(
                required_u64(request, "offset")?,
                required_str(request, "data")?,
            ),
            "upload_finish" => self.upload_finish(ensure_open),
            "cancel_transfer" => {
                self.transfer = None;
                Ok(json!({}))
            }
            _ => bail!("Unknown file operation"),
        }
    }

    fn list(&self, path: &str) -> Result<Value> {
        let directory = self.root.directory(path)?;
        let mut entries = Vec::new();
        let mut used = 0;
        let mut truncated = false;
        for (index, entry) in Dir::read_from(&directory)?.enumerate() {
            if index >= MAX_LIST_SCAN {
                truncated = true;
                break;
            }
            let entry = entry?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            if !valid_component(name) {
                continue;
            }
            let Ok((_, stat)) = inspect(&directory, name) else {
                continue;
            };
            let is_directory = FileType::from_raw_mode(stat.st_mode) == FileType::Directory;
            let decoded = json!({"name":name, "directory":is_directory, "size":stat.st_size});
            used += serde_json::to_vec(&decoded)?.len() + 1;
            if used > MAX_LIST_BYTES {
                truncated = true;
                break;
            }
            entries.push((name.to_owned(), decoded));
        }
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let values: Vec<_> = entries.into_iter().map(|(_, entry)| entry).collect();
        Ok(json!({"entries":values, "truncated":truncated}))
    }

    fn download_start(
        &mut self,
        path: &str,
        ensure_open: impl Fn() -> Result<()>,
    ) -> Result<Value> {
        ensure!(
            self.transfer.is_none(),
            "Finish or cancel the active transfer first"
        );
        let (directory, name) = self.root.parent(path)?;
        let (entry, stat) = inspect(&directory, name)?;
        ensure!(
            FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile,
            "Select a regular file"
        );
        let size = u64::try_from(stat.st_size).context("Invalid file size")?;
        ensure!(
            size <= MAX_TRANSFER,
            "File exceeds the 64 MiB transfer limit"
        );
        let mut file = File::open(format!("/proc/self/fd/{}", entry.as_raw_fd()))
            .context("Read workspace file")?;
        let mut hash = digest::Context::new(&SHA256);
        let mut buffer = [0; CHUNK];
        let mut remaining = size;
        while remaining != 0 {
            ensure_open()?;
            let length = remaining.min(CHUNK as u64) as usize;
            file.read_exact(&mut buffer[..length])
                .context("File changed during download setup")?;
            hash.update(&buffer[..length]);
            remaining -= length as u64;
        }
        file.rewind()?;
        self.transfer = Some(Transfer::Download(Download {
            file,
            size,
            offset: 0,
        }));
        Ok(json!({"size":size, "sha256":hex(hash.finish().as_ref())}))
    }

    fn download_chunk(&mut self, offset: u64) -> Result<Value> {
        let Some(Transfer::Download(download)) = &mut self.transfer else {
            bail!("No download in progress");
        };
        ensure!(offset == download.offset, "Unexpected download offset");
        let length = (download.size - offset).min(CHUNK as u64) as usize;
        let mut buffer = [0; CHUNK];
        if let Err(error) = download.file.read_exact(&mut buffer[..length]) {
            self.transfer = None;
            return Err(error).context("File changed during download");
        }
        download.offset += length as u64;
        let next = download.offset;
        let done = next == download.size;
        if done {
            self.transfer = None;
        }
        Ok(json!({"data":STANDARD.encode(&buffer[..length]), "offset":next, "done":done}))
    }

    fn upload_start(&mut self, path: &str, size: u64, sha256: &str) -> Result<Value> {
        ensure!(
            self.transfer.is_none(),
            "Finish or cancel the active transfer first"
        );
        ensure!(
            size <= MAX_TRANSFER,
            "File exceeds the 64 MiB transfer limit"
        );
        ensure!(
            sha256.len() == 64 && sha256.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Invalid SHA-256 digest"
        );
        let (directory, name) = self.root.parent(path)?;
        match rustix::fs::statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => bail!("A workspace entry already exists at the destination"),
            Err(Errno::NOENT) => {}
            Err(error) => return Err(error).context("Check upload destination"),
        }
        let mut nonce = [0; 16];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| anyhow::anyhow!("Could not create an upload nonce"))?;
        let temp_name = format!("{TEMP_PREFIX}{}", hex(&nonce));
        let file = openat(
            &directory,
            temp_name.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .context("Create temporary workspace upload")?;
        self.transfer = Some(Transfer::Upload(Box::new(Upload {
            directory,
            path: path.to_owned(),
            temp_name,
            file: file.into(),
            size,
            offset: 0,
            expected_hash: sha256.to_ascii_lowercase(),
            hash: digest::Context::new(&SHA256),
            committed: false,
        })));
        Ok(json!({}))
    }

    fn upload_chunk(&mut self, offset: u64, data: &str) -> Result<Value> {
        let Some(Transfer::Upload(upload)) = &mut self.transfer else {
            bail!("No upload in progress");
        };
        ensure!(offset == upload.offset, "Unexpected upload offset");
        ensure!(
            data.len() <= CHUNK.div_ceil(3) * 4,
            "Upload chunk exceeds 8 KiB"
        );
        let bytes = STANDARD.decode(data).context("Invalid upload data")?;
        ensure!(
            !bytes.is_empty() && bytes.len() <= CHUNK,
            "Invalid upload chunk size"
        );
        ensure!(
            offset + bytes.len() as u64 <= upload.size,
            "Upload exceeds the declared file size"
        );
        if let Err(error) = upload.file.write_all(&bytes) {
            self.transfer = None;
            return Err(error).context("Write workspace upload");
        }
        upload.hash.update(&bytes);
        upload.offset += bytes.len() as u64;
        Ok(json!({"offset":upload.offset}))
    }

    fn upload_finish(&mut self, ensure_open: impl Fn() -> Result<()>) -> Result<Value> {
        let Some(Transfer::Upload(mut upload)) = self
            .transfer
            .take_if(|transfer| matches!(transfer, Transfer::Upload(_)))
        else {
            bail!("No upload in progress");
        };
        ensure!(
            upload.offset == upload.size,
            "Upload size does not match the declared file size"
        );
        let hash = hex(upload.hash.clone().finish().as_ref());
        ensure!(
            hash == upload.expected_hash,
            "Workspace upload failed SHA-256 verification"
        );
        let (destination, name) = self.root.parent(&upload.path)?;
        let original = fstat(&upload.directory)?;
        let current = fstat(&destination)?;
        ensure!(
            (original.st_dev, original.st_ino) == (current.st_dev, current.st_ino),
            "The upload directory has moved"
        );
        let temporary = rustix::fs::statat(
            &upload.directory,
            upload.temp_name.as_str(),
            AtFlags::SYMLINK_NOFOLLOW,
        )?;
        let open = fstat(&upload.file)?;
        ensure!(
            (temporary.st_dev, temporary.st_ino) == (open.st_dev, open.st_ino),
            "The temporary upload has been replaced"
        );
        upload
            .file
            .sync_all()
            .context("Flush the workspace upload")?;
        ensure_open()?;
        renameat_with(
            &upload.directory,
            upload.temp_name.as_str(),
            &destination,
            name,
            RenameFlags::NOREPLACE,
        )
        .context("Save the workspace upload without overwriting")?;
        upload.committed = true;
        Ok(json!({"size":upload.size, "sha256":hash}))
    }
}

fn inspect(directory: &OwnedFd, name: &str) -> Result<(OwnedFd, Stat)> {
    let entry = openat2(
        directory,
        name,
        OFlags::PATH | OFlags::CLOEXEC,
        Mode::empty(),
        RESOLVE,
    )
    .context("Open workspace entry")?;
    let stat = fstat(&entry)?;
    let kind = FileType::from_raw_mode(stat.st_mode);
    ensure!(
        kind == FileType::Directory || (kind == FileType::RegularFile && stat.st_nlink == 1),
        "Unsupported workspace entry"
    );
    Ok((entry, stat))
}

fn validate_path(path: &str, allow_root: bool) -> Result<()> {
    ensure!(
        (allow_root && path.is_empty())
            || (!path.is_empty() && path.len() <= 1024 && path.split('/').all(valid_component)),
        "Invalid workspace-relative path"
    );
    Ok(())
}

fn valid_component(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name.starts_with(TEMP_PREFIX)
        && !name.chars().any(char::is_control)
}

fn required_str<'a>(request: &'a Value, key: &str) -> Result<&'a str> {
    request[key]
        .as_str()
        .with_context(|| format!("Missing {key}"))
}

fn required_u64(request: &Value, key: &str) -> Result<u64> {
    request[key]
        .as_u64()
        .with_context(|| format!("Missing {key}"))
}

fn hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(output, "{byte:02x}");
    }
    output
}
