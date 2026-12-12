use std::{
    cmp::Reverse,
    fs::{self, File},
    io::Read,
    time::{Duration, Instant},
};

use anyhow::Result;
use serde::Serialize;

const MAX_SCANNED: usize = 4096;
const MAX_ROWS: usize = 24;
const STATUS_BYTES: u64 = 8192;
const REFRESH_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Serialize)]
pub(super) struct Sample {
    processes: Vec<Process>,
    scanned_limit_reached: bool,
}

#[derive(Serialize)]
struct Process {
    pid: u32,
    name: String,
    rss_kib: u64,
}

#[derive(Default)]
pub(super) struct Sampler {
    sample: Option<(Instant, Sample)>,
}

impl Sampler {
    pub(super) fn sample(&mut self, ensure_open: impl Fn() -> Result<()>) -> Result<&Sample> {
        if self
            .sample
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() >= REFRESH_INTERVAL)
        {
            self.sample = Some((Instant::now(), read_processes(ensure_open)?));
        }
        Ok(&self.sample.as_ref().unwrap().1)
    }
}

fn read_processes(ensure_open: impl Fn() -> Result<()>) -> Result<Sample> {
    let uid = rustix::process::geteuid().as_raw();
    let mut entries = fs::read_dir("/proc")?;
    let mut processes = Vec::new();
    for entry in entries.by_ref().take(MAX_SCANNED).filter_map(Result::ok) {
        ensure_open()?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        let Ok(file) = File::open(entry.path().join("status")) else {
            continue;
        };
        let mut status = Vec::new();
        if file.take(STATUS_BYTES).read_to_end(&mut status).is_ok()
            && let Some(process) = parse(pid, &String::from_utf8_lossy(&status), uid)
        {
            processes.push(process);
        }
    }
    processes.sort_unstable_by_key(|process| (Reverse(process.rss_kib), process.pid));
    processes.truncate(MAX_ROWS);
    Ok(Sample {
        processes,
        scanned_limit_reached: entries.next().is_some(),
    })
}

fn parse(pid: u32, status: &str, uid: u32) -> Option<Process> {
    let mut name = None;
    let mut rss_kib = None;
    let mut owned = false;
    for line in status.lines() {
        let Some((field, value)) = line.split_once(':') else {
            continue;
        };
        match field {
            "Name" => name = Some(value.trim()),
            "Uid" => {
                let mut ids = value.split_whitespace();
                owned = (0..4).all(|_| ids.next().and_then(|id| id.parse().ok()) == Some(uid));
            }
            "VmRSS" => {
                rss_kib = value
                    .split_whitespace()
                    .next()
                    .and_then(|value| value.parse().ok())
            }
            _ => {}
        }
    }
    match (owned, name, rss_kib) {
        (true, Some(name), Some(rss_kib)) => Some(Process {
            pid,
            name: name
                .chars()
                .filter(|ch| !ch.is_control())
                .take(32)
                .collect(),
            rss_kib,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn includes_only_same_user_processes_with_resident_memory() {
        let regular = "Name:\ttest\nUid:\t1000\t1000\t1000\t1000\nVmRSS:\t512 kB\n";
        let process = parse(42, regular, 1000).unwrap();
        assert_eq!(process.rss_kib, 512);
        assert_eq!(process.name, "test");
        assert!(parse(42, regular, 1001).is_none());
        assert!(parse(42, &regular.replacen("1000", "0", 1), 1000).is_none());
        assert!(parse(42, "Name:\tzombie\nUid:\t1000\t1000\t1000\t1000\n", 1000).is_none());
    }
}
