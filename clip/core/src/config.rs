use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Entradas que se guardan (las fijadas no cuentan).
    pub max_items: usize,
    /// Espacio total de las imágenes, en MB.
    pub max_total_mb: u64,
    /// Lo que supere este tamaño no se guarda, en MB.
    pub max_item_mb: u64,
    /// Pegar al pulsar Intro. Si es `false`, solo copia.
    pub auto_paste: bool,
    /// Abrir junto al cursor. Si es `false`, centrada.
    pub near_cursor: bool,
    /// Guardar también las contraseñas (ocultas en la lista).
    pub save_passwords: bool,
    /// Aplicaciones cuyo contenido se trata como contraseña (parte de su app_id).
    pub password_apps: Vec<String>,
    /// Aplicaciones de las que no se guarda nada (parte de su app_id).
    pub excluded_apps: Vec<String>,
    /// Aplicaciones que pegan con Ctrl+Mayús+V (parte de su app_id).
    pub terminals: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        let list = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
        Self {
            max_items: 500,
            max_total_mb: 500,
            max_item_mb: 50,
            auto_paste: true,
            near_cursor: true,
            save_passwords: true,
            password_apps: list(&["keepassxc", "bitwarden", "1password", "org.gnome.seahorse", "protonpass"]),
            excluded_apps: Vec::new(),
            terminals: list(&["term", "konsole", "kitty", "alacritty", "foot", "ghostty", "ptyxis", "console"]),
        }
    }
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(fallback))
        .join("clip-rs")
}

pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
}

pub fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share")
}

impl Config {
    pub fn path() -> PathBuf {
        config_dir().join("config.toml")
    }

    /// Lee la configuración; si no existe, la crea con los valores de fábrica.
    pub fn load() -> Result<Self> {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &std::path::Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).with_context(|| format!("{} no es válido", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let config = Self::default();
                std::fs::create_dir_all(path.parent().context("Ruta sin carpeta")?)?;
                std::fs::write(path, toml::to_string_pretty(&config)?)?;
                Ok(config)
            }
            Err(e) => Err(e).with_context(|| format!("no se puede leer {}", path.display())),
        }
    }

    fn matches(list: &[String], app: Option<&str>) -> bool {
        let Some(app) = app.map(str::to_lowercase) else { return false };
        list.iter().any(|x| !x.is_empty() && app.contains(&x.to_lowercase()))
    }

    pub fn is_excluded(&self, app: Option<&str>) -> bool {
        Self::matches(&self.excluded_apps, app)
    }

    pub fn is_password_app(&self, app: Option<&str>) -> bool {
        Self::matches(&self.password_apps, app)
    }

    pub fn is_terminal(&self, app: Option<&str>) -> bool {
        Self::matches(&self.terminals, app)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_parcial_completa_con_valores_de_fabrica() {
        let c: Config = toml::from_str("max_items = 10").unwrap();
        assert_eq!(c, Config { max_items: 10, ..Config::default() });
        assert!(toml::from_str::<Config>("errata = 1").is_err());
    }

    #[test]
    fn reconoce_excluidas_y_terminales() {
        let c = Config::default();
        assert!(c.is_password_app(Some("org.keepassxc.KeePassXC")));
        assert!(c.is_terminal(Some("com.system76.CosmicTerm")));
        assert!(!c.is_password_app(Some("firefox")));
        assert!(!c.is_password_app(None));
    }
}
