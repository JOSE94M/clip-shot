//! Salida para otras barras. Un único lector persistente, sin contexto gráfico.
use crate::{
    Config, METRICS, Sample, Sensors,
    sensors::{Rates, format_rate},
};
use serde::Serialize;
use std::{
    io::{self, Write},
    time::Duration,
};

#[derive(Serialize)]
struct Metric {
    usage_percent: Option<f32>,
    temperature_c: Option<f32>,
    used_gib: Option<f32>,
    total_gib: Option<f32>,
}

#[derive(Serialize)]
struct Report {
    cpu: Metric,
    gpu: Metric,
    ram: Metric,
    network: Option<Rates>,
}

fn report(sample: Sample) -> Report {
    let [cpu, gpu, ram] = sample.devices.map(|s| Metric {
        usage_percent: s.usage,
        temperature_c: s.temp,
        used_gib: s.memory.map(|m| m.0),
        total_gib: s.memory.map(|m| m.1),
    });
    Report {
        cpu,
        gpu,
        ram,
        network: sample.network,
    }
}

#[derive(Serialize)]
struct Waybar {
    text: String,
    class: &'static str,
}

fn waybar(cfg: &Config, sample: Sample) -> Waybar {
    use std::fmt::Write;
    let mut text = String::with_capacity(150);
    let mut alert = false;
    for i in cfg.visible() {
        let r = sample.devices[i];
        if !text.is_empty() {
            text.push_str(if cfg.separadores { "  │  " } else { "   " });
        }
        let hot = cfg.temperatura[i] && r.temp.is_some_and(|t| t >= cfg.limites_c[i] as f32);
        alert |= hot;
        let color = if hot { &cfg.alerta } else { &cfg.colores[i] };
        let _ = write!(text, "<span foreground=\"{color}\">{}</span>", METRICS[i]);
        if cfg.uso[i] {
            if i == 2 && cfg.ram_gib {
                if let Some((u, _)) = r.memory {
                    let _ = write!(text, " {u:.1} GiB");
                } else {
                    text.push_str(" —");
                }
            } else if let Some(u) = r.usage {
                let _ = write!(text, " {u:.0}%");
            } else {
                text.push_str(" —");
            }
        }
        if cfg.temperatura[i] {
            if let Some(t) = r.temp {
                let _ = write!(
                    text,
                    " {:.0}°{}",
                    cfg.degrees(t),
                    if cfg.fahrenheit { 'F' } else { 'C' }
                );
            } else {
                text.push_str(" —");
            }
        }
    }
    if cfg.descarga || cfg.subida {
        if !text.is_empty() {
            text.push_str(if cfg.separadores { "  │  " } else { "   " });
        }
        for (show, arrow, color, rate) in [
            (
                cfg.descarga,
                "↓",
                &cfg.color_descarga,
                sample.network.map(|r| r.download_mbps),
            ),
            (
                cfg.subida,
                "↑",
                &cfg.color_subida,
                sample.network.map(|r| r.upload_mbps),
            ),
        ] {
            if show {
                let number = format_rate(rate).replace('<', "&lt;");
                let _ = write!(
                    text,
                    "<span foreground=\"{color}\">{arrow}</span> {number} "
                );
            }
        }
        text.push_str("Mb/s");
    }
    Waybar {
        text,
        class: if alert { "alerta" } else { "normal" },
    }
}

pub fn run(mode: &str) -> anyhow::Result<()> {
    let path = Config::path();
    let modified = || path.metadata().ok()?.modified().ok();
    let mut stamp = modified();
    let mut cfg = Config::load()?;
    let mut sensors = Sensors::new();
    let mut out = io::stdout().lock();
    let mut buf = Vec::with_capacity(512);
    sensors.sample(&cfg);
    std::thread::sleep(Duration::from_millis(250));
    loop {
        let sample = sensors.sample(&cfg);
        buf.clear();
        if mode == "--waybar" {
            serde_json::to_writer(&mut buf, &waybar(&cfg, sample))?;
        } else {
            serde_json::to_writer(&mut buf, &report(sample))?;
        }
        buf.push(b'\n');
        if let Err(e) = out.write_all(&buf).and_then(|_| out.flush()) {
            if e.kind() == io::ErrorKind::BrokenPipe {
                break;
            }
            return Err(e.into());
        }
        if mode == "--json" {
            break;
        }
        std::thread::sleep(cfg.interval());
        let next = modified();
        if stamp != next {
            stamp = next;
            if let Ok(updated) = Config::load() {
                cfg = updated;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn valores_ausentes_y_unidades() {
        let mut sample = Sample::default();
        sample.devices[2].memory = Some((1.5, 4.));
        sample.devices[2].temp = Some(70.);
        let json = serde_json::to_value(report(sample)).unwrap();
        assert!(json["gpu"]["usage_percent"].is_null());
        assert_eq!(json["ram"]["temperature_c"], 70.);
        let cfg = Config {
            orden: [2, 0, 1],
            descarga: false,
            subida: false,
            fahrenheit: true,
            ram_gib: true,
            uso: [true, false, true],
            temperatura: [false, false, true],
            ..Default::default()
        };
        let line = waybar(&cfg, sample);
        assert!(line.text.contains("1.5 GiB 158°F"));
        assert!(!line.text.contains("GPU"));
        assert!(line.text.ends_with('—'));
        assert_eq!(line.class, "alerta");
    }

    #[test]
    fn red_en_json_y_waybar() {
        let sample = Sample {
            network: Some(Rates {
                download_mbps: 6.25,
                upload_mbps: 0.002,
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(report(sample)).unwrap();
        assert_eq!(json["network"]["download_mbps"], 6.25);
        let mut cfg = Config {
            uso: [false; 3],
            temperatura: [false; 3],
            ..Default::default()
        };
        let line = waybar(&cfg, sample);
        assert!(line.text.contains("6,25") && line.text.contains("&lt;0,01 Mb/s"));
        cfg.subida = false;
        assert!(!waybar(&cfg, sample).text.contains("↑"));
    }
}
