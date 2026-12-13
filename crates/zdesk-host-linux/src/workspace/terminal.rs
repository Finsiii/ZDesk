use std::{
    env,
    fmt::Write as _,
    fs::{self, File},
    io::{self, Read, Write},
    num::NonZeroU16,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use anyhow::{Context, Result, bail, ensure};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
    process::{
        Pid, PidfdFlags, Signal, WaitId, WaitIdOptions, geteuid, getpid, pidfd_open,
        pidfd_send_signal, waitid,
    },
    pty::{OpenptFlags, grantpt, ioctl_tiocgptpeer, openpt, unlockpt},
    termios::{Winsize, tcsetwinsize},
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::unix::AsyncFd;

const MAX_INPUT: usize = 2048;
const MAX_PENDING_INPUT: usize = 4096;
const OUTPUT_PER_READ: usize = 32 * 1024;
const MAX_VIEW_BYTES: usize = 6 * 1024;
const MAX_ROWS: u64 = 80;
const MAX_COLS: u64 = 180;
const MAX_STYLED_RUNS: usize = 320;
const MAX_STYLED_RESPONSE: usize = 15 * 1024;
const MAX_HISTORY_BYTES: usize = 8 * 1024;
const MAX_HISTORY_PAGE_ROWS: usize = 64;
const SCROLLBACK_ROWS: usize = 400;
const SHELLS: [&str; 3] = ["zsh", "bash", "sh"];
const SYSTEM_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

#[derive(Default)]
pub(super) struct Terminal(Option<Pty>);

#[derive(Default)]
struct History {
    discarded: u64,
    epoch: u64,
    responses: Vec<u8>,
}

impl vt100::Callbacks for History {
    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, alternate: bool) {
        if !alternate {
            self.discarded += 1;
        }
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        prefix: Option<u8>,
        intermediate: Option<u8>,
        params: &[&[u16]],
        command: char,
    ) {
        if intermediate.is_some() || self.responses.len() > MAX_INPUT - 32 {
            return;
        }
        match (prefix, params, command) {
            (None, [[5]], 'n') => self.responses.extend_from_slice(b"\x1b[0n"),
            (None | Some(b'?'), [[6]], 'n') => {
                let mut reply = String::new();
                let (row, column) = screen.cursor_position();
                let column = column.saturating_add(1).min(screen.size().1.get());
                let prefix = if prefix.is_some() { "?" } else { "" };
                let _ = write!(reply, "\x1b[{prefix}{};{column}R", row + 1);
                self.responses.extend_from_slice(reply.as_bytes());
            }
            (None, [] | [[0]], 'c') => self.responses.extend_from_slice(b"\x1b[?1;2c"),
            _ => {}
        }
    }
}

type Parser = vt100::Parser<History>;

impl Terminal {
    pub(super) async fn read_ready(&mut self) -> Result<()> {
        let Some(pty) = &mut self.0 else {
            return std::future::pending().await;
        };
        if pty.output_closed {
            return std::future::pending().await;
        }
        let mut ready = pty.master.readable_mut().await?;
        if let Ok(result) = ready.try_io(|master| {
            Self::read_output(
                master.get_mut(),
                &mut pty.parser,
                &mut pty.revision,
                &mut pty.output_closed,
            )
        }) {
            result.context("Read terminal output")?;
        }
        Ok(())
    }

    fn read_output(
        master: &mut File,
        parser: &mut Parser,
        revision: &mut u64,
        closed: &mut bool,
    ) -> io::Result<()> {
        flush_pty(master, &mut parser.callbacks_mut().responses)?;
        let mut bytes_read = 0;
        let mut buffer = [0; 4096];
        while bytes_read < OUTPUT_PER_READ {
            match master.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    let history = parser.screen().scrollback_len();
                    let alternate = parser.screen().alternate_screen();
                    parser.process(&buffer[..count]);
                    flush_pty(master, &mut parser.callbacks_mut().responses)?;
                    if !alternate
                        && !parser.screen().alternate_screen()
                        && parser.screen().scrollback_len() < history
                    {
                        parser.callbacks_mut().epoch += 1;
                    }
                    *revision += 1;
                    bytes_read += count;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.raw_os_error() == Some(libc::EIO) => break,
                Err(error) => return Err(error),
            }
        }
        *closed = bytes_read < OUTPUT_PER_READ;
        Ok(())
    }

    pub(super) fn handle(&mut self, op: &str, request: &Value) -> Result<Value> {
        match op {
            "terminal_open" => {
                ensure!(self.0.is_none(), "The terminal is already open");
                let profiles = ShellProfiles::detect();
                let requested = match request.get("shell") {
                    Some(value) => value.as_str().context("Invalid shell profile")?,
                    None => "default",
                };
                let (shell, path) = profiles.select(requested)?;
                self.0 = Some(Pty::open(Dimensions::parse(request)?, shell, path)?);
            }
            "terminal_resize" => {
                self.require_open()?.resize(Dimensions::parse(request)?)?;
            }
            "terminal_send" => {
                let text = request["text"].as_str().context("Missing terminal input")?;
                self.require_open()?.enqueue(text)?;
            }
            "terminal_close" => drop(self.0.take()),
            "terminal_poll" | "terminal_history" => {}
            _ => bail!("Unknown terminal operation"),
        }
        let Some(pty) = &mut self.0 else {
            let profiles = ShellProfiles::detect();
            let default_shell = profiles.default();
            let available: Vec<_> = profiles.programs.iter().map(|(name, _)| *name).collect();
            return Ok(json!({
                "view":"", "active":false, "truncated":false,
                "profiles":available, "default_shell":default_shell
            }));
        };
        if op == "terminal_send" && request["input_only"].as_bool().unwrap_or(false) {
            pty.flush_input()?;
            if pty.active()? {
                return Ok(json!({"active": true, "unchanged": true}));
            }
            drop(self.0.take());
            return Ok(json!({"active": false}));
        }
        pty.update(op)?;
        let active = pty.active()?;
        if op == "terminal_history" {
            let page = pty.history_page(request["before"].as_u64(), active);
            if !active {
                drop(self.0.take());
            }
            return Ok(page);
        }
        let scrollback = request["scrollback"]
            .as_u64()
            .unwrap_or(0)
            .min(SCROLLBACK_ROWS as u64) as usize;
        let current = pty.parser.screen().scrollback();
        let scrollback = if op == "terminal_poll" && scrollback > 0 && current > 0 {
            request["scrollback_delta"]
                .as_i64()
                .map_or(scrollback, |delta| {
                    let bound = SCROLLBACK_ROWS as i64;
                    current.saturating_add_signed(delta.clamp(-bound, bound) as isize)
                })
        } else {
            scrollback
        };
        let scrollback = scrollback.min(pty.parser.screen().scrollback_len());
        let revision = request["revision"].as_u64();
        let snapshot = if active
            && matches!(op, "terminal_poll" | "terminal_send")
            && current == scrollback
            && revision == Some(pty.revision)
        {
            json!({"active": true, "unchanged": true})
        } else {
            pty.snapshot(
                active,
                scrollback,
                request["styled_only"].as_bool().unwrap_or(false),
            )
        };
        if !active {
            drop(self.0.take());
        }
        Ok(snapshot)
    }

    fn require_open(&mut self) -> Result<&mut Pty> {
        self.0.as_mut().context("Open the terminal first")
    }
}

struct ShellProfiles {
    programs: Vec<(&'static str, PathBuf)>,
}

impl ShellProfiles {
    fn detect() -> Self {
        let login = login_shell();
        let preference = env::var_os("SHELL").map(PathBuf::from).or(login);
        let installed = fs::read_to_string("/etc/shells").unwrap_or_default();
        let mut programs = Vec::with_capacity(SHELLS.len());
        for name in SHELLS {
            let program = preference
                .as_ref()
                .filter(|path| {
                    path.file_name().is_some_and(|base| base == name)
                        && installed
                            .lines()
                            .any(|entry| Path::new(entry.trim()) == path.as_path())
                        && executable(path)
                })
                .cloned()
                .or_else(|| {
                    SYSTEM_PATH
                        .split(':')
                        .map(|dir| Path::new(dir).join(name))
                        .find(|path| executable(path))
                });
            if let Some(program) = program {
                programs.push((name, program));
            }
        }
        Self { programs }
    }

    fn default(&self) -> Option<&'static str> {
        self.programs.first().map(|(name, _)| *name)
    }

    fn select(&self, requested: &str) -> Result<(&'static str, &Path)> {
        let name = if requested == "default" {
            self.default()
                .context("No supported shell is installed on the host")?
        } else {
            requested
        };
        self.programs
            .iter()
            .find(|(id, _)| *id == name)
            .map(|(id, path)| (*id, path.as_path()))
            .context("The requested shell is unavailable on this host")
    }
}

fn login_shell() -> Option<PathBuf> {
    let passwd = fs::read_to_string("/etc/passwd").ok()?;
    let uid = geteuid().as_raw();
    passwd.lines().find_map(|line| {
        let columns: Vec<_> = line.splitn(7, ':').collect();
        (columns.len() == 7 && columns[2].parse::<u32>().ok() == Some(uid))
            .then(|| PathBuf::from(columns[6]))
    })
}

fn executable(path: &Path) -> bool {
    path.is_absolute()
        && path
            .metadata()
            .is_ok_and(|entry| entry.is_file() && entry.permissions().mode() & 0o111 != 0)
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
    master: AsyncFd<File>,
    child: Child,
    parser: Parser,
    revision: u64,
    output_closed: bool,
    input: Vec<u8>,
    shell: &'static str,
}

impl Pty {
    fn open(size: Dimensions, shell: &'static str, program: &Path) -> Result<Self> {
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
        // This owns a nonblocking descriptor with exclusive reactor registration.
        let master = unsafe { AsyncFd::register(File::from(master)) }
            .context("Register the terminal descriptor")?;

        let mut command = Command::new(program);
        command
            .arg("-i")
            .env_clear()
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env("SHELL", program)
            .env(
                "LANG",
                env::var_os("LANG").unwrap_or_else(|| "C.UTF-8".into()),
            )
            .env("PATH", SYSTEM_PATH)
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        if let Some(home) = env::var_os("HOME") {
            command.env("HOME", &home).current_dir(home);
        }
        for key in ["USER", "LOGNAME", "XDG_CONFIG_HOME", "XDG_DATA_HOME"] {
            if let Some(value) = env::var_os(key) {
                command.env(key, value);
            }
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
            master,
            child,
            parser: Parser::new_with_callbacks(
                size.rows,
                size.cols,
                SCROLLBACK_ROWS,
                History::default(),
            ),
            revision: 0,
            output_closed: false,
            input: Vec::new(),
            shell,
        })
    }

    fn resize(&mut self, size: Dimensions) -> Result<()> {
        tcsetwinsize(self.master.get_ref(), size.winsize())?;
        if self.parser.screen().size().1 != size.cols {
            self.parser.callbacks_mut().epoch += 1;
        }
        self.parser.set_size(size.rows, size.cols);
        self.revision += 1;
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

    fn update(&mut self, operation: &str) -> Result<()> {
        if self.output_closed {
            return Ok(());
        }
        let written = self.flush_input()?;
        let read_window = match operation {
            "terminal_open" => Some(80_000_000),
            "terminal_send" if written > 0 => Some(8_000_000),
            _ => None,
        };
        if let Some(tv_nsec) = read_window {
            let wait = Timespec { tv_sec: 0, tv_nsec };
            let mut ready = [PollFd::new(self.master.get_ref(), PollFlags::IN)];
            match poll(&mut ready, Some(&wait)) {
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                Err(error) => return Err(error).context("Wait for terminal output"),
            }
        }
        match Terminal::read_output(
            self.master.get_mut(),
            &mut self.parser,
            &mut self.revision,
            &mut self.output_closed,
        ) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
            result => result.context("Read terminal output"),
        }
    }

    fn flush_input(&mut self) -> Result<usize> {
        let responses = &mut self.parser.callbacks_mut().responses;
        flush_pty(self.master.get_mut(), responses).context("Write terminal response")?;
        if !responses.is_empty() {
            return Ok(0);
        }
        flush_pty(self.master.get_mut(), &mut self.input).context("Write terminal input")
    }

    fn snapshot(&mut self, active: bool, scrollback: usize, styled_only: bool) -> Value {
        if self.parser.screen().scrollback() != scrollback {
            self.parser.screen_mut().set_scrollback(scrollback);
        }
        // vt100 advances a nonzero offset as output arrives, keeping the visible history anchored.
        let screen = self.parser.screen();
        let mut reply = json!({
            "active": active, "truncated": false,
            "shell": self.shell, "scrollback": screen.scrollback(), "revision": self.revision,
            "scrollback_rows": screen.scrollback_len(), "alternate_screen": screen.alternate_screen(),
            "application_cursor": screen.application_cursor(),
            "mouse_sgr": screen.mouse_protocol_mode() != vt100::MouseProtocolMode::None
                && screen.mouse_protocol_encoding() == vt100::MouseProtocolEncoding::Sgr,
        });
        let (start, end) = self.history_bounds();
        reply["history_start"] = json!(start);
        reply["history_end"] = json!(end);
        reply["history_epoch"] = json!(self.parser.callbacks().epoch);
        if !styled_only {
            append_plain_view(&mut reply, screen);
        }
        if let Some(screen) = styled_screen(screen) {
            reply["screen"] = json!(screen);
            if serde_json::to_vec(&reply).is_ok_and(|bytes| bytes.len() > MAX_STYLED_RESPONSE)
                && let Some(fields) = reply.as_object_mut()
            {
                fields.remove("screen");
            }
        }
        if styled_only && reply.get("screen").is_none() {
            let mut view = String::new();
            let mut first_row = 0usize;
            for row in screen.rows(0, screen.size().1.get()) {
                view.push_str(&row);
                view.push('\n');
                while view.len() > MAX_VIEW_BYTES {
                    let Some(end) = view.find('\n') else { break };
                    view.drain(..=end);
                    first_row += 1;
                }
            }
            reply["view"] = json!(view.trim_end_matches('\n'));
            reply["view_first_row"] = json!(first_row);
            reply["truncated"] = json!(first_row != 0);
        }
        reply
    }

    fn history_bounds(&self) -> (u64, u64) {
        let start = self.parser.callbacks().discarded;
        (start, start + self.parser.screen().scrollback_len() as u64)
    }

    fn history_page(&mut self, before: Option<u64>, active: bool) -> Value {
        let (start, end) = self.history_bounds();
        let mut cursor = before.unwrap_or(end).clamp(start, end);
        let previous = self.parser.screen().scrollback();
        let (height, width) = self.parser.screen().size();
        let mut rows = Vec::new();
        let mut bytes = 0;
        'page: while cursor > start && rows.len() < MAX_HISTORY_PAGE_ROWS {
            let count = (cursor - start)
                .min(u64::from(height.get()))
                .min((MAX_HISTORY_PAGE_ROWS - rows.len()) as u64);
            let offset = (end - (cursor - count)) as usize;
            self.parser.screen_mut().set_scrollback(offset);
            let screen = self.parser.screen();
            for row in (0..count as u16).rev() {
                let cell_runs = styled_row(screen, row, width.get(), &mut 0, &mut 0);
                let mut line = cell_runs.map_or(Value::Null, |runs| json!(runs));
                let mut encoded = line.to_string().len() + 1;
                if line.is_null() || encoded > MAX_HISTORY_BYTES {
                    let text = screen
                        .rows(0, width.get())
                        .nth(row as usize)
                        .unwrap_or_default();
                    line = json!(
                        &text[..text.floor_char_boundary(text.len().min(MAX_VIEW_BYTES / 2))]
                    );
                    encoded = line.to_string().len() + 1;
                }
                if bytes + encoded > MAX_HISTORY_BYTES {
                    break 'page;
                }
                rows.push(line);
                bytes += encoded;
                cursor -= 1;
            }
        }
        self.parser.screen_mut().set_scrollback(previous);
        rows.reverse();
        json!({
            "active": active, "history_start": start, "history_end": end,
            "history_epoch": self.parser.callbacks().epoch, "first": cursor, "lines": rows,
        })
    }
}

fn flush_pty(master: &mut File, bytes: &mut Vec<u8>) -> io::Result<usize> {
    if bytes.is_empty() {
        return Ok(0);
    }
    match master.write(bytes) {
        Ok(written) => {
            bytes.drain(..written);
            Ok(written)
        }
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) || error.raw_os_error() == Some(libc::EIO) =>
        {
            Ok(0)
        }
        Err(error) => Err(error),
    }
}

fn append_plain_view(reply: &mut Value, screen: &vt100::Screen) {
    let view = screen.contents();
    let truncated = view.len() > MAX_VIEW_BYTES;
    let view = if truncated {
        let tail = &view[view.ceil_char_boundary(view.len() - MAX_VIEW_BYTES)..];
        tail.split_once('\n')
            .map_or(tail, |(_, full_lines)| full_lines)
    } else {
        &view
    };
    reply["view"] = json!(view);
    reply["truncated"] = json!(truncated);
}

#[derive(Serialize)]
struct StyledScreen {
    rows: u16,
    cols: u16,
    cursor: Option<(u16, u16)>,
    application_cursor: bool,
    lines: Vec<Vec<StyledRun>>,
}

#[derive(Serialize)]
struct StyledRun(u16, String, Option<u32>, Option<u32>, u8, u16);

fn styled_screen(screen: &vt100::Screen) -> Option<StyledScreen> {
    let (rows, cols) = screen.size();
    let rows = rows.get();
    let cols = cols.get();
    let mut count = 0;
    let mut text_bytes = 0;
    let mut lines = Vec::with_capacity(rows.into());
    for row in 0..rows {
        lines.push(styled_row(screen, row, cols, &mut count, &mut text_bytes)?);
    }
    Some(StyledScreen {
        rows,
        cols,
        cursor: (screen.scrollback() == 0 && !screen.hide_cursor())
            .then(|| screen.cursor_position()),
        application_cursor: screen.application_cursor(),
        lines,
    })
}

fn styled_row(
    screen: &vt100::Screen,
    row: u16,
    cols: u16,
    count: &mut usize,
    text_bytes: &mut usize,
) -> Option<Vec<StyledRun>> {
    let mut line: Vec<StyledRun> = Vec::new();
    for col in 0..cols {
        let cell = screen.cell(row, col)?;
        if cell.is_wide_continuation() {
            continue;
        }
        let fg = rgb(cell.fgcolor());
        let bg = rgb(cell.bgcolor());
        let flags = u8::from(cell.bold())
            | u8::from(cell.italic()) << 1
            | u8::from(cell.underline()) << 2
            | u8::from(cell.inverse()) << 3
            | u8::from(cell.dim()) << 4;
        if !cell.has_contents() && bg.is_none() && flags & 8 == 0 {
            continue;
        }
        let text = if cell.has_contents() {
            cell.contents()
        } else {
            " "
        };
        *text_bytes += text.len();
        if *text_bytes > MAX_VIEW_BYTES {
            return None;
        }
        let width = if cell.is_wide() { 2 } else { 1 };
        if let Some(run) = line.last_mut()
            && run.0 + run.5 == col
            && (run.2, run.3, run.4) == (fg, bg, flags)
            && width == 1
        {
            run.1.push_str(text);
            run.5 += width;
        } else {
            *count += 1;
            if *count > MAX_STYLED_RUNS {
                return None;
            }
            line.push(StyledRun(col, text.into(), fg, bg, flags, width));
        }
    }
    Some(line)
}

fn rgb(color: vt100::Color) -> Option<u32> {
    const PALETTE: [u32; 16] = [
        0x101219, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xd7dce2, 0x747b8c,
        0xff8591, 0xb8e38f, 0xffdb99, 0x86c6ff, 0xe59aff, 0x79d9e3, 0xffffff,
    ];
    let pack = |r: u8, g: u8, b: u8| (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
    match color {
        vt100::Color::Default => None,
        vt100::Color::Rgb(r, g, b) => Some(pack(r, g, b)),
        vt100::Color::Idx(index @ 0..=15) => Some(PALETTE[usize::from(index)]),
        vt100::Color::Idx(index @ 16..=231) => {
            let code = index - 16;
            let component = |channel| if channel == 0 { 0 } else { channel * 40 + 55 };
            Some(pack(
                component(code / 36),
                component(code / 6 % 6),
                component(code % 6),
            ))
        }
        vt100::Color::Idx(index) => {
            let gray = 8 + (index - 232) * 10;
            Some(pack(gray, gray, gray))
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn terminal_drains_a_large_redraw_without_client_polling() -> Result<()> {
        if geteuid().is_root() {
            return Ok(());
        }
        let mut terminal = Terminal::default();
        terminal.handle("terminal_open", &json!({"rows":24,"cols":80,"shell":"sh"}))?;
        terminal.handle(
            "terminal_send",
            &json!({"text":"yes redraw | head -c 262144; printf '\\nterminal%scomplete\\n' -; exit\n"}),
        )?;
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while terminal.0.as_ref().is_some_and(|pty| !pty.output_closed) {
                terminal.read_ready().await?;
                tokio::task::yield_now().await;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        let report = terminal.handle("terminal_poll", &json!({}))?;
        assert!(
            report["view"]
                .as_str()
                .unwrap()
                .contains("terminal-complete")
        );
        Ok(())
    }

    #[test]
    fn terminal_poll_offers_a_default_shell_before_opening() -> Result<()> {
        let reply = Terminal::default().handle("terminal_poll", &json!({"styled":true}))?;
        assert_eq!(reply["active"], false);
        assert!(
            reply["profiles"]
                .as_array()
                .unwrap()
                .contains(&reply["default_shell"])
        );
        assert!(
            !reply["profiles"]
                .as_array()
                .unwrap()
                .contains(&json!("fish"))
        );
        Ok(())
    }

    #[test]
    fn default_terminal_falls_back_to_the_first_installed_shell() -> Result<()> {
        for installed in [&SHELLS[..], &SHELLS[1..], &SHELLS[2..]] {
            let profiles = ShellProfiles {
                programs: installed
                    .iter()
                    .map(|name| (*name, Path::new("/bin").join(name)))
                    .collect(),
            };
            assert_eq!(profiles.select("default")?.0, installed[0]);
            assert!(profiles.select("fish").is_err());
        }
        Ok(())
    }
}
