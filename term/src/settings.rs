//! Ajustes de la terminal.

use crate::grid::{self, SCHEMES};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;
use ui_kit::{
    egui::{self, Color32, vec2},
    settings::{Action, Panel, hint, section, switch},
};

pub const APP: &str = "term-rs";
pub const SIZES: std::ops::RangeInclusive<f32> = 8.0..=40.0;
const HISTORY: [usize; 4] = [1_000, 10_000, 50_000, 100_000];

#[derive(Serialize, Deserialize, PartialEq, Debug, Clone)]
#[serde(default)]
pub struct Config {
    /// Vacía, la de ancho fijo del sistema.
    pub font: String,
    pub size: f32,
    pub scheme: usize,
    pub history: usize,
    /// Ctrl+V pega. Sin él, le llega al programa.
    pub ctrl_v: bool,
    /// La lista de terminales, a la izquierda.
    pub list: bool,
    /// El historial de órdenes, a la derecha.
    pub commands: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { font: String::new(), size: 15.0, scheme: 0, history: 10_000, ctrl_v: true, list: true, commands: false }
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        Self::read(&ui_kit::config_path(APP, "config.toml"))
    }

    fn read(path: &Path) -> Result<Self> {
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        let mut config: Self = toml::from_str(&std::fs::read_to_string(path)?)?;
        if !config.size.is_finite() {
            config.size = Self::default().size;
        }
        config.size = config.size.clamp(*SIZES.start(), *SIZES.end());
        config.scheme = config.scheme.min(SCHEMES.len() - 1);
        config.history = config.history.min(HISTORY[HISTORY.len() - 1]);
        Ok(config)
    }

    /// Guarda lo que ha cambiado sin pasar por los ajustes, y solo eso: otra
    /// ventana puede haber cambiado lo demás.
    pub fn keep(&self, before: &Self) -> Result<()> {
        self.keep_at(&ui_kit::config_path(APP, "config.toml"), before)
    }

    fn keep_at(&self, path: &Path, before: &Self) -> Result<()> {
        if (self.size, self.list, self.commands) == (before.size, before.list, before.commands) {
            return Ok(());
        }
        let mut saved = Self::read(path)?;
        if self.size != before.size {
            saved.size = self.size;
        }
        if self.list != before.list {
            saved.list = self.list;
        }
        if self.commands != before.commands {
            saved.commands = self.commands;
        }
        ui_kit::write_config(path, &saved)
    }
}

pub struct Settings {
    panel: Panel,
    pub config: Config,
    families: Vec<String>,
}

pub enum Outcome {
    Open,
    Saved,
    Closed,
}

impl Settings {
    pub fn new(config: Config) -> Self {
        Self { panel: Panel::new(APP), config, families: grid::families() }
    }

    /// Deja los colores como estaban antes de abrirlo.
    pub fn cancel(&self, ctx: &egui::Context) {
        self.panel.cancel(ctx);
    }

    pub fn show(&mut self, ui: &mut egui::Ui) -> Outcome {
        let (c, families) = (&mut self.config, &self.families);
        let action = self.panel.show(ui, "Ajustes de la terminal", &["Texto", "Uso", "Apariencia"], false, |ui, tab| {
            if tab == 1 {
                section(ui, "Pegar");
                switch(ui, &mut c.ctrl_v, "Pegar también con Ctrl+V", "Si usas vim, apágalo: lo necesita para seleccionar en columna.");
                hint(ui, "Ctrl+Mayús+V, Mayús+Insert y el botón derecho pegan siempre.");
                section(ui, "Líneas que se recuerdan");
                let now = HISTORY.iter().position(|h| *h == c.history).unwrap_or(usize::MAX);
                if let Some(i) = ui_kit::tabs(ui, &["1.000", "10.000", "50.000", "100.000"], now) {
                    c.history = HISTORY[i];
                }
                hint(ui, "Por cada terminal. Cuantas más, más memoria: 10.000 líneas anchas llenas son unos 70 MB.");
                section(ui, "Atajos");
                for (keys, what) in SHORTCUTS {
                    ui.horizontal(|ui| {
                        let left = egui::Layout::left_to_right(egui::Align::Center);
                        ui.allocate_ui_with_layout(vec2(180.0, 20.0), left, |ui| {
                            ui.set_min_width(180.0);
                            ui.label(*keys);
                        });
                        hint(ui, *what);
                    });
                }
                return;
            }
            section(ui, "Letra");
            let name = |f: &str| if f.is_empty() { "La del sistema".to_string() } else { f.to_string() };
            egui::ComboBox::from_id_salt("letra").selected_text(name(&c.font)).width(260.0).show_ui(ui, |ui| {
                for family in std::iter::once(&String::new()).chain(families) {
                    ui.selectable_value(&mut c.font, family.clone(), name(family));
                }
            });
            section(ui, "Tamaño");
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut c.size, SIZES).step_by(1.0).fixed_decimals(0));
            });
            hint(ui, "También con Ctrl y la rueda, o Ctrl y + o −. Ctrl+0 vuelve al normal.");
            section(ui, "Colores de los programas");
            if let Some(i) = ui_kit::tabs(ui, &SCHEMES.map(|s| s.0), c.scheme) {
                c.scheme = i;
            }
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().min(420.0), 40.0), egui::Sense::hover());
            for (i, [red, green, blue]) in SCHEMES[c.scheme].1.into_iter().enumerate() {
                let size = vec2(r.width() / 8.0, 20.0);
                let at = r.min + vec2((i % 8) as f32 * size.x, (i / 8) as f32 * size.y);
                let sample = egui::Rect::from_min_size(at, size).shrink(1.5);
                ui.painter().rect_filled(sample, 4.0, Color32::from_rgb(red, green, blue));
            }
            hint(ui, "Los usan ls, git y los demás. El fondo y el texto se eligen en Apariencia.");
        });
        match action {
            Action::Save => {
                self.panel.saved(ui_kit::write_config(&ui_kit::config_path(APP, "config.toml"), &self.config));
                Outcome::Saved
            }
            Action::Close => Outcome::Closed,
            Action::None => Outcome::Open,
        }
    }
}

const SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+Mayús+T", "Terminal nueva, en la misma carpeta"),
    ("Ctrl+Mayús+W", "Cerrar la terminal"),
    ("Ctrl+Mayús+D o E", "Partir a la derecha o abajo"),
    ("Ctrl+Mayús+flechas", "Pasar a la que está al lado"),
    ("Ctrl+Mayús+S", "Guardarla, con su nombre y su carpeta"),
    ("Ctrl+Tab", "Terminal siguiente; con Mayús, la anterior"),
    ("Ctrl+Mayús+L", "Mostrar u ocultar la lista"),
    ("Ctrl+Mayús+R", "Cambiarle el nombre; también con doble clic en la lista"),
    ("Ctrl+Mayús+H", "Historial: buscar una orden y pegarla"),
    ("Ctrl+Mayús+F", "Buscar en lo que ha salido"),
    ("Ctrl+Mayús+C", "Copiar lo seleccionado"),
    ("Mayús+Re Pág / Av Pág", "Subir y bajar"),
    ("Mayús con el ratón", "Seleccionar dentro de un programa"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guardar_solo_lo_cambiado_y_leer_valores_raros() {
        let path = std::env::temp_dir().join(format!("term-ajustes-{}.toml", std::process::id()));
        let before = Config::default();
        ui_kit::write_config(&path, &Config { font: "Otra".into(), ..Config::default() }).unwrap();
        Config { size: 20.0, ..before.clone() }.keep_at(&path, &before).unwrap();
        let saved = Config::read(&path).unwrap();
        assert_eq!((saved.font.as_str(), saved.size, saved.list), ("Otra", 20.0, true));
        std::fs::write(&path, "size = 900.0\nscheme = 77\nhistory = 99999999").unwrap();
        let odd = Config::read(&path).unwrap();
        assert_eq!((odd.size, odd.scheme, odd.history), (40.0, 1, 100_000));
        std::fs::remove_file(path).unwrap();
    }
}
