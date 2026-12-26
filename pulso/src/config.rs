use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, time::Duration};

pub const METRICS: [&str; 3] = ["CPU", "GPU", "RAM"];
pub const RATE: [u64; 5] = [500, 1000, 2000, 5000, 10000];
pub const SPAN: [u64; 3] = [60, 300, 900];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub tema: Option<String>,
    pub orden: [usize; 3],
    pub descarga: bool,
    pub subida: bool,
    pub color_descarga: String,
    pub color_subida: String,
    pub uso: [bool; 3],
    pub temperatura: [bool; 3],
    pub colores: [String; 3],
    pub texto: String,
    pub fondo: String,
    pub alerta: String,
    pub limites_c: [u8; 3],
    pub intervalo_ms: u64,
    pub historial_s: u64,
    pub grafica_temperatura: bool,
    pub fahrenheit: bool,
    pub ram_gib: bool,
    pub ram_media: bool,
    pub gpu: u32,
    pub iconos: bool,
    pub etiquetas: bool,
    pub minigraficas: bool,
    pub separadores: bool,
    pub fuente: u8,
    pub espacio: u8,
    pub opacidad: u8,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            tema: None,
            orden: [0, 1, 2],
            descarga: true,
            subida: true,
            color_descarga: "#7CB9FF".into(),
            color_subida: "#FD98CA".into(),
            uso: [true; 3],
            temperatura: [true; 3],
            colores: ["#59E2C2", "#B69BFF", "#FFB566"].map(str::to_string),
            texto: "#F4F5FA".into(),
            fondo: "#14161F".into(),
            alerta: "#FF717B".into(),
            limites_c: [85, 85, 65],
            intervalo_ms: 1000,
            historial_s: 60,
            grafica_temperatura: false,
            fahrenheit: false,
            ram_gib: false,
            ram_media: false,
            gpu: 0,
            iconos: true,
            etiquetas: false,
            minigraficas: true,
            separadores: true,
            fuente: 13,
            espacio: 10,
            opacidad: 0,
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        ui_kit::config_path("pulso-rs", "config.toml")
    }

    pub fn load() -> Result<Self> {
        let raw = match fs::read_to_string(Self::path()) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        let config: Self = toml::from_str(&raw).context("No se pudo leer config.toml")?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.tema
                .as_ref()
                .is_none_or(|name| ui_kit::PRESETS.iter().any(|(label, _)| label == name)),
            "Tema de ventana desconocido"
        );
        let mut order = self.orden;
        order.sort();
        ensure!(order == [0, 1, 2], "El orden debe contener 0, 1 y 2");
        ensure!(
            self.visible().next().is_some() || self.descarga || self.subida,
            "El panel necesita al menos una lectura"
        );
        ensure!(
            RATE.contains(&self.intervalo_ms) && SPAN.contains(&self.historial_s),
            "Intervalo o historial no admitido"
        );
        ensure!(
            (10..=18).contains(&self.fuente) && self.espacio <= 24 && self.opacidad <= 100,
            "Tamaño, separación u opacidad fuera de rango"
        );
        ensure!(
            self.limites_c.iter().all(|n| (30..=110).contains(n)) && self.gpu <= 15,
            "Umbral o GPU fuera de rango"
        );
        for s in self.colores.iter().chain([
            &self.texto,
            &self.fondo,
            &self.alerta,
            &self.color_descarga,
            &self.color_subida,
        ]) {
            ensure!(
                ui_kit::parse(s).is_some(),
                "Los colores deben tener el formato #RRGGBB"
            );
        }
        Ok(())
    }

    pub fn save(&self) -> Result<()> {
        self.validate()?;
        ui_kit::write_config(&Self::path(), self)
    }

    pub fn visible(&self) -> impl Iterator<Item = usize> + '_ {
        self.orden
            .into_iter()
            .filter(|&i| self.uso[i] || self.temperatura[i])
    }

    pub fn interval(&self) -> Duration {
        Duration::from_millis(self.intervalo_ms)
    }
    pub fn degrees(&self, c: f32) -> f32 {
        if self.fahrenheit { c * 1.8 + 32. } else { c }
    }
}
