use std::{
    env,
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::{Child, ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use rustix::{
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
    process::{Pid, PidfdFlags, pidfd_open},
};
use serde_json::{Value, json};

const MAX_BYTES: usize = 2048;
const DEADLINE: Duration = Duration::from_secs(2);
const WRITE_PROBE: Duration = Duration::from_millis(350);
const RETRY_INTERVAL: Duration = Duration::from_millis(40);
const HELPER_MEMORY: libc::rlim_t = 128 * 1024 * 1024;

pub(super) struct Clipboard {
    desktop: Desktop,
    owner: Option<Foreground>,
}

enum Desktop {
    X11(String),
    Wayland,
}

impl Clipboard {
    pub(super) fn new(x11_display: Option<&str>) -> Result<Self> {
        let desktop = if let Some(display) = x11_display {
            Desktop::x11(display)?
        } else if env::var_os("WAYLAND_DISPLAY").is_some_and(|display| !display.is_empty()) {
            Desktop::Wayland
        } else {
            Desktop::x11(
                &env::var("DISPLAY").context("No graphical clipboard session configured")?,
            )?
        };
        Ok(Self {
            desktop,
            owner: None,
        })
    }

    pub(super) fn handle(&mut self, op: &str, request: &Value) -> Result<Value> {
        if let Some(owner) = &mut self.owner
            && owner.0.try_wait()?.is_some()
        {
            self.owner = None;
        }
        match op {
            "clipboard_read" => Ok(json!({
                "text": self.desktop.read(Instant::now() + DEADLINE)?,
            })),
            "clipboard_write" => {
                let text = request["text"].as_str().context("Missing clipboard text")?;
                ensure!(text.len() <= MAX_BYTES, "Clipboard text exceeds 2 KiB");
                self.write(text)?;
                Ok(json!({}))
            }
            _ => bail!("Unknown clipboard operation"),
        }
    }

    fn write(&mut self, text: &str) -> Result<()> {
        let deadline = Instant::now() + DEADLINE;
        let mut next = self.desktop.launch(true)?;
        {
            let mut input = next
                .0
                .stdin
                .take()
                .context("Clipboard helper has no input")?;
            // One bounded write fits into an empty Linux pipe, regardless of reader progress.
            input
                .write_all(text.as_bytes())
                .context("Send clipboard text")?;
        }
        loop {
            ensure!(
                next.0.try_wait()?.is_none(),
                "The clipboard session rejected the write"
            );
            ensure!(
                Instant::now() < deadline,
                "The clipboard session did not accept text in time"
            );
            let probe_deadline = deadline.min(Instant::now() + WRITE_PROBE);
            if self
                .desktop
                .read(probe_deadline)
                .is_ok_and(|value| value == text)
            {
                ensure!(
                    next.0.try_wait()?.is_none(),
                    "The clipboard session stopped owning the text"
                );
                self.owner = Some(next);
                return Ok(());
            }
            thread::park_timeout(
                RETRY_INTERVAL.min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }
}

impl Desktop {
    fn x11(display: &str) -> Result<Self> {
        crate::x11::validate_display(display)?;
        Ok(Self::X11(display.to_owned()))
    }

    fn launch(&self, write: bool) -> Result<Foreground> {
        let tool = match (self, write) {
            (Self::X11(_), _) => "xclip",
            (Self::Wayland, false) => "wl-paste",
            (Self::Wayland, true) => "wl-copy",
        };
        let mut command = Command::new(tool);
        match (self, write) {
            (Self::X11(display), write) => {
                command.args([
                    "-display",
                    display,
                    "-selection",
                    "clipboard",
                    "-target",
                    "UTF8_STRING",
                ]);
                if write {
                    command.args(["-in", "-quiet"]);
                } else {
                    command.arg("-out");
                }
            }
            (Self::Wayland, false) => {
                command.args(["--no-newline", "--type", "text"]);
            }
            (Self::Wayland, true) => {
                command.args(["--foreground", "--type", "text/plain;charset=utf-8"]);
            }
        }
        command
            .stderr(Stdio::null())
            .stdin(if write { Stdio::piped() } else { Stdio::null() })
            .stdout(if write { Stdio::null() } else { Stdio::piped() });
        // The pre-exec hook caps allocation in helpers that buffer a full X11 selection.
        unsafe {
            command.pre_exec(|| {
                let mut limit = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                if libc::getrlimit(libc::RLIMIT_AS, &mut limit) < 0 {
                    return Err(io::Error::last_os_error());
                }
                limit.rlim_cur = limit.rlim_cur.min(HELPER_MEMORY);
                limit.rlim_max = limit.rlim_max.min(HELPER_MEMORY);
                if libc::setrlimit(libc::RLIMIT_AS, &limit) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        command
            .spawn()
            .map(Foreground)
            .with_context(|| format!("Clipboard helper {tool} could not start"))
    }

    fn read(&self, deadline: Instant) -> Result<String> {
        let mut child = self.launch(false)?;
        let output = child
            .0
            .stdout
            .take()
            .context("Clipboard helper has no output")?;
        read_text(&mut child.0, output, deadline)
    }
}

fn read_text(child: &mut Child, mut output: ChildStdout, deadline: Instant) -> Result<String> {
    fcntl_setfl(&output, fcntl_getfl(&output)? | OFlags::NONBLOCK)?;
    let pidfd = pidfd_open(Pid::from_child(child), PidfdFlags::empty())
        .context("Clipboard helper supervision requires Linux pidfds")?;
    let mut text = Vec::new();
    let mut buffer = [0; MAX_BYTES + 1];
    let mut poll_fds = [
        libc::pollfd {
            fd: output.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: pidfd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    loop {
        let milliseconds = deadline
            .saturating_duration_since(Instant::now())
            .as_millis();
        ensure!(
            milliseconds != 0,
            "The clipboard session did not respond in time"
        );
        // Both descriptors are owned and remain valid throughout this poll call.
        let result = unsafe {
            libc::poll(
                poll_fds.as_mut_ptr(),
                poll_fds.len() as libc::nfds_t,
                milliseconds as i32,
            )
        };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error).context("Wait for clipboard data");
        }
        if poll_fds[0].revents != 0 {
            let limit = buffer.len() - text.len();
            match output.read(&mut buffer[..limit]) {
                Ok(0) => poll_fds[0].fd = -1,
                Ok(bytes) => {
                    text.extend_from_slice(&buffer[..bytes]);
                    ensure!(text.len() <= MAX_BYTES, "Clipboard text exceeds 2 KiB");
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) => {}
                Err(error) => return Err(error).context("Read clipboard data"),
            }
        }
        if poll_fds[0].fd == -1
            && let Some(status) = child.try_wait()?
        {
            ensure!(
                status.success(),
                "No UTF-8 clipboard text is available in this session"
            );
            return String::from_utf8(text).context("Clipboard data is not UTF-8");
        }
    }
}

struct Foreground(Child);

impl Drop for Foreground {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_rejects_oversized_input_before_starting_a_helper() -> Result<()> {
        let mut clipboard = Clipboard::new(Some(":65320"))?;
        let error = clipboard
            .handle("clipboard_write", &json!({"text":"é".repeat(1025)}))
            .unwrap_err();
        assert!(error.to_string().contains("2 KiB"));
        Ok(())
    }

    #[test]
    fn clipboard_stops_waiting_for_a_blocked_helper() -> Result<()> {
        let mut helper = Foreground(
            Command::new("sleep")
                .arg("20")
                .stdout(Stdio::piped())
                .spawn()?,
        );
        let output = helper.0.stdout.take().unwrap();
        let error = read_text(
            &mut helper.0,
            output,
            Instant::now() + Duration::from_millis(80),
        )
        .unwrap_err();
        assert!(error.to_string().contains("respond in time"));
        let pid = helper.0.id();
        drop(helper);
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
        Ok(())
    }

    #[test]
    #[ignore = "requires an isolated Xvfb selection and xclip on PATH"]
    fn clipboard_isolated_x11_exchange() -> Result<()> {
        let display = env::var("ZDESK_TEST_CLIPBOARD_XVFB")
            .context("Set ZDESK_TEST_CLIPBOARD_XVFB to a fixture display")?;
        fixture_exchange(Clipboard::new(Some(&display))?)
    }

    #[test]
    #[ignore = "requires an isolated Wayland compositor and wl-clipboard on PATH"]
    fn clipboard_isolated_wayland_exchange() -> Result<()> {
        let socket = env::var("ZDESK_TEST_CLIPBOARD_WAYLAND_SOCKET")
            .context("Set ZDESK_TEST_CLIPBOARD_WAYLAND_SOCKET to the fixture socket")?;
        ensure!(
            env::var("WAYLAND_DISPLAY")? == socket,
            "Wayland fixture socket mismatch"
        );
        fixture_exchange(Clipboard::new(None)?)
    }

    fn fixture_exchange(mut clipboard: Clipboard) -> Result<()> {
        let text = "-- ZDesk fixture β\n";
        clipboard.handle("clipboard_write", &json!({"text":text}))?;
        assert_eq!(
            clipboard.handle("clipboard_read", &json!({}))?,
            json!({"text":text})
        );
        let first = clipboard.owner.as_ref().unwrap().0.id();
        clipboard.handle("clipboard_write", &json!({"text":""}))?;
        assert_eq!(
            clipboard.handle("clipboard_read", &json!({}))?,
            json!({"text":""})
        );
        let next = clipboard.owner.as_ref().unwrap().0.id();
        assert_ne!(first, next);
        drop(clipboard);
        assert!(!std::path::Path::new(&format!("/proc/{next}")).exists());
        Ok(())
    }
}
