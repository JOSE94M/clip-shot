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
/// Tamaños de los archivos, en tanto por ciento.
pub const ZOOMS: [u32; 7] = [80, 100, 125, 150, 200, 250, 300];
const ORDERS: [By; 4] = [By::Name, By::Kind, By::Size, By::Date];

#[derive(Serialize, Deserialize, PartialEq, Debug, Clone)]
#[serde(default)]
pub struct Config {
    pub hidden: bool,
    pub tiles: bool,
    pub sort: By,
    pub descending: bool,
    pub zoom: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self { hidden: false, tiles: true, sort: By::Name, descending: false, zoom: 100 }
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

    /// Guarda lo que ha cambiado sin pasar por los ajustes, y solo eso: otra
    /// ventana puede haber cambiado lo demás.
    pub fn keep(&self, before: &Self) -> Result<()> {
        self.keep_at(&ui_kit::config_path(APP, "config.toml"), before)
    }

    fn keep_at(&self, path: &Path, before: &Self) -> Result<()> {
        if (self.zoom, self.hidden) == (before.zoom, before.hidden) {
            return Ok(());
        }
        let mut saved = Self::read(path)?;
        if self.zoom != before.zoom {
            saved.zoom = self.zoom;
        }
        if self.hidden != before.hidden {
            saved.hidden = self.hidden;
        }
        ui_kit::write_config(path, &saved)
    }

    /// En qué tamaño de `ZOOMS` está, o el más parecido.
    pub fn zoom_step(&self) -> usize {
        (0..ZOOMS.len()).min_by_key(|i| ZOOMS[*i].abs_diff(self.zoom)).unwrap_or(1)
    }
}

pub struct Settings {
    panel: Panel,
    pub config: Config,
    /// Si las carpetas se abren aquí, y si se quiere que se abran.
    default: (bool, bool),
    /// Lo mismo con la ventana de elegir archivos, si está el paquete.
    chooser: Option<(bool, bool)>,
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
        Self { panel: Panel::new(APP), config, default: (ours, ours), chooser: desktop::chooses_files().map(|on| (on, on)), other: name.filter(|_| !ours) }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) -> Outcome {
        let (c, default, chooser) = (&mut self.config, &mut self.default.1, &mut self.chooser);
        let now = match &self.other {
            Some(name) => format!("Ahora las abre {name}. Apagarlo lo deja como estaba."),
            None => "Apagarlo lo deja como estaba.".into(),
        };
        let action = self.panel.show(ui, "Ajustes de archivos", &["Vista", "Sistema", "Apariencia"], false, |ui, tab| {
            if tab == 1 {
                section(ui, "Gestor predeterminado");
                switch(ui, default, "Abrir aquí las carpetas de otros programas", &now);
                hint(ui, "También «Mostrar en la carpeta» del navegador y de otras aplicaciones. Eso cambia la próxima vez que entres en tu sesión.");
                section(ui, "Elegir archivos");
                match chooser {
                    Some((_, on)) => {
                        switch(ui, on, "Elegir aquí los archivos de otros programas", "«Abrir», «Subir» y «Guardar como» del navegador y de otras aplicaciones.");
                        hint(ui, "Apagarlo vuelve a la ventana del escritorio. Al guardar se cierra la que haya abierta. Los programas con ventana propia siguen con la suya.");
                    }
                    None => hint(ui, "Para elegir aquí los archivos de otros programas, instala files-rs con su paquete."),
                }
                return;
            }
            section(ui, "Qué se ve");
            switch(ui, &mut c.tiles, "Fotos y vídeos en mosaico", "Si lo desactivas, salen en la lista como los demás.");
            switch(ui, &mut c.hidden, "Archivos ocultos", "Los que empiezan por un punto. También con el ojo de arriba o Ctrl+H.");
            section(ui, "Tamaño de los archivos");
            if let Some(i) = ui_kit::tabs(ui, &ZOOMS.map(|z| format!("{z} %")).each_ref().map(String::as_str), c.zoom_step()) {
                c.zoom = ZOOMS[i];
            }
            hint(ui, "También con Ctrl y la rueda, o Ctrl y + o −. Ctrl+0 vuelve al normal.");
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
                if let Some((was, on)) = self.chooser.filter(|(was, on)| was != on) {
                    result = result.and(desktop::set_chooser(on));
                    self.chooser = desktop::chooses_files().map(|now| (now, now)).or(Some((was, was)));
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
        let c = Config { hidden: true, tiles: false, sort: By::Size, descending: true, zoom: 150 };
        ui_kit::write_config(&path, &c).unwrap();
        assert_eq!(Config::read(&path).unwrap(), c);
        // Una ventana cambia el tamaño y otra, abierta antes, enseña los ocultos.
        let start = Config::default();
        Config { zoom: 80, ..start.clone() }.keep_at(&path, &start).unwrap();
        assert_eq!(Config::read(&path).unwrap(), Config { zoom: 80, ..c.clone() });
        Config { hidden: false, ..c.clone() }.keep_at(&path, &c).unwrap();
        assert_eq!(Config::read(&path).unwrap(), Config { zoom: 80, hidden: false, ..c });
        // De una versión anterior, o escrito a mano.
        std::fs::write(&path, "hidden = true").unwrap();
        assert_eq!(Config::read(&path).unwrap(), Config { hidden: true, ..Config::default() });
        assert_eq!([0, 100, 110, 9999].map(|zoom| ZOOMS[Config { zoom, ..Config::default() }.zoom_step()]), [80, 100, 100, 300]);
        std::fs::write(&path, "sort = \"inventado\"").unwrap();
        assert!(Config::read(&path).is_err());
        assert!(Config { zoom: 80, ..start.clone() }.keep_at(&path, &start).is_err(), "no se pisa lo que no se entiende");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
