use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Read,
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;

const MAX_CPU_DETAILS: usize = 64;
const MAX_INTERFACES: usize = 8;
const MAX_TEMPERATURES: usize = 6;
const MAX_SYS_DEVICES: usize = 64;

#[derive(Serialize)]
pub(super) struct Snapshot {
    cpu_percent: Option<f64>,
    logical_cpus: usize,
    cpu_cores: Vec<CpuUsage>,
    memory_total_kib: u64,
    memory_available_kib: u64,
    swap_total_kib: Option<u64>,
    swap_free_kib: Option<u64>,
    uptime_seconds: u64,
    load_1: f64,
    load_5: f64,
    load_15: f64,
    runnable_tasks: Option<u64>,
    total_tasks: Option<u64>,
    storage: Option<Storage>,
    network: Vec<Network>,
    battery: Option<Battery>,
    temperatures: Vec<Temperature>,
    architecture: &'static str,
    kernel_release: Option<String>,
}

#[derive(Clone, Copy)]
struct CpuTicks {
    idle: u64,
    total: u64,
}

impl CpuTicks {
    fn parse(columns: impl Iterator<Item = impl AsRef<str>>) -> Option<Self> {
        let (mut idle, mut total) = (0u64, 0u64);
        for (index, column) in columns.take(8).enumerate() {
            let value: u64 = column.as_ref().parse().ok()?;
            total = total.checked_add(value)?;
            if index == 3 || index == 4 {
                idle = idle.checked_add(value)?;
            }
        }
        (total > 0).then_some(Self { idle, total })
    }

    fn used_since(self, before: Self) -> Option<f64> {
        let total = self.total.checked_sub(before.total)?;
        let idle = self.idle.checked_sub(before.idle)?;
        (total > 0).then(|| 100.0 * total.saturating_sub(idle) as f64 / total as f64)
    }
}

struct CpuSample {
    aggregate: CpuTicks,
    logical_cpus: usize,
    cores: BTreeMap<u32, CpuTicks>,
}

impl CpuSample {
    fn read() -> Result<Self> {
        let stat = read_bounded("/proc/stat", 256 * 1024).context("CPU metrics unavailable")?;
        let mut lines = stat.lines();
        let mut columns = lines.next().unwrap_or_default().split_ascii_whitespace();
        ensure!(columns.next() == Some("cpu"), "CPU metrics unavailable");
        let aggregate = CpuTicks::parse(columns).context("CPU metrics unavailable")?;
        let mut result = Self {
            aggregate,
            logical_cpus: 0,
            cores: BTreeMap::new(),
        };
        for line in lines.take_while(|line| line.starts_with("cpu")) {
            let mut columns = line.split_ascii_whitespace();
            let Some(id) = columns
                .next()
                .and_then(|name| name.strip_prefix("cpu"))
                .and_then(|id| id.parse().ok())
            else {
                continue;
            };
            result.logical_cpus += 1;
            if result.cores.len() < MAX_CPU_DETAILS
                && let Some(ticks) = CpuTicks::parse(columns)
            {
                result.cores.insert(id, ticks);
            }
        }
        Ok(result)
    }
}

#[derive(Serialize)]
struct CpuUsage {
    id: u32,
    percent: Option<f64>,
}

#[derive(Serialize)]
struct Storage {
    total_bytes: u64,
    used_bytes: u64,
    available_bytes: u64,
}

impl Storage {
    fn root() -> Option<Self> {
        let stat = rustix::fs::statvfs("/").ok()?;
        let size = if stat.f_frsize > 0 {
            stat.f_frsize
        } else {
            stat.f_bsize
        };
        (size > 0 && stat.f_blocks > 0).then(|| Self {
            total_bytes: size.saturating_mul(stat.f_blocks),
            used_bytes: size.saturating_mul(stat.f_blocks.saturating_sub(stat.f_bfree)),
            available_bytes: size.saturating_mul(stat.f_bavail.min(stat.f_blocks)),
        })
    }
}

#[derive(Clone, Copy)]
struct NetworkBytes {
    rx: u64,
    tx: u64,
}

impl NetworkBytes {
    fn read() -> BTreeMap<String, Self> {
        let Ok(report) = read_bounded("/proc/net/dev", 64 * 1024) else {
            return BTreeMap::new();
        };
        report
            .lines()
            .skip(2)
            .filter_map(|line| {
                let (name, counters) = line.split_once(':')?;
                let name = name.trim();
                if name == "lo" || !safe_name(name, 32) {
                    return None;
                }
                let mut counters = counters.split_ascii_whitespace();
                let rx = counters.next()?.parse().ok()?;
                let tx = counters.nth(7)?.parse().ok()?;
                Some((name.to_owned(), Self { rx, tx }))
            })
            .collect()
    }
}

#[derive(Serialize)]
struct Network {
    name: String,
    rx_bytes_per_second: Option<u64>,
    tx_bytes_per_second: Option<u64>,
}

fn network_usage(
    counters: &BTreeMap<String, NetworkBytes>,
    previous: Option<(&BTreeMap<String, NetworkBytes>, Duration)>,
) -> Vec<Network> {
    let mut interfaces: Vec<_> = counters
        .iter()
        .map(|(name, counts)| {
            let rate = |bytes, seconds| (bytes as f64 / seconds) as u64;
            let (rx, tx) = previous
                .and_then(|(before, elapsed)| {
                    let before = before.get(name)?;
                    let seconds = elapsed.as_secs_f64();
                    Some((
                        counts
                            .rx
                            .checked_sub(before.rx)
                            .map(|delta| rate(delta, seconds)),
                        counts
                            .tx
                            .checked_sub(before.tx)
                            .map(|delta| rate(delta, seconds)),
                    ))
                })
                .unwrap_or_default();
            (name, rx, tx, counts.rx.saturating_add(counts.tx))
        })
        .collect();
    interfaces.sort_by_key(|(_, rx, tx, total)| {
        std::cmp::Reverse((rx.unwrap_or(0).saturating_add(tx.unwrap_or(0)), *total))
    });
    interfaces
        .into_iter()
        .take(MAX_INTERFACES)
        .map(|(name, rx, tx, _)| Network {
            name: name.clone(),
            rx_bytes_per_second: rx,
            tx_bytes_per_second: tx,
        })
        .collect()
}

#[derive(Serialize)]
struct Battery {
    percent: u8,
    status: Option<String>,
}

fn battery() -> Option<Battery> {
    fs::read_dir("/sys/class/power_supply")
        .ok()?
        .take(MAX_SYS_DEVICES)
        .flatten()
        .find_map(|entry| {
            let base = entry.path();
            if read_field(&base.join("type")).as_deref() != Some("Battery")
                || read_field(&base.join("present")).as_deref() == Some("0")
            {
                return None;
            }
            let percent = read_field(&base.join("capacity"))?.parse().ok()?;
            (percent <= 100).then(|| Battery {
                percent,
                status: read_field(&base.join("status")),
            })
        })
}

#[derive(Serialize)]
struct Temperature {
    label: String,
    celsius: f64,
}

fn temperature(label: String, path: &Path) -> Option<Temperature> {
    let value: i32 = read_field(path)?.parse().ok()?;
    (-80_000..=200_000).contains(&value).then_some(Temperature {
        label,
        celsius: f64::from(value) / 1000.0,
    })
}

fn temperatures() -> Vec<Temperature> {
    let mut result = Vec::new();
    let hwmon = fs::read_dir("/sys/class/hwmon").into_iter().flatten();
    for device in hwmon.take(MAX_SYS_DEVICES).flatten() {
        let base = device.path();
        let Some(chip) = read_field(&base.join("name")) else {
            continue;
        };
        for index in 1..=8 {
            let label = read_field(&base.join(format!("temp{index}_label"))).map_or_else(
                || format!("{chip} {index}"),
                |label| format!("{chip} · {label}"),
            );
            if let Some(reading) = temperature(label, &base.join(format!("temp{index}_input"))) {
                result.push(reading);
                if result.len() == MAX_TEMPERATURES {
                    return result;
                }
            }
        }
    }
    if result.is_empty() {
        result = fs::read_dir("/sys/class/thermal")
            .into_iter()
            .flatten()
            .take(MAX_SYS_DEVICES)
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b"thermal_zone")
            })
            .filter_map(|entry| {
                let base = entry.path();
                temperature(read_field(&base.join("type"))?, &base.join("temp"))
            })
            .take(MAX_TEMPERATURES)
            .collect();
    }
    result
}

fn read_bounded(path: impl AsRef<Path>, limit: u64) -> Result<String> {
    let mut value = String::new();
    File::open(path)?
        .take(limit + 1)
        .read_to_string(&mut value)?;
    ensure!(
        value.len() as u64 <= limit,
        "System metrics input exceeds limit"
    );
    Ok(value)
}

fn safe_name(value: &str, limit: usize) -> bool {
    !value.is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}

fn read_field(path: &Path) -> Option<String> {
    let value = read_bounded(path, 80).ok()?;
    let value = value.trim();
    safe_name(value, 80).then(|| value.to_owned())
}

struct Previous {
    at: Instant,
    cpu: CpuSample,
    network: BTreeMap<String, NetworkBytes>,
    snapshot: Snapshot,
}

#[derive(Default)]
pub(super) struct Metrics {
    last: Option<Previous>,
}

impl Metrics {
    pub(super) fn sample(&mut self) -> Result<&Snapshot> {
        let now = Instant::now();
        if self
            .last
            .as_ref()
            .is_none_or(|last| now.duration_since(last.at) >= Duration::from_secs(1))
        {
            self.last = Some(sample(now, self.last.as_ref())?);
        }
        Ok(&self
            .last
            .as_ref()
            .context("System metrics unavailable")?
            .snapshot)
    }
}

fn sample(now: Instant, last: Option<&Previous>) -> Result<Previous> {
    let cpu = CpuSample::read()?;
    let counters = NetworkBytes::read();
    let memory = read_bounded("/proc/meminfo", 64 * 1024).context("Memory metrics unavailable")?;
    let memory_kib = |label: &str| -> Option<u64> {
        memory
            .lines()
            .find_map(|line| line.strip_prefix(label))?
            .split_ascii_whitespace()
            .next()?
            .parse()
            .ok()
    };
    let uptime = read_bounded("/proc/uptime", 1024).context("Uptime unavailable")?;
    let load = read_bounded("/proc/loadavg", 1024).context("Load unavailable")?;
    let mut load = load.split_ascii_whitespace();
    let load_1 = load.next().context("Load unavailable")?.parse()?;
    let load_5 = load.next().context("Load unavailable")?.parse()?;
    let load_15 = load.next().context("Load unavailable")?.parse()?;
    let (runnable_tasks, total_tasks) = load
        .next()
        .and_then(|value| value.split_once('/'))
        .map_or((None, None), |(active, total)| {
            (active.parse().ok(), total.parse().ok())
        });
    let snapshot = Snapshot {
        cpu_percent: last.and_then(|last| cpu.aggregate.used_since(last.cpu.aggregate)),
        logical_cpus: cpu.logical_cpus,
        cpu_cores: cpu
            .cores
            .iter()
            .map(|(&id, &ticks)| CpuUsage {
                id,
                percent: last.and_then(|last| ticks.used_since(*last.cpu.cores.get(&id)?)),
            })
            .collect(),
        memory_total_kib: memory_kib("MemTotal:").context("Total memory unavailable")?,
        memory_available_kib: memory_kib("MemAvailable:")
            .context("Available memory unavailable")?,
        swap_total_kib: memory_kib("SwapTotal:"),
        swap_free_kib: memory_kib("SwapFree:"),
        uptime_seconds: uptime
            .split('.')
            .next()
            .context("Uptime unavailable")?
            .parse()?,
        load_1,
        load_5,
        load_15,
        runnable_tasks,
        total_tasks,
        storage: Storage::root(),
        network: network_usage(
            &counters,
            last.map(|last| (&last.network, now.duration_since(last.at))),
        ),
        battery: battery(),
        temperatures: temperatures(),
        architecture: std::env::consts::ARCH,
        kernel_release: read_field(Path::new("/proc/sys/kernel/osrelease")),
    };
    Ok(Previous {
        at: now,
        cpu,
        network: counters,
        snapshot,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_usage_is_normalized_to_ticks_between_samples() {
        let before = CpuTicks {
            idle: 300,
            total: 500,
        };
        assert_eq!(
            CpuTicks {
                idle: 375,
                total: 600
            }
            .used_since(before),
            Some(25.0)
        );
        assert_eq!(before.used_since(before), None);
    }

    #[test]
    fn network_rates_use_elapsed_time_and_ignore_counter_resets() {
        let before = BTreeMap::from([("wan".to_string(), NetworkBytes { rx: 20, tx: 40 })]);
        let now = BTreeMap::from([
            ("wan".to_string(), NetworkBytes { rx: 16, tx: 240 }),
            ("new".to_string(), NetworkBytes { rx: 400, tx: 500 }),
        ]);
        let report = network_usage(&now, Some((&before, Duration::from_secs(2))));
        assert_eq!(report[0].name, "wan");
        assert_eq!(report[0].tx_bytes_per_second, Some(100));
        assert_eq!(report[0].rx_bytes_per_second, None);
        assert_eq!(report[1].tx_bytes_per_second, None);
    }
}
