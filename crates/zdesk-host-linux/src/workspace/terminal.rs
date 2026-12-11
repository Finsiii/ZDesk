use std::{
    env,
    fs::{self, File},
    io::{self, Read, Write},
    num::NonZeroU16,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
};

use anyhow::{Context, Result, bail, ensure};
use rustix::{
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
    process::{
        Pid, PidfdFlags, Signal, WaitId, WaitIdOptions, geteuid, getpid, pidfd_open,
        pidfd_send_signal, waitid,
    },
    pty::{OpenptFlags, grantpt, ioctl_tiocgptpeer, openpt, unlockpt},
    termios::{Winsize, tcsetwinsize},
};
use serde_json::{Value, json};

const MAX_INPUT: usize = 2048;
const MAX_PENDING_INPUT: usize = 4096;
const OUTPUT_PER_POLL: usize = 32 * 1024;
const MAX_VIEW_BYTES: usize = 6 * 1024;
const MAX_ROWS: u64 = 80;
const MAX_COLS: u64 = 180;

#[derive(Default)]
pub(super) struct Terminal(Option<Pty>);

impl Terminal {
    pub(super) fn handle(&mut self, op: &str, request: &Value) -> Result<Value> {
        match op {
            "terminal_open" => {
                ensure!(self.0.is_none(), "The terminal is already open");
                self.0 = Some(Pty::open(Dimensions::parse(request)?)?);
            }
            "terminal_resize" => {
                self.require_open()?.resize(Dimensions::parse(request)?)?;
            }
            "terminal_send" => {
                let text = request["text"].as_str().context("Missing terminal input")?;
                self.require_open()?.enqueue(text)?;
            }
            "terminal_close" => drop(self.0.take()),
            "terminal_poll" => {}
            _ => bail!("Unknown terminal operation"),
        }
        let Some(pty) = &mut self.0 else {
            return Ok(json!({"view":"", "active":false, "truncated":false}));
        };
        pty.update()?;
        let active = pty.active()?;
        let snapshot = pty.snapshot(active);
        if !active {
            drop(self.0.take());
        }
        Ok(snapshot)
    }

    fn require_open(&mut self) -> Result<&mut Pty> {
        self.0.as_mut().context("Open the terminal first")
    }
}

struct Dimensions {
    rows: NonZeroU16,
    cols: NonZeroU16,
}

impl Dimensions {
    fn parse(request: &Value) -> Result<Self> {
        let rows = request["rows"].as_u64().context("Missing terminal rows")?;
        let cols = request["cols"]
            .as_u64()
            .context("Missing terminal columns")?;
        ensure!(
            (1..=MAX_ROWS).contains(&rows) && (1..=MAX_COLS).contains(&cols),
            "Invalid terminal dimensions"
        );
        Ok(Self {
            rows: NonZeroU16::new(rows as u16).context("Invalid terminal rows")?,
            cols: NonZeroU16::new(cols as u16).context("Invalid terminal columns")?,
        })
    }

    fn winsize(&self) -> Winsize {
        Winsize {
            ws_row: self.rows.get(),
            ws_col: self.cols.get(),
            ws_xpixel: 0,
            ws_ypixel: 0,
        }
    }
}

struct Pty {
    master: File,
    child: Child,
    parser: vt100::Parser,
    input: Vec<u8>,
}

impl Pty {
    fn open(size: Dimensions) -> Result<Self> {
        ensure!(
            !geteuid().is_root(),
            "Workspace shells require a regular Linux user"
        );
        pidfd_open(getpid(), PidfdFlags::empty())
            .context("Workspace shells require Linux pidfds")?;
        let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
        let master = openpt(flags).context("Open a pseudoterminal")?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let slave = File::from(ioctl_tiocgptpeer(&master, flags)?);
        tcsetwinsize(&slave, size.winsize())?;
        fcntl_setfl(&master, fcntl_getfl(&master)? | OFlags::NONBLOCK)?;

        let mut command = Command::new("/bin/sh");
        command
            .arg("-i")
            .env_clear()
            .env("TERM", "xterm")
            .env(
                "LANG",
                env::var_os("LANG").unwrap_or_else(|| "C.UTF-8".into()),
            )
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        if let Some(home) = env::var_os("HOME") {
            command.env("HOME", &home).current_dir(home);
        }
        // After the fork, stdin is the open PTY slave. The hook invokes only child-safe syscalls.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn().context("Start the terminal shell")?;
        Ok(Self {
            master: master.into(),
            child,
            parser: vt100::Parser::new(size.rows, size.cols, 0),
            input: Vec::new(),
        })
    }

    fn resize(&mut self, size: Dimensions) -> Result<()> {
        tcsetwinsize(&self.master, size.winsize())?;
        self.parser.set_size(size.rows, size.cols);
        Ok(())
    }

    fn active(&self) -> Result<bool> {
        // Keep the session leader waitable until cleanup, so its PID cannot be reused.
        Ok(waitid(
            WaitId::Pid(Pid::from_child(&self.child)),
            WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
        )?
        .is_none())
    }

    fn enqueue(&mut self, text: &str) -> Result<()> {
        ensure!(text.len() <= MAX_INPUT, "Terminal input exceeds 2 KiB");
        ensure!(
            self.input.len() + text.len() <= MAX_PENDING_INPUT,
            "Terminal input is backed up"
        );
        self.input.extend_from_slice(text.as_bytes());
        Ok(())
    }

    fn update(&mut self) -> Result<()> {
        let mut bytes_read = 0;
        let mut buffer = [0; 4096];
        while bytes_read < OUTPUT_PER_POLL {
            match self.master.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(count) => {
                    self.parser.process(&buffer[..count]);
                    bytes_read += count;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.raw_os_error() == Some(libc::EIO) => return Ok(()),
                Err(error) => return Err(error).context("Read terminal output"),
            }
        }
        if !self.input.is_empty() {
            match self.master.write(&self.input) {
                Ok(written) => {
                    self.input.drain(..written);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) || error.raw_os_error() == Some(libc::EIO) => {}
                Err(error) => return Err(error).context("Write terminal input"),
            }
        }
        Ok(())
    }

    fn snapshot(&self, active: bool) -> Value {
        let view = self.parser.screen().contents();
        let truncated = view.len() > MAX_VIEW_BYTES;
        let view = if truncated {
            let tail = &view[view.ceil_char_boundary(view.len() - MAX_VIEW_BYTES)..];
            tail.split_once('\n')
                .map_or(tail, |(_, full_lines)| full_lines)
        } else {
            &view
        };
        json!({"view":view, "active":active, "truncated":truncated})
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let shell = Pid::from_child(&self.child);
        if let Err(error) = self.child.kill()
            && error.raw_os_error() != Some(libc::ESRCH)
        {
            tracing::warn!(%error, "Could not terminate workspace shell");
        }
        if let Err(error) = stop_attached_jobs(shell) {
            tracing::warn!(%error, "Could not scan for attached workspace jobs");
        }
        if let Err(error) = self.child.wait() {
            tracing::warn!(%error, "Could not reap workspace shell");
        }
    }
}

fn stop_attached_jobs(session: Pid) -> io::Result<()> {
    for entry in fs::read_dir("/proc")?.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|name| name.parse().ok())
            .and_then(Pid::from_raw)
        else {
            continue;
        };
        if pid == session || !belongs_to_session(pid, session) {
            continue;
        }
        if let Ok(fd) = pidfd_open(pid, PidfdFlags::empty())
            && belongs_to_session(pid, session)
            && let Err(error) = pidfd_send_signal(&fd, Signal::KILL)
            && error != rustix::io::Errno::SRCH
        {
            tracing::warn!(%error, "Could not terminate attached workspace job");
        }
    }
    Ok(())
}

fn belongs_to_session(pid: Pid, session: Pid) -> bool {
    // getsid takes a numeric PID. Session 0 is possible for kernel tasks.
    let observed = unsafe { libc::getsid(pid.as_raw_pid()) };
    observed == session.as_raw_pid()
}
