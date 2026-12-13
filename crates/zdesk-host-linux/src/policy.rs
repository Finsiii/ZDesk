use std::{fs, path::Path, time::Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Profile {
    Fixed,
    Eco,
    Balanced,
    Performance,
    Quality,
    Custom,
}

impl Profile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::Eco => "eco",
            Self::Balanced => "balanced",
            Self::Performance => "performance",
            Self::Quality => "quality",
            Self::Custom => "custom",
        }
    }

    pub fn quiet_fps(self) -> u16 {
        match self {
            Self::Fixed => u16::MAX,
            Self::Eco => 3,
            Self::Balanced => 1,
            Self::Custom => 5,
            Self::Quality => 6,
            Self::Performance => 8,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    pub fps: u16,
    pub bitrate: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Pressure {
    cpu: f64,
    memory: f64,
}

pub struct Policy {
    ceiling: Budget,
    save_battery: bool,
    pressure: Pressure,
    level: u32,
    high: u8,
    low: u8,
}

#[derive(Default)]
pub struct NetworkBudget {
    level: usize,
    congested: u8,
    clean: u8,
}

impl NetworkBudget {
    pub fn observe(&mut self, fraction_lost: u8) {
        if fraction_lost >= 13 {
            self.clean = 0;
            self.congested += 1;
            if self.congested == 2 {
                self.level = (self.level + 1).min(2);
                self.congested = 0;
            }
        } else if fraction_lost <= 2 {
            self.congested = 0;
            self.clean += 1;
            if self.clean == 6 {
                self.level = self.level.saturating_sub(1);
                self.clean = 0;
            }
        } else {
            self.congested = 0;
            self.clean = 0;
        }
    }

    pub fn bitrate(&self, ceiling: u32) -> u32 {
        (ceiling * [100, 75, 55][self.level] / 100).max(250)
    }
}

impl Policy {
    pub fn new(profile: Profile, fps: u16, bitrate: u32) -> Self {
        let ceiling = match profile {
            Profile::Eco => Budget {
                fps: fps.min(24),
                bitrate: (bitrate * 65 / 100).max(250),
            },
            Profile::Quality => Budget {
                fps: fps.min(45),
                bitrate,
            },
            _ => Budget { fps, bitrate },
        };
        Self {
            ceiling,
            save_battery: false,
            pressure: Pressure::default(),
            level: 0,
            high: 0,
            low: 0,
        }
    }

    pub fn observe(&mut self, sample: Pressure) {
        self.pressure.cpu = self.pressure.cpu * 0.65 + sample.cpu * 0.35;
        self.pressure.memory = self.pressure.memory * 0.65 + sample.memory * 0.35;
        if self.pressure.cpu >= 15.0 || self.pressure.memory >= 3.0 {
            self.low = 0;
            self.high += 1;
            if self.high == 3 {
                self.level = (self.level + 1).min(2);
                self.high = 0;
            }
        } else if self.pressure.cpu <= 5.0 && self.pressure.memory <= 0.5 {
            self.high = 0;
            self.low += 1;
            if self.low == 8 {
                self.level = self.level.saturating_sub(1);
                self.low = 0;
            }
        } else {
            self.high = 0;
            self.low = 0;
        }
    }

    pub fn update_battery(&mut self, profile: Profile) {
        self.save_battery = matches!(profile, Profile::Eco | Profile::Balanced)
            && low_battery(Path::new("/sys/class/power_supply"), self.save_battery);
    }

    pub fn budget(&self) -> Budget {
        let percent = [100, 75, 50][self.level as usize];
        let ceiling = if self.save_battery {
            Budget {
                fps: self.ceiling.fps.min(20),
                bitrate: self.ceiling.bitrate.min(2000),
            }
        } else {
            self.ceiling
        };
        Budget {
            fps: ((u32::from(ceiling.fps) * percent / 100) as u16).max(1),
            bitrate: (ceiling.bitrate * percent / 100).max(250),
        }
    }
}

fn low_battery(supplies: &Path, already_saving: bool) -> bool {
    let Ok(entries) = fs::read_dir(supplies) else {
        return false;
    };
    let limit = if already_saving { 25 } else { 20 };
    entries.take(64).flatten().any(|entry| {
        let dir = entry.path();
        let read = |name: &str| fs::read_to_string(dir.join(name)).ok();
        read("type").is_some_and(|value| value.trim() == "Battery")
            && read("present").is_none_or(|value| value.trim() != "0")
            && read("status").is_some_and(|value| value.trim() == "Discharging")
            && read("capacity")
                .and_then(|value| value.trim().parse::<u8>().ok())
                .is_some_and(|percent| percent <= limit)
    })
}

pub struct PressureMeter {
    previous: Option<(Instant, u64, u64)>,
}

impl PressureMeter {
    pub fn new() -> Self {
        Self { previous: None }
    }

    pub fn sample(&mut self) -> Option<Pressure> {
        let now = Instant::now();
        let cpu = total("/proc/pressure/cpu", "some")?;
        let memory = total("/proc/pressure/memory", "full").unwrap_or(0);
        let (then, cpu_before, memory_before) = self.previous.replace((now, cpu, memory))?;
        let elapsed = now.duration_since(then).as_secs_f64() * 1_000_000.0;
        if elapsed <= 0.0 {
            return None;
        }
        Some(Pressure {
            cpu: 100.0 * cpu.saturating_sub(cpu_before) as f64 / elapsed,
            memory: 100.0 * memory.saturating_sub(memory_before) as f64 / elapsed,
        })
    }
}

fn total(path: &str, kind: &str) -> Option<u64> {
    let data = fs::read_to_string(path).ok()?;
    data.lines()
        .filter_map(|line| line.strip_prefix(kind)?.strip_prefix(' '))
        .flat_map(str::split_ascii_whitespace)
        .find_map(|field| field.strip_prefix("total=")?.parse().ok())
}

#[derive(Default)]
pub struct Pacer {
    fps: u16,
    next: u64,
    previous: u64,
}

impl Pacer {
    pub fn admit(&mut self, now: u64, fps: u16) -> bool {
        let period = 1_000_000_000 / u64::from(fps);
        if self.fps != fps || now < self.previous {
            let faster = fps > self.fps;
            self.fps = fps;
            self.next = if faster || now < self.previous {
                now
            } else {
                self.previous + period
            };
        }
        if now.saturating_add(200_000) < self.next {
            return false;
        }
        self.next = self
            .next
            .saturating_add(period)
            .max(now.saturating_add(period / 4));
        self.previous = now;
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sustained_loss_lowers_bitrate_and_a_clean_route_restores_it() {
        let mut network = NetworkBudget::default();
        network.observe(25);
        assert_eq!(network.bitrate(3000), 3000);
        network.observe(20);
        assert_eq!(network.bitrate(3000), 2250);
        for _ in 0..5 {
            network.observe(0);
        }
        assert_eq!(network.bitrate(3000), 2250);
        network.observe(0);
        assert_eq!(network.bitrate(3000), 3000);
    }

    #[test]
    fn on_battery_budget_uses_distinct_entry_and_exit_thresholds() {
        let root = tempfile::tempdir().unwrap();
        let battery = root.path().join("BAT0");
        fs::create_dir(&battery).unwrap();
        fs::write(battery.join("type"), "Battery\n").unwrap();
        fs::write(battery.join("status"), "Discharging\n").unwrap();
        fs::write(battery.join("capacity"), "22\n").unwrap();
        assert!(!low_battery(root.path(), false));
        assert!(low_battery(root.path(), true));
        fs::write(battery.join("capacity"), "20\n").unwrap();
        let mut policy = Policy::new(Profile::Balanced, 60, 8000);
        policy.save_battery = low_battery(root.path(), false);
        assert_eq!(
            policy.budget(),
            Budget {
                fps: 20,
                bitrate: 2000
            }
        );
        fs::write(battery.join("status"), "Charging\n").unwrap();
        policy.save_battery = low_battery(root.path(), true);
        assert_eq!(
            policy.budget(),
            Budget {
                fps: 60,
                bitrate: 8000
            }
        );
    }

    #[test]
    fn sustained_pressure_reduces_budget_and_recovery_is_slower() {
        let mut policy = Policy::new(Profile::Balanced, 60, 3000);
        let initial = policy.budget();
        policy.observe(Pressure {
            cpu: 50.0,
            memory: 0.0,
        });
        assert_eq!(policy.budget(), initial);
        for _ in 0..6 {
            policy.observe(Pressure {
                cpu: 50.0,
                memory: 0.0,
            });
        }
        let throttled = policy.budget();
        assert!(throttled.fps < initial.fps);
        assert!(throttled.bitrate < initial.bitrate);
        for _ in 0..3 {
            policy.observe(Pressure {
                cpu: 0.0,
                memory: 0.0,
            });
        }
        assert_eq!(policy.budget(), throttled);
        for _ in 0..36 {
            policy.observe(Pressure {
                cpu: 0.0,
                memory: 0.0,
            });
        }
        assert_eq!(policy.budget(), initial);
    }

    #[test]
    fn pacing_preserves_average_fps_on_a_different_source_cadence() {
        let mut pacer = Pacer::default();
        let frames = (0..300)
            .filter(|index| pacer.admit(u64::from(*index as u32) * 1_000_000_000 / 60, 24))
            .count();
        assert!((119..=121).contains(&frames), "{frames}");
        assert!(pacer.admit(5_000_000_000, 60));
    }
}
