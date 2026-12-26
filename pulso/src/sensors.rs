//! Lecturas locales. Un fallo de un sensor no invalida el resto.
mod network;
use crate::config::Config;
pub use network::{Rates, format_rate};
use nvml_wrapper::{Nvml, enum_wrappers::device::TemperatureSensor};
use std::{
    fs,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, Default)]
pub struct Reading {
    pub usage: Option<f32>,
    pub temp: Option<f32>,
    pub memory: Option<(f32, f32)>,
}
#[derive(Debug, Clone, Copy, Default)]
pub struct Sample {
    pub devices: [Reading; 3],
    pub network: Option<Rates>,
}

const GIB: f32 = 1_073_741_824.;
fn text(path: impl AsRef<Path>) -> Option<String> {
    Some(fs::read_to_string(path).ok()?.trim().to_owned())
}
// Una única lectura por contador, sin abrir archivos ni reservar cadenas en
// cada muestra. El núcleo vuelve a generar los datos al leer desde cero.
struct Counter(fs::File);
impl Counter {
    fn open(path: impl AsRef<Path>) -> Option<Self> {
        fs::File::open(path).ok().map(Self)
    }
    fn read<'a>(&self, buf: &'a mut [u8]) -> Option<&'a str> {
        let n = self.0.read_at(buf, 0).ok()?;
        std::str::from_utf8(&buf[..n]).ok()
    }
    fn value(&self) -> Option<f32> {
        self.read(&mut [0; 64])?
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
    }
    fn temperature(&self) -> Option<f32> {
        self.value()
            .map(|t| t / 1000.)
            .filter(|t| (-40.0..=150.).contains(t))
    }
}
#[derive(Clone, Copy)]
struct Cpu {
    total: u64,
    idle: u64,
}

impl Cpu {
    fn parse(raw: &str) -> Option<Self> {
        let mut fields = raw.lines().next()?.split_whitespace();
        if fields.next()? != "cpu" {
            return None;
        }
        // Los tiempos de invitado ya están incluidos en usuario y nice.
        let mut ticks = [0u64; 8];
        for t in &mut ticks {
            *t = fields.next()?.parse().ok()?;
        }
        Some(Self {
            total: ticks.iter().sum(),
            idle: ticks[3] + ticks[4],
        })
    }
    fn usage(self, old: Self) -> Option<f32> {
        let total = self.total.checked_sub(old.total)?;
        let idle = self.idle.checked_sub(old.idle)?;
        (total > 0).then(|| 100. * total.saturating_sub(idle) as f32 / total as f32)
    }
}

fn memory(raw: &str) -> Option<(f32, f32)> {
    let get = |key: &str| {
        raw.lines()
            .find_map(|s| s.strip_prefix(key))?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
    };
    let total = get("MemTotal:")?;
    let used = total.checked_sub(get("MemAvailable:")?)?;
    (total > 0).then_some((used as f32 / 1048576., total as f32 / 1048576.))
}

#[derive(Default)]
struct Thermometers {
    cpu: Vec<(u8, Counter)>,
    ram: Vec<Counter>,
}

impl Thermometers {
    fn discover(root: &Path) -> Self {
        let mut t = Self::default();
        for entry in fs::read_dir(root).into_iter().flatten().flatten() {
            let dir = entry.path();
            let Some(name) = text(dir.join("name")) else {
                continue;
            };
            for input in fs::read_dir(&dir).into_iter().flatten().flatten() {
                let file = input.file_name();
                let Some(stem) = file
                    .to_str()
                    .and_then(|f| f.strip_suffix("_input"))
                    .filter(|s| s.starts_with("temp"))
                else {
                    continue;
                };
                let label = text(dir.join(format!("{stem}_label"))).unwrap_or_default();
                let Some(counter) = Counter::open(input.path()) else {
                    continue;
                };
                match name.as_str() {
                    "k10temp" | "zenpower" | "coretemp" | "cpu_thermal" => {
                        let priority = match label.as_str() {
                            "Tctl" | "Package id 0" => 0,
                            "Tdie" => 1,
                            _ => 2,
                        };
                        t.cpu.push((priority, counter));
                    }
                    "spd5118" | "jc42" => t.ram.push(counter),
                    _ if label.to_ascii_uppercase().contains("DIMM") => t.ram.push(counter),
                    _ => {}
                }
            }
        }
        t.cpu.sort_by_key(|(p, _)| *p);
        t
    }
    fn ram(&self, average: bool) -> Option<f32> {
        let mut values = self.ram.iter().filter_map(Counter::temperature);
        if !average {
            return values.reduce(f32::max);
        }
        let (sum, n) = values
            .by_ref()
            .fold((0., 0), |(sum, n), v| (sum + v, n + 1));
        (n > 0).then(|| sum / n as f32)
    }
}

// Algunas distribuciones empiezan en card1. El índice de la interfaz
// recorre tarjetas reales y no depende del orden de los directorios hwmon.
struct Card {
    path: PathBuf,
    vendor: String,
    pci: Option<String>,
}

fn cards(root: &Path) -> Vec<Card> {
    let mut devices = Vec::new();
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(number) = name
            .to_str()
            .and_then(|s| s.strip_prefix("card"))
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        let path = entry.path().join("device");
        if !path.is_dir() {
            continue;
        }
        let vendor = text(path.join("vendor")).unwrap_or_default();
        let pci = text(path.join("uevent")).and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("PCI_SLOT_NAME=").map(str::to_owned))
        });
        let priority = match vendor.as_str() {
            "0x10de" => 0,
            "0x1002" => 1,
            _ => 2,
        };
        devices.push(((priority, number), Card { path, vendor, pci }));
    }
    devices.sort_by_key(|(key, _)| *key);
    devices.into_iter().map(|(_, card)| card).collect()
}

fn gpu_temp(path: &Path) -> Option<Counter> {
    fs::read_dir(path.join("hwmon"))
        .ok()?
        .flatten()
        .find_map(|h| Counter::open(h.path().join("temp1_input")))
}

pub struct Sensors {
    network: network::Network,
    prev: Option<Cpu>,
    stat: Option<Counter>,
    mem: Option<Counter>,
    cards: Vec<Card>,
    card: Option<u32>,
    gpu_temp: Option<Counter>,
    drm: [Option<Counter>; 3],
    therm: Thermometers,
    nvidia: Option<Nvml>,
    retry: Instant,
    pub threads: usize,
    pub names: [String; 3],
}

impl Sensors {
    pub fn new() -> Self {
        let cpu = text("/proc/cpuinfo")
            .and_then(|raw| {
                raw.lines()
                    .find(|line| line.starts_with("model name"))?
                    .split_once(':')
                    .map(|(_, v)| v.trim().to_owned())
            })
            .unwrap_or_else(|| "Procesador".into());
        let therm = Thermometers::discover(Path::new("/sys/class/hwmon"));
        let ram = match therm.ram.len() {
            0 => "Sin sensor térmico".into(),
            1 => "1 sensor térmico".into(),
            n => format!("{n} sensores térmicos"),
        };
        Self {
            threads: std::thread::available_parallelism().map_or(1, usize::from),
            network: network::Network::default(),
            prev: None,
            stat: Counter::open("/proc/stat"),
            mem: Counter::open("/proc/meminfo"),
            cards: cards(Path::new("/sys/class/drm")),
            card: None,
            gpu_temp: None,
            drm: [None, None, None],
            therm,
            nvidia: None,
            retry: Instant::now(),
            names: [cpu, "Gráfica".into(), ram],
        }
    }

    fn gpu(&mut self, index: u32) -> Reading {
        let changed = self.card != Some(index);
        let Some(card) = self.cards.get(index as usize) else {
            if changed {
                self.card = Some(index);
                self.names[1] = "Sin dispositivo".into();
                self.nvidia = None;
            }
            return Reading::default();
        };
        let nvidia = card.vendor == "0x10de";
        if changed {
            self.card = Some(index);
            self.nvidia = None;
            let dir = &card.path;
            self.gpu_temp = gpu_temp(dir);
            self.names[1] = match card.vendor.as_str() {
                "0x10de" => card
                    .pci
                    .as_ref()
                    .and_then(|id| {
                        text(
                            Path::new("/proc/driver/nvidia/gpus")
                                .join(id)
                                .join("information"),
                        )
                    })
                    .and_then(|info| {
                        info.lines().find_map(|line| {
                            line.strip_prefix("Model:").map(|v| v.trim().to_owned())
                        })
                    })
                    .unwrap_or_else(|| "NVIDIA".into()),
                "0x1002" => "AMD Radeon".into(),
                "0x8086" => "Intel".into(),
                _ => "Gráfica".into(),
            };
            self.drm = [
                "gpu_busy_percent",
                "mem_info_vram_used",
                "mem_info_vram_total",
            ]
            .map(|name| Counter::open(dir.join(name)));
            self.retry = Instant::now();
        }
        let reconnect = nvidia && self.nvidia.is_none() && Instant::now() >= self.retry;
        if reconnect {
            self.retry = Instant::now() + Duration::from_secs(30);
            self.nvidia = Nvml::init().ok();
        }
        if let Some(nvml) = &self.nvidia {
            let device = match &card.pci {
                Some(id) => nvml.device_by_pci_bus_id(id.as_str()),
                None => nvml.device_by_index(index),
            };
            if let Ok(device) = device {
                if (changed || reconnect)
                    && let Ok(name) = device.name()
                {
                    self.names[1] = name;
                }
                return Reading {
                    usage: device.utilization_rates().ok().map(|u| u.gpu as f32),
                    temp: device
                        .temperature(TemperatureSensor::Gpu)
                        .ok()
                        .map(|v| v as f32),
                    memory: device
                        .memory_info()
                        .ok()
                        .map(|m| (m.used as f32 / GIB, m.total as f32 / GIB)),
                };
            }
            self.nvidia = None;
            self.retry = Instant::now() + Duration::from_secs(15);
        }
        let [usage, used, total] = self
            .drm
            .each_ref()
            .map(|v| v.as_ref().and_then(Counter::value));
        Reading {
            usage: usage.filter(|v| (0.0..=100.).contains(v)),
            temp: self.gpu_temp.as_ref().and_then(Counter::temperature),
            memory: used.zip(total).map(|(u, t)| (u / GIB, t / GIB)),
        }
    }

    pub fn reset_deltas(&mut self) {
        self.prev = None;
        self.network.reset();
    }

    pub fn sample(&mut self, config: &Config) -> Sample {
        let now = self
            .stat
            .as_ref()
            .and_then(|file| file.read(&mut [0; 256]).and_then(Cpu::parse));
        let usage = now.zip(self.prev).and_then(|(a, b)| a.usage(b));
        self.prev = now;
        let cpu = Reading {
            usage,
            temp: self.therm.cpu.iter().find_map(|(_, p)| p.temperature()),
            memory: None,
        };
        let mem = self
            .mem
            .as_ref()
            .and_then(|file| file.read(&mut [0; 1024]).and_then(memory));
        let ram = Reading {
            usage: mem.map(|(u, t)| 100. * u / t),
            temp: self.therm.ram(config.ram_media),
            memory: mem,
        };
        Sample {
            devices: [cpu, self.gpu(config.gpu), ram],
            network: self.network.sample(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delta_cpu_no_duplica_invitados() {
        let first = Cpu::parse("cpu  10 0 5 10 2 0 0 0 9 10").unwrap();
        let second = Cpu::parse("cpu  15 0 5 14 3 0 0 0 10 12").unwrap();
        assert_eq!(second.usage(first), Some(50.));
        assert!(first.usage(second).is_none());
        assert!(first.usage(first).is_none());
    }
    #[test]
    fn memoria_cuenta_cache_recuperable() {
        assert_eq!(
            memory("MemAvailable: 524288 kB\nMemTotal: 1048576 kB"),
            Some((0.5, 1.))
        );
        assert_eq!(memory("MemTotal: 1024 kB"), None);
    }
    #[test]
    fn sensores_separados_y_ausentes() {
        let root = tempfile::tempdir().unwrap();
        for (i, (name, temp)) in [
            ("nvme", "76000"),
            ("k10temp", "51000"),
            ("spd5118", "30000"),
            ("spd5118", "35000"),
        ]
        .iter()
        .enumerate()
        {
            let dir = root.path().join(format!("hwmon{i}"));
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("name"), name).unwrap();
            fs::write(dir.join("temp1_input"), temp).unwrap();
        }
        let t = Thermometers::discover(root.path());
        assert_eq!(t.cpu[0].1.temperature(), Some(51.));
        assert_eq!(t.ram(false), Some(35.));
        assert_eq!(t.ram(true), Some(32.5));
    }

    #[test]
    fn tarjetas_no_consecutivas_y_sensores_asociados() {
        let root = tempfile::tempdir().unwrap();
        for (dir, vendor, temp) in [
            ("card1", "0x1002", "54000"),
            ("card3", "0x10de", "46000"),
            ("card1-HDMI-A-1", "0x1002", "83000"),
        ] {
            let path = root.path().join(dir).join("device");
            fs::create_dir_all(path.join("hwmon/hwmon8")).unwrap();
            fs::write(path.join("vendor"), vendor).unwrap();
            fs::write(path.join("hwmon/hwmon8/temp1_input"), temp).unwrap();
        }
        let cards = cards(root.path());
        assert_eq!(cards.len(), 2);
        assert_eq!(gpu_temp(&cards[0].path).unwrap().temperature(), Some(46.));
        assert_eq!(gpu_temp(&cards[1].path).unwrap().temperature(), Some(54.));
    }
}
