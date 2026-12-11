use std::{
    env,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    process::Command,
    time::timeout,
};
use zdesk_core::protocol::{Button, Input, VideoFormat};

const SOCKET_NAME: &str = "zdesk-input.sock";

pub fn socket_path() -> Result<PathBuf> {
    let runtime =
        PathBuf::from(env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is unset")?);
    let instance = env::var("HYPRLAND_INSTANCE_SIGNATURE").context("Hyprland session is unset")?;
    ensure!(
        runtime.is_absolute()
            && !instance.is_empty()
            && instance
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        "invalid Hyprland session address"
    );
    let path = runtime.join("hypr").join(instance).join(SOCKET_NAME);
    let metadata = path
        .symlink_metadata()
        .context("load the ZDesk Hyprland input plugin first")?;
    ensure!(
        metadata.file_type().is_socket()
            && metadata.uid() == rustix::process::geteuid().as_raw()
            && metadata.mode() & 0o077 == 0,
        "Hyprland input socket is not private to the desktop user"
    );
    Ok(path)
}

pub struct Bridge {
    socket: UnixStream,
    source: (i32, i32),
    format: VideoFormat,
}

impl Bridge {
    pub async fn open(
        path: &Path,
        output: &str,
        source: (i32, i32),
        format: VideoFormat,
    ) -> Result<Self> {
        timeout(Duration::from_secs(3), async {
            let response = Command::new("hyprctl")
                .args(["dispatch", "zdesk-arm", &std::process::id().to_string()])
                .kill_on_drop(true)
                .output()
                .await
                .context("arm the ZDesk Hyprland input plugin")?;
            ensure!(
                response.status.success() && response.stdout.trim_ascii() == b"ok",
                "Hyprland did not arm input for this host"
            );
            let socket = UnixStream::connect(path)
                .await
                .context("connect to the Hyprland input plugin")?;
            ensure!(
                socket.peer_cred()?.uid() == rustix::process::geteuid().as_raw(),
                "Hyprland input endpoint belongs to another user"
            );
            Self::negotiate(socket, output, source, format).await
        })
        .await
        .context("Hyprland input authorization timed out")?
    }

    async fn negotiate(
        mut socket: UnixStream,
        output: &str,
        source: (i32, i32),
        format: VideoFormat,
    ) -> Result<Self> {
        ensure!(
            (1..=63).contains(&output.len())
                && output
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
            "no usable Hyprland monitor was approved by the portal"
        );
        ensure!(
            source.0 > 0 && source.1 > 0,
            "portal monitor size is invalid"
        );
        let mut hello = [0; 68];
        hello[..4].copy_from_slice(b"ZDI1");
        hello[4..4 + output.len()].copy_from_slice(output.as_bytes());
        socket.write_all(&hello).await?;
        match socket
            .read_u8()
            .await
            .context("Hyprland closed the input authorization channel")?
        {
            0 => {}
            1 => bail!("Hyprland input authorization was invalid or expired"),
            2 => bail!("Hyprland input requires an active, unrotated monitor with separate bounds"),
            3 => bail!("Hyprland input requires selecting the source of the mirrored monitor"),
            4 => bail!("Hyprland did not authorize the remote keyboard or pointer"),
            5 => bail!("Unlock the active Hyprland desktop before requesting control"),
            _ => bail!("Unrecognized ZDesk Hyprland input status"),
        }
        Ok(Self {
            socket,
            source,
            format,
        })
    }

    pub async fn apply(&mut self, event: Input) -> Result<()> {
        let (op, a, b) = match event {
            Input::Move { x, y } => {
                let (width, height) = (f64::from(self.source.0), f64::from(self.source.1));
                let (x, y) = crate::coordinates(x, y, width, height, self.format);
                (
                    1,
                    (x / width * 65535.0).round() as i32,
                    (y / height * 65535.0).round() as i32,
                )
            }
            Input::Relative { x, y } => (2, i32::from(x), i32::from(y)),
            Input::Button { button, down } => {
                let index = match button {
                    Button::Left => 1,
                    Button::Right => 2,
                    Button::Middle => 3,
                };
                (3, index, i32::from(down))
            }
            Input::Scroll { x, y } => (4, i32::from(x), i32::from(y)),
            Input::Key { code, down } => (5, i32::from(code), i32::from(down)),
            Input::Release => (6, 0, 0),
        };
        let mut bytes = [0; 9];
        bytes[0] = op;
        bytes[1..5].copy_from_slice(&a.to_le_bytes());
        bytes[5..].copy_from_slice(&b.to_le_bytes());
        self.socket
            .write_all(&bytes)
            .await
            .context("Hyprland input channel closed")
    }

    pub async fn revoked(&self) -> Result<()> {
        loop {
            self.socket.readable().await?;
            match self.socket.try_read(&mut [0; 1]) {
                Ok(0) => return Ok(()),
                Ok(_) => anyhow::bail!("unexpected data from the Hyprland input plugin"),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn binds_input_to_the_approved_monitor_before_sending_events() {
        let (client, mut plugin) = UnixStream::pair().unwrap();
        let plugin_task = tokio::spawn(async move {
            let mut hello = [0; 68];
            plugin.read_exact(&mut hello).await.unwrap();
            assert_eq!(&hello[..9], b"ZDI1eDP-2");
            assert!(hello[9..].iter().all(|byte| *byte == 0));
            plugin.write_all(&[0]).await.unwrap();
            let mut event = [0; 9];
            plugin.read_exact(&mut event).await.unwrap();
            assert_eq!(event, [3, 2, 0, 0, 0, 1, 0, 0, 0]);
        });
        let mut bridge = Bridge::negotiate(client, "eDP-2", (1920, 1080), format())
            .await
            .unwrap();
        bridge
            .apply(Input::Button {
                button: Button::Right,
                down: true,
            })
            .await
            .unwrap();
        plugin_task.await.unwrap();
        bridge.revoked().await.unwrap();
    }

    #[tokio::test]
    async fn denies_input_if_compositor_does_not_approve() {
        let (client, mut plugin) = UnixStream::pair().unwrap();
        let plugin_task = tokio::spawn(async move {
            let mut hello = [0; 68];
            plugin.read_exact(&mut hello).await.unwrap();
            plugin.write_all(&[1]).await.unwrap();
        });
        assert!(
            Bridge::negotiate(client, "eDP-2", (1920, 1080), format())
                .await
                .is_err()
        );
        plugin_task.await.unwrap();
    }

    #[tokio::test]
    async fn explains_how_to_select_a_mirrored_display() {
        let (client, mut plugin) = UnixStream::pair().unwrap();
        let plugin_task = tokio::spawn(async move {
            let mut hello = [0; 68];
            plugin.read_exact(&mut hello).await.unwrap();
            plugin.write_all(&[3]).await.unwrap();
        });
        let result = Bridge::negotiate(client, "HDMI-A-1", (1920, 1080), format()).await;
        assert!(
            matches!(result, Err(error) if error.to_string().contains("source of the mirrored monitor"))
        );
        plugin_task.await.unwrap();
    }

    #[tokio::test]
    async fn rejects_missing_or_untrusted_output_names() {
        for name in ["", "../eDP-2", "eDP 2", &"x".repeat(64)] {
            let (client, mut plugin) = UnixStream::pair().unwrap();
            assert!(
                Bridge::negotiate(client, name, (1920, 1080), format())
                    .await
                    .is_err()
            );
            assert_eq!(plugin.read(&mut [0; 1]).await.unwrap(), 0);
        }
    }

    fn format() -> VideoFormat {
        VideoFormat {
            width: 1280,
            height: 720,
            fps: 30,
        }
    }
}
