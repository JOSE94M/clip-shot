#![forbid(unsafe_code)]
mod config;
mod output;
mod sensors;
mod theme;
mod view;
mod wayland;

use anyhow::Result;
use config::{Config, METRICS};
use sensors::{Sample, Sensors};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use ui_kit::{App, Placement, egui};

const ID: &str = "io.github.clipshot.Pulso";
const W: u32 = 448;
const H: u32 = 660;

struct Pulse {
    sensors: Sensors,
    config: Config,
    draft: Config,
    history: VecDeque<(Instant, Sample)>,
    last: Sample,
    due: Instant,
    settings: Option<usize>,
    paused: bool,
    message: Option<String>,
    close: bool,
}

impl Pulse {
    fn new() -> Result<Self> {
        let config = Config::load()?;
        theme::activate(config.tema.as_deref());
        let mut sensors = Sensors::new();
        let last = sensors.sample(&config);
        Ok(Self {
            sensors,
            draft: config.clone(),
            config,
            history: VecDeque::from([(Instant::now(), last)]),
            last,
            due: Instant::now() + Duration::from_millis(250),
            settings: None,
            paused: false,
            message: None,
            close: false,
        })
    }

    fn tick(&mut self, now: Instant) -> bool {
        if self.paused || now < self.due {
            return false;
        }
        if let Some(&(t, _)) = self.history.back()
            && now.duration_since(t) > self.config.interval().mul_f32(1.5)
        {
            // No interpolar durante una pausa ni computar su tráfico al volver.
            self.history
                .push_back((t + now.duration_since(t) / 2, Sample::default()));
            self.sensors.reset_deltas();
        }
        self.last = self.sensors.sample(&self.config);
        self.due = now + self.config.interval();
        while self
            .history
            .front()
            .is_some_and(|(t, _)| now.duration_since(*t) > Duration::from_secs(900))
        {
            self.history.pop_front();
        }
        self.history.push_back((now, self.last));
        true
    }

    fn cancel_settings(&mut self) {
        if self.settings.is_some() && self.draft.tema != self.config.tema {
            theme::activate(self.config.tema.as_deref());
        }
        self.settings = None;
        self.message = None;
    }

    fn apply(&mut self, cfg: Config) {
        if let Err(e) = cfg.save() {
            self.message = Some(format!("No se pudo guardar: {e}"));
            return;
        }
        if self.config.gpu != cfg.gpu || self.config.ram_media != cfg.ram_media {
            self.history.clear();
            self.due = Instant::now();
        } else {
            self.due = self.due.min(Instant::now() + cfg.interval());
        }
        self.config = cfg;
        self.message = None;
        self.settings = None;
    }
}

impl App for Pulse {
    fn finished(&self) -> bool {
        self.close
    }
    fn ui(&mut self, _: usize, ui: &mut egui::Ui) {
        self.tick(Instant::now());
        self.screen(ui);
        if !self.paused {
            ui.ctx()
                .request_repaint_after(self.due.saturating_duration_since(Instant::now()));
        }
    }
}

fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some(mode @ ("--stream" | "--waybar" | "--json")) => output::run(mode)?,
        Some("--check") => {
            let mut s = Sensors::new();
            let config = Config::load()?;
            s.sample(&config);
            std::thread::sleep(Duration::from_millis(500));
            let value = s.sample(&config);
            for (i, r) in value.devices.iter().enumerate() {
                let show = |v: Option<f32>| v.map_or("—".into(), |x| format!("{x:.1}"));
                println!(
                    "{} · {} · {} % · {} °C",
                    METRICS[i],
                    s.names[i],
                    show(r.usage),
                    show(r.temp)
                );
            }
            println!(
                "Red · Descarga {} Mb/s · Subida {} Mb/s",
                sensors::format_rate(value.network.map(|r| r.download_mbps)),
                sensors::format_rate(value.network.map(|r| r.upload_mbps))
            );
        }
        Some("--bench") => wayland::measure(Pulse::new()?)?,
        Some("--applet") => wayland::run(Pulse::new()?)?,
        None | Some("--window") => {
            let mut pulse = Pulse::new()?;
            ui_kit::run(
                &mut pulse,
                Placement::Toplevel {
                    title: "Pulso".into(),
                    app_id: format!("{ID}.Window"),
                    width: W,
                    height: H,
                },
                None,
            )?;
        }
        _ => anyhow::bail!(
            "Uso: pulso-rs [--window | --applet | --check | --json | --stream | --waybar | --bench]"
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
