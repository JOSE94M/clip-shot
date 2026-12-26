//! Ajustes de la aplicación.

use crate::{desktop, folder::By};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;
use ui_kit::{
    egui,
    settings::{Action, Panel, hint, section, switch},
};

pub const APP: &str = "files-rs";
const ORDERS: [By; 4] = [By::Name, By::Kind, By::Size, By::Date];

#[derive(Serialize, Deserialize, PartialEq, Debug, Clone)]
#[serde(default)]
pub struct Config {
    pub hidden: bool,
    pub tiles: bool,
    pub sort: By,
    pub descending: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { hidden: false, tiles: true, sort: By::Name, descending: false }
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
        Ok(toml::from_str(&std::fs::read_to_string(path)?)?)
    }
}

pub struct Settings {
    panel: Panel,
    pub config: Config,
    /// Si las carpetas se abren aquí, y si se quiere que se abran.
    default: (bool, bool),
    /// Quién las abre ahora, si no es files-rs.
    other: Option<String>,
}

pub enum Outcome {
    Open,
    Saved,
    Closed,
}

impl Settings {
    pub fn new(config: Config) -> Self {
        let (ours, name) = desktop::opens_folders();
        Self { panel: Panel::new(APP), config, default: (ours, ours), other: name.filter(|_| !ours) }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) -> Outcome {
        let (c, default) = (&mut self.config, &mut self.default.1);
        let now = match &self.other {
            Some(name) => format!("Ahora las abre {name}. Apagarlo lo deja como estaba."),
            None => "Apagarlo lo deja como estaba.".into(),
        };
        let action = self.panel.show(ui, "Ajustes de archivos", &["Vista", "Sistema", "Apariencia"], false, |ui, tab| {
            if tab == 1 {
                section(ui, "Gestor predeterminado");
                switch(ui, default, "Abrir aquí las carpetas de otros programas", &now);
                hint(ui, "También «Mostrar en la carpeta» del navegador y de otras aplicaciones. Eso cambia la próxima vez que entres en tu sesión.");
                return;
            }
            section(ui, "Qué se ve");
            switch(ui, &mut c.tiles, "Fotos y vídeos en mosaico", "Si lo desactivas, salen en la lista como los demás.");
            switch(ui, &mut c.hidden, "Archivos ocultos", "Los que empiezan por un punto. También con Ctrl+H.");
            section(ui, "Orden al abrir la ventana");
            let now = ORDERS.iter().position(|o| *o == c.sort).unwrap_or(0);
            if let Some(i) = ui_kit::tabs(ui, &["Nombre", "Tipo", "Tamaño", "Fecha"], now) {
                c.sort = ORDERS[i];
            }
            switch(ui, &mut c.descending, "Al revés", "De la Z a la A, lo más grande o lo más nuevo primero.");
            hint(ui, "Pulsar el título de una columna cambia el orden hasta que cierres la ventana.");
        });
        match action {
            Action::Close => Outcome::Closed,
            Action::Save => {
                let mut result = ui_kit::write_config(&ui_kit::config_path(APP, "config.toml"), &self.config);
                if self.default.0 != self.default.1 {
                    result = result.and(desktop::set_default(self.default.1));
                    let (ours, name) = desktop::opens_folders();
                    (self.default, self.other) = ((ours, ours), name.filter(|_| !ours));
                }
                self.panel.saved(result);
                Outcome::Saved
            }
            Action::None => Outcome::Open,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guardar_y_reabrir() {
        let dir = crate::test_dir("ajustes");
        let path = dir.join("config.toml");
        assert_eq!(Config::read(&path).unwrap(), Config::default());
        let c = Config { hidden: true, tiles: false, sort: By::Size, descending: true };
        ui_kit::write_config(&path, &c).unwrap();
        assert_eq!(Config::read(&path).unwrap(), c);
        std::fs::write(&path, "sort = \"inventado\"").unwrap();
        assert!(Config::read(&path).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
