mod nvidia;

use std::{fs, path::Path};

use serde::Serialize;

use super::{MAX_SYS_DEVICES, read_field};

const MAX_TEMPERATURES: usize = 8;
const MAX_FANS: usize = 8;
const MAX_CHANNELS: u8 = 64;

#[derive(Clone, Serialize)]
struct Temperature {
    label: String,
    celsius: f64,
}

#[derive(Serialize)]
struct Fan {
    label: String,
    rpm: u32,
}

#[derive(Default, Serialize)]
pub(super) struct Sensors {
    cpu_temperature: Option<Temperature>,
    gpu_temperature: Option<Temperature>,
    temperatures: Vec<Temperature>,
    fans: Vec<Fan>,
}

#[derive(Clone, Copy)]
enum Kind {
    Cpu,
    Gpu,
}

fn kind(chip: &str) -> Option<Kind> {
    match chip {
        "coretemp" | "k10temp" | "zenpower" | "k8temp" | "x86_pkg_temp" | "cpu_thermal"
        | "cpu-thermal" => Some(Kind::Cpu),
        "amdgpu" | "radeon" | "nouveau" | "nvidia" | "i915" | "xe" | "gpu_thermal"
        | "gpu-thermal" => Some(Kind::Gpu),
        _ => None,
    }
}

fn priority(kind: Kind, label: &str) -> u8 {
    match kind {
        Kind::Cpu if label.ends_with(" · Tdie") || label.contains(" · Package id ") => 2,
        Kind::Cpu if label.ends_with(" · Tctl") => 1,
        Kind::Gpu if label.ends_with(" · edge") || label.ends_with(" · GPU") => 2,
        _ => 0,
    }
}

fn reading(label: String, file: &Path) -> Option<Temperature> {
    let raw: i32 = read_field(file)?.parse().ok()?;
    (-80_000..=200_000).contains(&raw).then_some(Temperature {
        label,
        celsius: f64::from(raw) / 1_000.0,
    })
}

fn better(best: Option<&Temperature>, next: &Temperature, kind: Kind) -> bool {
    best.is_none_or(|best| {
        let next_priority = priority(kind, &next.label);
        let best_priority = priority(kind, &best.label);
        next_priority > best_priority
            || (next_priority == best_priority && next.celsius > best.celsius)
    })
}

impl Sensors {
    pub(super) fn read_host() -> Self {
        let mut sensors = Self::read(
            Path::new("/sys/class/hwmon"),
            Path::new("/sys/class/thermal"),
        );
        if sensors.gpu_temperature.is_none() {
            sensors.gpu_temperature = nvidia::temperature(Path::new("/sys/bus/pci/devices"));
        }
        sensors
    }

    fn read(hwmon: &Path, thermal: &Path) -> Self {
        let mut sensors = Self::default();
        for device in fs::read_dir(hwmon)
            .into_iter()
            .flatten()
            .take(MAX_SYS_DEVICES)
            .flatten()
        {
            let base = device.path();
            let Some(chip) = read_field(&base.join("name")) else {
                continue;
            };
            for entry in fs::read_dir(&base)
                .into_iter()
                .flatten()
                .take(512)
                .flatten()
            {
                let name = entry.file_name();
                let Some(channel) = name.to_str().and_then(|name| name.strip_suffix("_input"))
                else {
                    continue;
                };
                let prefix = channel.trim_end_matches(|c: char| c.is_ascii_digit());
                if !matches!(channel[prefix.len()..].parse::<u8>(), Ok(1..=MAX_CHANNELS)) {
                    continue;
                }
                if prefix != "temp" && (prefix != "fan" || sensors.fans.len() == MAX_FANS) {
                    continue;
                }
                let label = read_field(&base.join(format!("{channel}_label"))).map_or_else(
                    || format!("{chip} · {channel}"),
                    |label| format!("{chip} · {label}"),
                );
                if prefix == "temp" {
                    if let Some(value) = reading(label, &entry.path()) {
                        sensors.add_temperature(value, kind(&chip));
                    }
                } else if let Some(rpm) =
                    read_field(&entry.path()).and_then(|value| value.parse().ok())
                {
                    sensors.fans.push(Fan { label, rpm });
                }
            }
        }
        let need_cpu = sensors.cpu_temperature.is_none();
        let need_gpu = sensors.gpu_temperature.is_none();
        let need_details = sensors.temperatures.is_empty();
        if need_cpu || need_gpu || need_details {
            for entry in fs::read_dir(thermal)
                .into_iter()
                .flatten()
                .take(MAX_SYS_DEVICES)
                .flatten()
            {
                if !entry
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b"thermal_zone")
                {
                    continue;
                }
                let base = entry.path();
                let Some(label) = read_field(&base.join("type")) else {
                    continue;
                };
                let kind = kind(&label);
                if (need_details
                    || matches!(kind, Some(Kind::Cpu)) && need_cpu
                    || matches!(kind, Some(Kind::Gpu)) && need_gpu)
                    && let Some(value) = reading(label, &base.join("temp"))
                {
                    sensors.add_temperature(value, kind);
                }
            }
        }
        sensors
    }

    fn add_temperature(&mut self, reading: Temperature, kind: Option<Kind>) {
        if let Some(kind) = kind {
            let best = match kind {
                Kind::Cpu => &mut self.cpu_temperature,
                Kind::Gpu => &mut self.gpu_temperature,
            };
            if better(best.as_ref(), &reading, kind) {
                *best = Some(reading.clone());
            }
        }
        if self.temperatures.len() < MAX_TEMPERATURES {
            self.temperatures.push(reading);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_cpu_package_and_gpu_edge_readings_and_preserves_zero_fan_rpm() -> anyhow::Result<()> {
        let fixture = tempfile::tempdir()?;
        for (chip, files) in [
            (
                "coretemp",
                vec![
                    ("temp1_label", "Package id 0"),
                    ("temp1_input", "52000"),
                    ("temp2_label", "Core 0"),
                    ("temp2_input", "64000"),
                ],
            ),
            (
                "amdgpu",
                vec![
                    ("temp1_label", "edge"),
                    ("temp1_input", "62000"),
                    ("temp2_label", "junction"),
                    ("temp2_input", "76000"),
                    ("fan1_input", "0"),
                ],
            ),
        ] {
            let node = fixture.path().join(chip);
            fs::create_dir(&node)?;
            fs::write(node.join("name"), chip)?;
            for (name, value) in files {
                fs::write(node.join(name), value)?;
            }
        }
        let samples = Sensors::read(fixture.path(), &fixture.path().join("no-thermal-zones"));
        assert_eq!(samples.cpu_temperature.unwrap().celsius, 52.0);
        assert_eq!(samples.gpu_temperature.unwrap().celsius, 62.0);
        assert_eq!(samples.fans[0].rpm, 0);
        Ok(())
    }
}
