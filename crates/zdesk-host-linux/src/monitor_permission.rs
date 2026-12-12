use std::{
    fs::OpenOptions,
    io::{ErrorKind, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

use anyhow::{Context, Result, ensure};

const MAX_TOKEN_LENGTH: usize = 256;

pub fn load(path: &Path) -> Result<Option<String>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    let file = match file {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("open saved monitor permission"),
    };
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == rustix::process::geteuid().as_raw()
            && metadata.mode() & 0o077 == 0,
        "monitor permission must be a regular file private to the desktop user"
    );
    let mut token = String::new();
    file.take(MAX_TOKEN_LENGTH as u64 + 1)
        .read_to_string(&mut token)
        .context("read portal monitor permission")?;
    validate(&token)?;
    Ok(Some(token))
}

pub fn store(path: &Path, token: &str, replace: bool) -> Result<()> {
    validate(token)?;
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(directory)
        .context("create a private monitor permission file")?;
    file.write_all(token.as_bytes())?;
    file.as_file().sync_all()?;
    let result = if replace {
        file.persist(path)
    } else {
        file.persist_noclobber(path)
    };
    result
        .map_err(|error| error.error)
        .context("save rotated monitor permission")?;
    Ok(())
}

fn validate(token: &str) -> Result<()> {
    ensure!(
        (1..=MAX_TOKEN_LENGTH).contains(&token.len())
            && token.bytes().all(|byte| byte.is_ascii_graphic()),
        "invalid monitor permission token"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn missing_token_allows_first_approval() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let token = dir.path().join("new-monitor");
        assert_eq!(load(&token)?, None);
        Ok(())
    }

    #[test]
    fn rotates_tokens_and_requires_owner_only_access() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let token = dir.path().join("token");
        store(&token, "initial-token", false)?;
        assert_eq!(load(&token)?.as_deref(), Some("initial-token"));
        assert!(store(&token, "replacement-token", false).is_err());
        store(&token, "replacement-token", true)?;
        assert_eq!(load(&token)?.as_deref(), Some("replacement-token"));
        fs::set_permissions(&token, fs::Permissions::from_mode(0o644))?;
        assert!(load(&token).is_err());
        Ok(())
    }

    #[test]
    fn rejects_symlinks_and_leaves_the_previous_token_on_invalid_rotation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let token = dir.path().join("token");
        let symlink = dir.path().join("symlink");
        store(&token, "original-token", false)?;
        std::os::unix::fs::symlink(&token, &symlink)?;
        assert!(load(&symlink).is_err());
        assert!(store(&token, "invalid\n", true).is_err());
        assert_eq!(load(&token)?.as_deref(), Some("original-token"));
        Ok(())
    }
}
