//! Diferencias de contadores acumulados, con el tiempo real entre lecturas.
use super::Counter;
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Default, Debug, serde::Serialize, PartialEq)]
pub struct Rates {
    pub download_mbps: f32,
    pub upload_mbps: f32,
}

impl Rates {
    fn between(old: [u64; 2], new: [u64; 2], elapsed: Duration) -> Option<Self> {
        if elapsed.is_zero() {
            return None;
        }
        let mbps = |bytes: u64| (bytes as f64 * 8e-6 / elapsed.as_secs_f64()) as f32;
        Some(Self {
            download_mbps: mbps(new[0].checked_sub(old[0])?),
            upload_mbps: mbps(new[1].checked_sub(old[1])?),
        })
    }
}

pub fn format_rate(rate: Option<f32>) -> String {
    match rate {
        None => "—".into(),
        Some(0.) => "0".into(),
        Some(v) if v < 0.01 => "<0,01".into(),
        Some(v) if v < 10. => format!("{v:.2}").replace('.', ","),
        Some(v) if v < 100. => format!("{v:.1}").replace('.', ","),
        Some(v) => format!("{v:.0}"),
    }
}

struct Link {
    name: String,
    counters: [Counter; 2],
    previous: Option<([u64; 2], Instant)>,
}
impl Link {
    fn read(&mut self, now: Instant) -> Option<Rates> {
        let prev = self.previous.take();
        // La resta se hace en enteros para conservar diferencias pequeñas
        // aunque la tarjeta lleve semanas transmitiendo.
        let read = |f: &Counter| f.read(&mut [0; 64])?.trim().parse::<u64>().ok();
        let data = [read(&self.counters[0])?, read(&self.counters[1])?];
        self.previous = Some((data, now));
        let (old, t) = prev?;
        Rates::between(old, data, now.duration_since(t))
    }
}

#[derive(Default)]
pub struct Network {
    links: Vec<Link>,
    refresh: Option<Instant>,
}

impl Network {
    fn discover(&mut self, root: &Path) {
        let mut links = Vec::new();
        for entry in fs::read_dir(root).into_iter().flatten().flatten() {
            let path = entry.path();
            // Excluir loopback, puentes, túneles y pares virtuales.
            if !path.join("device").exists() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let stats = path.join("statistics");
            if let (Some(rx), Some(tx)) = (
                Counter::open(stats.join("rx_bytes")),
                Counter::open(stats.join("tx_bytes")),
            ) {
                let previous = self
                    .links
                    .iter()
                    .find(|l| l.name == name)
                    .and_then(|l| l.previous);
                links.push(Link {
                    name,
                    counters: [rx, tx],
                    previous,
                });
            }
        }
        self.links = links;
    }

    pub fn reset(&mut self) {
        for link in &mut self.links {
            link.previous = None;
        }
    }

    pub fn sample(&mut self) -> Option<Rates> {
        let now = Instant::now();
        if self.refresh.is_none_or(|t| now >= t) {
            self.discover(Path::new("/sys/class/net"));
            self.refresh = Some(now + Duration::from_secs(30));
        }
        self.links
            .iter_mut()
            .filter_map(|l| l.read(now))
            .reduce(|a, b| Rates {
                download_mbps: a.download_mbps + b.download_mbps,
                upload_mbps: a.upload_mbps + b.upload_mbps,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bits_decimales_y_tiempo_real() {
        let base = 1u64 << 50;
        assert_eq!(
            Rates::between(
                [base, base],
                [base + 1_500_000, base + 187_500],
                Duration::from_millis(1500)
            ),
            Some(Rates {
                download_mbps: 8.,
                upload_mbps: 1.
            })
        );
        assert_eq!(Rates::between([0, 5], [1, 1], Duration::from_secs(1)), None);
        assert_eq!(Rates::between([0, 0], [1, 1], Duration::ZERO), None);
    }
    #[test]
    fn no_duplica_tuneles_ni_mezcla_pausas() {
        let root = tempfile::tempdir().unwrap();
        for name in ["eth0", "wifi0", "tun0", "lo"] {
            let dir = root.path().join(name);
            if name == "eth0" || name == "wifi0" {
                fs::create_dir_all(dir.join("device")).unwrap();
            }
            fs::create_dir_all(dir.join("statistics")).unwrap();
            fs::write(dir.join("statistics/rx_bytes"), "500").unwrap();
            fs::write(dir.join("statistics/tx_bytes"), "100").unwrap();
        }
        let mut net = Network::default();
        net.discover(root.path());
        assert_eq!(net.links.len(), 2);
        let start = Instant::now();
        assert_eq!(net.links[0].read(start), None);
        assert_eq!(
            net.links[0].read(start + Duration::from_secs(1)),
            Some(Rates::default())
        );
        net.reset();
        assert_eq!(net.links[0].read(start + Duration::from_secs(2)), None);
    }
}
