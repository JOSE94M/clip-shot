use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::Path;
use ui_kit::{
    egui,
    settings::{Action, Panel, error, hint, number, section, switch},
};

const SOUNDS: [&str; 3] = ["alarm-clock-elapsed", "bell", "complete"];
#[derive(Serialize, Deserialize, PartialEq, Debug, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub enabled: bool,
    pub sound: usize,
    pub minutes: i64,
    pub seconds: i64,
}
impl Default for Config {
    fn default() -> Self {
        Self { enabled: true, sound: 0, minutes: 5, seconds: 300 }
    }
}
impl Config {
    pub fn load() -> Result<Self> {
        let path = ui_kit::config_path("clock-rs", "config.toml");
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        Self::read(&path)
    }
    fn read(path: &Path) -> Result<Self> {
        let config: Self = toml::from_str(&std::fs::read_to_string(path)?)?;
        ensure!(
            config.sound < SOUNDS.len() && (1..=1440).contains(&config.minutes) && (1..=3600).contains(&config.seconds),
            "Ajustes de aviso fuera de rango."
        );
        Ok(config)
    }
    pub fn file(&self) -> String {
        format!("/usr/share/sounds/freedesktop/stereo/{}.oga", SOUNDS[self.sound])
    }
}
pub struct Settings {
    pub panel: Panel,
    config: Config,
    minutes: String,
    seconds: String,
}
impl Settings {
    pub fn new(config: Config) -> Self {
        Self {
            panel: Panel::new("clock-rs"),
            minutes: config.minutes.to_string(),
            seconds: config.seconds.to_string(),
            config,
        }
    }
    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let c = &mut self.config;
        let mut test = None;
        let action = self.panel.show(ui, "Ajustes del reloj", &["Avisos", "Apariencia"], false, |ui, _| {
            section(ui, "Sonido");
            switch(ui, &mut c.enabled, "Hacer sonar los avisos", "Si lo desactivas, solo se mostrará la ventana.");
            if let Some(i) = ui_kit::tabs(ui, &["Alarma", "Campana", "Final"], c.sound) {
                c.sound = i;
            }
            if !Path::new(&c.file()).is_file() {
                error(ui, "Falta este sonido de sound-theme-freedesktop.");
            }
            if ui.button("Probar sonido").clicked() {
                test = Some(crate::ring::preview(&c.file()));
            }
            section(ui, "Duración");
            number(ui, "Segundos de sonido", &mut self.seconds, 3600);
            hint(ui, "Después, el aviso sigue visible en silencio.");
            section(ui, "Posponer");
            number(ui, "Minutos hasta el siguiente aviso", &mut self.minutes, 1440);
            if let Ok(n) = self.minutes.parse::<u16>() {
                hint(ui, format!("El botón mostrará «{n} min más»."));
            }
        });
        if let Some(result) = test {
            self.panel.message = result.err().map(|e| e.to_string()).unwrap_or_default();
        }
        match action {
            Action::Close => return true,
            Action::Save => {
                let result = (|| {
                    let Some(minutes) = self.minutes.parse().ok().filter(|v| (1..=1440).contains(v)) else {
                        self.panel.tab = 0;
                        anyhow::bail!("Revisa los minutos.")
                    };
                    let Some(seconds) = self.seconds.parse().ok().filter(|v| (1..=3600).contains(v)) else {
                        self.panel.tab = 0;
                        anyhow::bail!("Revisa los segundos.")
                    };
                    c.minutes = minutes;
                    c.seconds = seconds;
                    Config::load()?;
                    ui_kit::write_config(&ui_kit::config_path("clock-rs", "config.toml"), c)
                })();
                self.panel.saved(result);
            }
            _ => {}
        }
        false
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guardar_y_reabrir() {
        let path = std::env::temp_dir().join(format!("clock-settings-{}.toml", std::process::id()));
        let c = Config { minutes: 12, seconds: 30, sound: 2, enabled: false };
        ui_kit::write_config(&path, &c).unwrap();
        assert_eq!(Config::read(&path).unwrap(), c);
        std::fs::write(&path, "minutes = 0").unwrap();
        assert!(Config::read(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
