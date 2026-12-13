use std::{
    fs,
    os::unix::fs::symlink,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use serde_json::json;

#[path = "../src/workspace/files.rs"]
mod files;
#[path = "../src/workspace/terminal.rs"]
mod terminal;

const ABC_HASH: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "zdesk-workspace-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn file_request(
    files: &mut files::Files,
    op: &str,
    request: &serde_json::Value,
) -> Result<serde_json::Value> {
    files.handle(op, request, || Ok(()))
}

#[test]
fn revoked_upload_cannot_publish_at_the_commit_boundary() -> Result<()> {
    let root = TempDir::new()?;
    let mut files = files::Files::new(Arc::new(files::FileRoot::open(&root.0)?));
    file_request(
        &mut files,
        "upload_start",
        &json!({"path":"transfer","size":3,"sha256":ABC_HASH}),
    )?;
    file_request(
        &mut files,
        "upload_chunk",
        &json!({"offset":0,"data":"YWJj"}),
    )?;
    let checkpoints = AtomicUsize::new(0);
    let result = files.handle("upload_finish", &json!({}), || {
        anyhow::ensure!(checkpoints.fetch_add(1, Ordering::Relaxed) == 0, "revoked");
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(fs::read_dir(&root.0)?.count(), 0);
    Ok(())
}

#[test]
fn workspace_paths_reject_escape_symlinks_and_hard_links() -> Result<()> {
    let fixture = TempDir::new()?;
    let root = fixture.0.join("root");
    fs::create_dir(&root)?;
    fs::write(fixture.0.join("outside"), b"private")?;
    fs::write(root.join("inside"), b"abc")?;
    symlink(&fixture.0, root.join("dir-link"))?;
    symlink(fixture.0.join("outside"), root.join("file-link"))?;
    fs::hard_link(fixture.0.join("outside"), root.join("hard-link"))?;
    let opened = files::FileRoot::open(&root)?;
    assert_eq!(opened.scope()?, root.canonicalize()?);
    let mut files = files::Files::new(Arc::new(opened));

    let listing = file_request(&mut files, "list", &json!({"path":""}))?;
    let entries = listing["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["name"], "inside");
    assert_eq!(entries[0]["directory"], false);
    assert_eq!(entries[0]["size"], 3);
    assert!(entries[0]["modified_unix"].as_i64().is_some());
    assert_eq!(listing["omitted"], 3);
    for path in [
        "../outside",
        "/etc/passwd",
        "dir-link/outside",
        "file-link",
        "hard-link",
    ] {
        assert!(file_request(&mut files, "download_start", &json!({"path":path})).is_err());
    }
    assert!(file_request(&mut files, "mkdir", &json!({"path":"dir-link/created"})).is_err());
    assert!(!fixture.0.join("created").exists());
    assert!(file_request(&mut files, "delete", &json!({"path":"file-link"})).is_err());
    assert_eq!(fs::read(fixture.0.join("outside"))?, b"private");
    Ok(())
}

#[test]
fn workspace_upload_validates_integrity_and_never_overwrites() -> Result<()> {
    let root = TempDir::new()?;
    let new_files =
        || Ok::<_, anyhow::Error>(files::Files::new(Arc::new(files::FileRoot::open(&root.0)?)));
    let mut files = new_files()?;
    let start = json!({"path":"transfer","size":3,"sha256":ABC_HASH});
    let chunk = json!({"offset":0,"data":"YWJj"});
    file_request(&mut files, "upload_start", &start)?;
    file_request(
        &mut files,
        "upload_chunk",
        &json!({"offset":0,"data":"eHl6"}),
    )?;
    assert!(file_request(&mut files, "upload_finish", &json!({})).is_err());
    assert!(!root.0.join("transfer").exists());

    file_request(&mut files, "upload_start", &start)?;
    file_request(&mut files, "upload_chunk", &chunk)?;
    fs::write(root.0.join("transfer"), b"existing")?;
    assert!(file_request(&mut files, "upload_finish", &json!({})).is_err());
    assert_eq!(fs::read(root.0.join("transfer"))?, b"existing");
    fs::remove_file(root.0.join("transfer"))?;

    file_request(&mut files, "upload_start", &start)?;
    file_request(&mut files, "upload_chunk", &chunk)?;
    drop(files);
    assert_eq!(fs::read_dir(&root.0)?.count(), 0);

    let mut files = new_files()?;
    file_request(&mut files, "upload_start", &start)?;
    file_request(&mut files, "upload_chunk", &chunk)?;
    file_request(&mut files, "upload_finish", &json!({}))?;
    let metadata = file_request(&mut files, "download_start", &json!({"path":"transfer"}))?;
    assert_eq!(metadata, json!({"size":3,"sha256":ABC_HASH}));
    let output = file_request(&mut files, "download_chunk", &json!({"offset":0}))?;
    assert_eq!(output["data"], "YWJj");
    assert_eq!(output["done"], true);
    Ok(())
}

#[tokio::test]
async fn workspace_terminal_only_accepts_installed_shell_profiles() -> Result<()> {
    if rustix::process::geteuid().is_root() {
        return Ok(());
    }
    let mut terminal = terminal::Terminal::default();
    let closed = terminal.handle("terminal_poll", &json!({}))?;
    let profiles = closed["profiles"].as_array().unwrap();
    assert!(profiles.contains(&json!("sh")));
    assert!(profiles.contains(&closed["default_shell"]));
    assert!(
        terminal
            .handle(
                "terminal_open",
                &json!({"rows":24,"cols":80,"shell":"/bin/sh"})
            )
            .is_err()
    );
    let open = terminal.handle("terminal_open", &json!({"rows":24,"cols":80,"shell":"sh"}))?;
    assert_eq!(open["shell"], "sh");
    terminal.handle("terminal_close", &json!({}))?;
    Ok(())
}

#[tokio::test]
async fn workspace_terminal_handles_dimensions_unicode_and_control_input() -> Result<()> {
    if rustix::process::geteuid().is_root() {
        return Ok(());
    }
    let mut terminal = terminal::Terminal::default();
    terminal.handle("terminal_open", &json!({"rows":24,"cols":80,"shell":"sh"}))?;
    terminal.handle("terminal_resize", &json!({"rows":26,"cols":90}))?;
    terminal.handle("terminal_send", &json!({"text":"PS1='ZDeskReady> '\n"}))?;
    wait_for_prompt(&mut terminal, "set PS1")?;
    terminal.handle(
        "terminal_send",
        &json!({"text":"stty size; printf '\\033[31mZDesk %s\\033[0m\\n' '☃'\n"}),
    )?;
    wait_for_view(&mut terminal, "26 90")?;
    let colored = wait_for_view(&mut terminal, "ZDesk ☃")?;
    let screen = &colored["screen"];
    assert_eq!(screen["rows"], 26);
    assert_eq!(screen["cols"], 90);
    assert!(screen["cursor"].is_array());
    assert!(
        screen["lines"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|row| row.as_array().unwrap())
            .any(|run| {
                run[1] == "ZDesk ☃" && run[2].as_u64().is_some_and(|color| color > 0x800000)
            })
    );
    let compact = terminal.handle("terminal_poll", &json!({"styled_only": true}))?;
    assert!(compact["screen"].is_object());
    assert!(compact.get("view").is_none());
    assert!(serde_json::to_vec(&compact)?.len() < serde_json::to_vec(&colored)?.len());
    terminal.handle(
        "terminal_send",
        &json!({"text":"sh -c 'printf \"hold%s\\n\" ing; exec sleep 20'\n"}),
    )?;
    wait_for_view(&mut terminal, "holding")?;
    terminal.handle("terminal_send", &json!({"text":"\u{0003}"}))?;
    wait_for_prompt(&mut terminal, "after Ctrl+C")?;
    terminal.handle(
        "terminal_send",
        &json!({"text":"printf 'interrupt%sd\\n' e\n"}),
    )?;
    wait_for_view(&mut terminal, "interrupted")?;
    terminal.handle("terminal_close", &json!({}))?;
    assert_eq!(
        terminal.handle("terminal_poll", &json!({}))?["active"],
        false
    );
    Ok(())
}

fn wait_for_prompt(terminal: &mut terminal::Terminal, step: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let view = terminal.handle("terminal_poll", &json!({}))?;
        if view["view"]
            .as_str()
            .is_some_and(|text| text.trim_end().ends_with("ZDeskReady>"))
        {
            return Ok(());
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "terminal prompt did not return {step}: {view}"
        );
        thread::park_timeout(Duration::from_millis(10));
    }
}

#[tokio::test]
async fn workspace_terminal_close_stops_its_background_jobs() -> Result<()> {
    use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};

    if rustix::process::geteuid().is_root() {
        return Ok(());
    }
    let mut terminal = terminal::Terminal::default();
    terminal.handle("terminal_open", &json!({"rows":24,"cols":80,"shell":"sh"}))?;
    terminal.handle(
        "terminal_send",
        &json!({"text":"sleep 20 & printf '\\nZDESK_BG_%s_END\\n' \"$!\"\n"}),
    )?;
    let deadline = Instant::now() + Duration::from_secs(4);
    let pid = loop {
        let view = terminal.handle("terminal_poll", &json!({}))?;
        if let Some(pid) = view["view"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .find_map(|line| {
                let (_, value) = line.split_once("ZDESK_BG_")?;
                let (pid, _) = value.split_once("_END")?;
                pid.parse().ok()
            })
        {
            break pid;
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "No background job in the terminal view"
        );
        thread::park_timeout(Duration::from_millis(10));
    };
    let child = pidfd_open(Pid::from_raw(pid).unwrap(), PidfdFlags::empty())?;
    terminal.handle("terminal_close", &json!({}))?;
    let stop = Instant::now() + Duration::from_secs(2);
    let stat = format!("/proc/{pid}/stat");
    loop {
        if !fs::read_to_string(&stat).is_ok_and(|record| {
            record
                .rsplit_once(')')
                .is_some_and(|(_, state)| !state.starts_with(" Z "))
        }) {
            break;
        }
        if Instant::now() >= stop {
            let _ = pidfd_send_signal(&child, Signal::KILL);
            anyhow::bail!("PTY disconnect left the session's background job running");
        }
        thread::park_timeout(Duration::from_millis(10));
    }
    Ok(())
}

#[tokio::test]
async fn workspace_terminal_closes_before_the_interactive_prompt() -> Result<()> {
    if rustix::process::geteuid().is_root() {
        return Ok(());
    }
    let mut terminal = terminal::Terminal::default();
    for _ in 0..16 {
        terminal.handle("terminal_open", &json!({"rows":24,"cols":80,"shell":"sh"}))?;
        let reply = terminal.handle("terminal_close", &json!({}))?;
        assert_eq!(reply["active"], false);
    }
    Ok(())
}

#[tokio::test]
async fn workspace_terminal_keeps_history_anchored_while_output_arrives() -> Result<()> {
    if rustix::process::geteuid().is_root() {
        return Ok(());
    }
    let fixture = tempfile::tempdir()?;
    let ready = fixture.path().join("ready");
    let mut terminal = terminal::Terminal::default();
    terminal.handle("terminal_open", &json!({"rows":16,"cols":80,"shell":"sh"}))?;
    terminal.handle(
        "terminal_send",
        &json!({"text": format!(
            "seq -f 'line-%03.0f' 1 80; (while [ ! -f '{}' ]; do sleep 0.02; done; seq -f 'line-%03.0f' 81 110) &\n",
            ready.display()
        )}),
    )?;
    wait_for_view(&mut terminal, "line-080")?;
    let history = terminal.handle("terminal_poll", &json!({"scrollback":24}))?;
    assert!(
        history["view"]
            .as_str()
            .unwrap_or_default()
            .contains("line-050")
    );
    std::fs::write(&ready, [])?;

    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let view = terminal.handle(
            "terminal_poll",
            &json!({"scrollback":24,"scrollback_delta":0}),
        )?;
        assert_eq!(view["view"], history["view"]);
        if view["scrollback"].as_u64().unwrap_or_default() >= 54 {
            let live = terminal.handle(
                "terminal_poll",
                &json!({"scrollback":0,"revision":view["revision"]}),
            )?;
            assert_eq!(live["scrollback"], 0);
            assert!(
                live["view"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("line-110")
            );
            break;
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "background terminal output did not arrive"
        );
        thread::park_timeout(Duration::from_millis(10));
    }
    terminal.handle("terminal_poll", &json!({"scrollback":24}))?;
    terminal.handle(
        "terminal_send",
        &json!({"text":"echo input-after-history\n"}),
    )?;
    wait_for_view(&mut terminal, "input-after-history")?;
    Ok(())
}

#[tokio::test]
async fn workspace_terminal_pages_rolled_history_and_answers_cursor_queries() -> Result<()> {
    if rustix::process::geteuid().is_root() {
        return Ok(());
    }
    let mut terminal = terminal::Terminal::default();
    terminal.handle("terminal_open", &json!({"rows":16,"cols":80,"shell":"sh"}))?;
    terminal.handle(
        "terminal_send",
        &json!({"text":"seq -f 'old-row-%03.0f' 1 450\n", "input_only":true}),
    )?;
    let live = wait_for_view(&mut terminal, "old-row-450")?;
    assert!(live["history_start"].as_u64().unwrap_or_default() > 0);
    let end = live["history_end"].as_u64().unwrap();
    let recent = terminal.handle("terminal_history", &json!({"before":end}))?;
    let first = recent["first"].as_u64().unwrap();
    let rows = recent["lines"].as_array().unwrap();
    assert!(!rows.is_empty() && rows.len() <= 64);
    assert_eq!(first + rows.len() as u64, end);
    assert!(recent.to_string().contains("old-row-430"));
    let older = terminal.handle("terminal_history", &json!({"before":first}))?;
    assert_eq!(
        older["first"].as_u64().unwrap() + older["lines"].as_array().unwrap().len() as u64,
        first
    );

    let acknowledgement = terminal.handle(
        "terminal_send",
        &json!({"input_only":true,"text":
            "old=$(stty -g); stty -echo -icanon; printf '\\033[3;7H\\033[6n'; value=$(od -An -N6 -tx1); stty \"$old\"; printf '\\nquery-result:%s\\n' \"$value\"\n"
        }),
    )?;
    assert_eq!(acknowledgement["unchanged"], true);
    assert!(acknowledgement.get("screen").is_none());
    wait_for_view(&mut terminal, "query-result: 1b 5b 33 3b 37 52")?;
    Ok(())
}

fn wait_for_view(terminal: &mut terminal::Terminal, expected: &str) -> Result<serde_json::Value> {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let view = terminal.handle("terminal_poll", &json!({}))?;
        if view["view"]
            .as_str()
            .is_some_and(|text| text.contains(expected))
        {
            return Ok(view);
        }
        if Instant::now() >= deadline {
            return Err(anyhow::anyhow!(
                "terminal view did not contain fixture output: {expected}"
            ));
        }
        thread::park_timeout(Duration::from_millis(10));
    }
}
