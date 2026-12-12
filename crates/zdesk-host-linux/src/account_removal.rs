use std::{
    fs::{self, File, Metadata, OpenOptions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use rustix::{
    fs::{FlockOperation, flock},
    io::Errno,
    process::geteuid,
};

pub(super) fn forget(root: &Path, account: &str) -> Result<()> {
    let root = root.canonicalize()?;
    check_directory(&fs::metadata(&root)?)?;
    let directory = if account == "legacy" {
        root
    } else {
        ensure!(is_profile_id(account), "Invalid Tailscale account");
        let profiles = root.join("tailscale-accounts");
        check_directory(&fs::symlink_metadata(&profiles)?)?;
        profiles.join(account)
    };
    check_directory(&fs::symlink_metadata(&directory)?)?;

    let configuration = directory.join("host-tailscale.json");
    let info =
        fs::symlink_metadata(&configuration).context("Could not find the Tailscale account")?;
    ensure!(
        info.is_file() && info.uid() == geteuid().as_raw(),
        "Invalid Tailscale configuration file"
    );

    let state = directory.join("tailscale-state");
    let lease = lock_node_state(&state)?;
    let retired = tempfile::Builder::new()
        .prefix(".removed-account-")
        .tempdir_in(&directory)?;
    let retired_config = retired.path().join("host-tailscale.json");
    fs::rename(&configuration, &retired_config)
        .context("Could not remove the Tailscale configuration")?;
    if lease.is_some()
        && let Err(error) = fs::rename(&state, retired.path().join("tailscale-state"))
    {
        if fs::rename(&retired_config, &configuration).is_err() {
            let _ = retired.keep();
            return Err(error).context("Could not finish removing the Tailscale account");
        }
        return Err(error).context("Could not remove the Tailscale node state");
    }
    retired
        .close()
        .context("Could not clear the local Tailscale files")?;
    drop(lease);
    if account != "legacy" {
        let _ = fs::remove_dir(&directory);
    }
    Ok(())
}

pub(super) fn is_profile_id(account: &str) -> bool {
    account.strip_prefix("account-").is_some_and(|suffix| {
        suffix.len() == 6 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

fn check_directory(info: &Metadata) -> Result<()> {
    ensure!(
        info.is_dir() && info.uid() == geteuid().as_raw() && info.mode() & 0o022 == 0,
        "Tailscale account must use an owner-controlled directory"
    );
    Ok(())
}

fn lock_node_state(state: &Path) -> Result<Option<File>> {
    match fs::symlink_metadata(state) {
        Ok(info) => check_directory(&info)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(state.join("zdesk.lock"))?;
    let info = lock.metadata()?;
    ensure!(
        info.is_file() && info.uid() == geteuid().as_raw() && info.mode() & 0o077 == 0,
        "Invalid Tailscale node lock"
    );
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(lock)),
        Err(Errno::WOULDBLOCK) => anyhow::bail!("The Tailscale account is in use"),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_profile(directory: &Path) -> Result<()> {
        fs::create_dir_all(directory.join("tailscale-state"))?;
        fs::write(directory.join("host-tailscale.json"), b"fixture config")?;
        fs::write(
            directory.join("tailscale-state/node.state"),
            b"fixture state",
        )?;
        Ok(())
    }

    #[test]
    fn removes_only_the_requested_account_and_its_state() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path();
        let profile = root.join("tailscale-accounts/account-123abc");
        create_profile(root)?;
        create_profile(&profile)?;
        fs::write(root.join("host-identity.json"), b"fixture identity")?;

        forget(root, "account-123abc")?;
        assert!(!profile.exists());
        assert!(root.join("host-tailscale.json").exists());

        forget(root, "legacy")?;
        assert!(!root.join("host-tailscale.json").exists());
        assert!(!root.join("tailscale-state").exists());
        assert!(root.join("host-identity.json").exists());
        Ok(())
    }

    #[test]
    fn does_not_remove_a_running_account_or_follow_a_symlink() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path();
        create_profile(root)?;
        let lease = lock_node_state(&root.join("tailscale-state"))?.unwrap();
        assert!(
            forget(root, "legacy")
                .unwrap_err()
                .to_string()
                .contains("in use")
        );
        assert!(root.join("host-tailscale.json").exists());
        drop(lease);

        let profiles = root.join("tailscale-accounts");
        fs::create_dir(&profiles)?;
        std::os::unix::fs::symlink(root, profiles.join("account-123abc"))?;
        assert!(forget(root, "account-123abc").is_err());
        assert!(root.join("tailscale-state/node.state").exists());
        Ok(())
    }
}
