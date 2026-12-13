#![cfg(target_os = "linux")]

use std::{env, fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};

use tokio::io::AsyncReadExt;
use zdesk_core::tailscale::Node;

#[tokio::test]
async fn pairing_recovers_from_a_node_whose_dials_keep_timing_out() -> anyhow::Result<()> {
    if let Some(config) = env::var_os("ZDESK_PAIRING_TEST_CONFIG") {
        let (node, mut socket) =
            Node::open_pairing(PathBuf::from(config), "100.64.0.2:47950".parse()?).await?;
        assert_eq!(node.address().octets(), [100, 64, 0, 1]);
        let mut marker = [0];
        socket.read_exact(&mut marker).await?;
        assert_eq!(marker, [2]);
        return Ok(());
    }

    let fixture = tempfile::tempdir()?;
    let config = fixture.path().join("tailscale.json");
    fs::write(&config, br#"{"hostname":"pairing-retry"}"#)?;
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600))?;
    let bridge = fixture.path().join("libzdesk_tsnet.so");
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pairing_bridge.c");
    assert!(
        Command::new("cc")
            .args(["-shared", "-fPIC", "-o"])
            .arg(&bridge)
            .arg(source)
            .status()?
            .success()
    );
    let child = Command::new(env::current_exe()?)
        .args([
            "--exact",
            "pairing_recovers_from_a_node_whose_dials_keep_timing_out",
        ])
        .env("ZDESK_PAIRING_TEST_CONFIG", config)
        .env("ZDESK_TSNET_LIBRARY", bridge)
        .output()?;
    assert!(
        child.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    Ok(())
}
