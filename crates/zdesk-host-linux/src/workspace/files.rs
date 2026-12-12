use std::{
    fmt::Write as _,
    fs::File,
    io::{Read, Seek, Write},
    os::fd::{AsRawFd, OwnedFd},
    path::{Path, PathBuf},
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
        AtFlags, Dir, FileType, Mode, OFlags, RenameFlags, ResolveFlags, Stat, fstat, fstatfs,
        mkdirat, open, openat, openat2, renameat_with, unlinkat,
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
const MAX_PREVIEW_BYTES: usize = 6 * 1024;
const TEMP_PREFIX: &str = ".zdesk-upload-";

pub(crate) struct FileRoot {
    directory: OwnedFd,
    system: bool,
}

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
        let system = resolve_fd_path(&root)? == Path::new("/");
        ensure!(
            !system || !rustix::process::geteuid().is_root(),
            "System Files must run as a Linux user"
        );
        Ok(Self {
            directory: root,
            system,
        })
    }

    pub(crate) fn scope(&self) -> Result<PathBuf> {
        resolve_fd_path(&self.directory)
    }

    pub(crate) fn system(&self) -> bool {
        self.system
    }

    fn directory(&self, path: &str) -> Result<OwnedFd> {
        validate_path(path, true)?;
        let path = if path.is_empty() { "." } else { path };
        let directory = openat2(
            &self.directory,
            path,
            (if self.system {
                OFlags::PATH
            } else {
                OFlags::RDONLY
            }) | OFlags::DIRECTORY
                | OFlags::CLOEXEC,
            Mode::empty(),
            if self.system {
                ResolveFlags::IN_ROOT | ResolveFlags::NO_MAGICLINKS
            } else {
                RESOLVE
            },
        )
        .context("Open workspace directory")?;
        if self.system {
            validate_system_entry(&directory)?;
        }
        Ok(directory)
    }

    fn parent<'a>(&self, path: &'a str) -> Result<(OwnedFd, &'a str)> {
        validate_path(path, false)?;
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        Ok((self.directory(parent)?, name))
    }
}

fn resolve_fd_path(entry: &OwnedFd) -> Result<PathBuf> {
    std::fs::read_link(format!("/proc/self/fd/{}", entry.as_raw_fd()))
        .context("Identify the opened workspace path")
}

fn validate_system_entry(entry: &OwnedFd) -> Result<()> {
    let path = resolve_fd_path(entry)?;
    let fs = fstatfs(entry)?.f_type as libc::c_long;
    ensure!(
        !["/dev", "/proc", "/sys"]
            .iter()
            .any(|root| path.starts_with(root))
            && ![
                libc::PROC_SUPER_MAGIC,
                libc::SYSFS_MAGIC,
                libc::AUTOFS_SUPER_MAGIC,
                libc::DEBUGFS_MAGIC,
                libc::TRACEFS_MAGIC,
                libc::SECURITYFS_MAGIC,
                libc::CGROUP_SUPER_MAGIC,
                libc::CGROUP2_SUPER_MAGIC,
                libc::BPF_FS_MAGIC,
            ]
            .contains(&fs),
        "Linux kernel and device files are unavailable in Files"
    );
    Ok(())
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
        ensure!(
            !self.root.system()
                || matches!(
                    op,
                    "list" | "preview" | "download_start" | "download_chunk" | "cancel_transfer"
                ),
            "System Files is read-only"
        );
        match op {
            "list" => self.list(required_str(request, "path")?, &request["after"]),
            "preview" => self.preview(required_str(request, "path")?),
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

    fn list(&self, path: &str, after: &Value) -> Result<Value> {
        let directory = self.root.directory(path)?;
        let after = if after.is_null() {
            None
        } else {
            let name = required_str(after, "name")?;
            ensure!(valid_component(name), "Invalid directory page");
            Some((
                !after["directory"]
                    .as_bool()
                    .context("Invalid directory page")?,
                name,
            ))
        };
        let mut entries = Vec::new();
        let mut truncated = false;
        let mut omitted = 0;
        let readable = openat(
            &directory,
            ".",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .context("Read workspace directory")?;
        for (index, entry) in Dir::new(readable)?.enumerate() {
            if index >= MAX_LIST_SCAN {
                truncated = true;
                break;
            }
            let entry = entry?;
            let Ok(name) = entry.file_name().to_str() else {
                omitted += 1;
                continue;
            };
            if !valid_component(name) {
                continue;
            }
            let Ok((_, stat)) = inspect_entry(&directory, name, self.root.system) else {
                omitted += 1;
                continue;
            };
            let is_directory = FileType::from_raw_mode(stat.st_mode) == FileType::Directory;
            if after.is_some_and(|previous| (!is_directory, name) <= previous) {
                continue;
            }
            let decoded = json!({
                "name": name, "directory": is_directory, "size": stat.st_size,
                "modified_unix": stat.st_mtime
            });
            entries.push((!is_directory, name.to_owned(), decoded));
        }
        entries.sort_unstable_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        let mut values = Vec::new();
        let mut used = 0;
        let mut has_more = false;
        for (_, _, entry) in entries {
            used += serde_json::to_vec(&entry)?.len() + 1;
            if used > MAX_LIST_BYTES {
                has_more = true;
                break;
            }
            values.push(entry);
        }
        let next = values
            .last()
            .filter(|_| has_more)
            .map(|entry| json!({"name": entry["name"], "directory": entry["directory"]}));
        let scope = self.root.scope().ok();
        let root_name = if self.root.system {
            "/"
        } else {
            scope
                .as_deref()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .filter(|name| valid_component(name))
                .unwrap_or("Shared files")
        };
        Ok(json!({
            "entries": values,
            "next": next,
            "truncated": truncated || has_more,
            "root_name": root_name,
            "omitted": omitted
        }))
    }

    fn preview(&self, path: &str) -> Result<Value> {
        let (directory, name) = self.root.parent(path)?;
        let (entry, stat) = inspect_entry(&directory, name, self.root.system)?;
        ensure!(
            FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile,
            "Select a regular file"
        );
        let file = File::open(format!("/proc/self/fd/{}", entry.as_raw_fd()))
            .context("Read workspace file")?;
        let mut bytes = Vec::new();
        file.take((MAX_PREVIEW_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        let truncated = bytes.len() > MAX_PREVIEW_BYTES;
        bytes.truncate(MAX_PREVIEW_BYTES);
        let text = match std::str::from_utf8(&bytes) {
            Ok(text) => text,
            Err(error) if truncated && error.error_len().is_none() => {
                std::str::from_utf8(&bytes[..error.valid_up_to()])?
            }
            Err(_) => {
                bail!("Preview is available for UTF-8 text files. Download this file to open it.")
            }
        };
        ensure!(
            !text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')),
            "Preview is available for UTF-8 text files. Download this file to open it."
        );
        Ok(json!({"name":name, "text":text, "truncated":truncated}))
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
        let (entry, stat) = inspect_entry(&directory, name, self.root.system)?;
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
    inspect_entry(directory, name, false)
}

fn inspect_entry(directory: &OwnedFd, name: &str, system: bool) -> Result<(OwnedFd, Stat)> {
    let entry = openat2(
        directory,
        name,
        OFlags::PATH | OFlags::CLOEXEC,
        Mode::empty(),
        if system {
            ResolveFlags::NO_MAGICLINKS
        } else {
            RESOLVE
        },
    )
    .context("Open workspace entry")?;
    if system {
        validate_system_entry(&entry)?;
    }
    let stat = fstat(&entry)?;
    let kind = FileType::from_raw_mode(stat.st_mode);
    ensure!(
        kind == FileType::Directory
            || (kind == FileType::RegularFile && (system || stat.st_nlink == 1)),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_files_follow_normal_mounts_and_links_but_deny_kernel_files_and_writes() -> Result<()>
    {
        if rustix::process::geteuid().is_root() {
            assert!(FileRoot::open(Path::new("/")).is_err());
            return Ok(());
        }
        let fixture = tempfile::tempdir_in("/tmp")?;
        std::fs::write(fixture.path().join("notes.txt"), "System files fixture")?;
        std::os::unix::fs::symlink(
            fixture.path().join("notes.txt"),
            fixture.path().join("link"),
        )?;
        std::os::unix::fs::symlink("/proc/version", fixture.path().join("kernel"))?;
        let mut files = Files::new(Arc::new(FileRoot::open(Path::new("/"))?));
        let call = |files: &mut Files, op, path: &Path| {
            files.handle(op, &json!({"path":path.strip_prefix("/").unwrap()}), || {
                Ok(())
            })
        };
        assert_eq!(call(&mut files, "list", Path::new("/"))?["root_name"], "/");
        assert_eq!(
            call(&mut files, "preview", &fixture.path().join("link"))?["text"],
            "System files fixture"
        );
        assert!(call(&mut files, "list", Path::new("/proc")).is_err());
        assert!(call(&mut files, "preview", &fixture.path().join("kernel")).is_err());
        assert!(call(&mut files, "mkdir", &fixture.path().join("blocked")).is_err());
        Ok(())
    }

    #[test]
    fn directory_pages_preserve_order_without_duplicating_entries() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let mut expected = Vec::new();
        for index in 0..160 {
            let name = format!("{index:03}-{}", "a".repeat(130));
            std::fs::write(directory.path().join(&name), "")?;
            expected.push(name);
        }
        let mut files = Files::new(Arc::new(FileRoot::open(directory.path())?));
        let mut page = files.handle("list", &json!({"path":""}), || Ok(()))?;
        assert!(page["next"].is_object());
        let mut names = Vec::new();
        for _ in 0..4 {
            names.extend(
                page["entries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|entry| entry["name"].as_str().unwrap().to_owned()),
            );
            if page["next"].is_null() {
                break;
            }
            page = files.handle("list", &json!({"path":"", "after":page["next"]}), || Ok(()))?;
        }
        assert!(page["next"].is_null());
        assert_eq!(names, expected);
        Ok(())
    }

    #[test]
    fn file_preview_reads_nested_text_and_preserves_root_confinement() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let child = directory.path().join("notes");
        std::fs::create_dir(&child)?;
        std::fs::write(child.join("hello.txt"), "Halo dari Linux\n")?;
        std::fs::write(child.join("binary.dat"), b"\x00bad")?;
        std::os::unix::fs::symlink("hello.txt", child.join("link.txt"))?;
        let mut files = Files::new(Arc::new(FileRoot::open(directory.path())?));
        let listing = files.handle("list", &json!({"path":""}), || Ok(()))?;
        assert_eq!(
            listing["root_name"],
            directory
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .as_ref()
        );
        assert_eq!(listing["entries"][0]["name"], "notes");
        assert_eq!(
            files.handle("preview", &json!({"path":"notes/hello.txt"}), || Ok(()))?["text"],
            "Halo dari Linux\n"
        );
        for path in [
            "notes/link.txt",
            "notes/binary.dat",
            "../etc/passwd",
            "notes",
        ] {
            assert!(
                files
                    .handle("preview", &json!({"path":path}), || Ok(()))
                    .is_err()
            );
        }
        Ok(())
    }
}
