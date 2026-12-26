//! Configuración de shot-rs: `~/.config/shot-rs/config.toml`.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Png,
    Jpeg,
    Webp,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpeg => "jpg",
            Format::Webp => "webp",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub save_dir: PathBuf,
    /// Plantilla con códigos de fecha (`%Y-%m-%d`), sin extensión.
    pub filename: String,
    pub format: Format,
    pub jpeg_quality: u8,
    /// Color inicial, en hexadecimal.
    pub color: String,
    pub stroke_width: f32,
    pub show_cursor: bool,
    pub magnifier: bool,
    /// Al guardar, copiar también al portapapeles.
    pub copy_on_save: bool,
    pub notify: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            save_dir: pictures_dir().join("Capturas"),
            filename: "Captura_%Y-%m-%d_%H-%M-%S".into(),
            format: Format::Png,
            jpeg_quality: 90,
            color: "#f03e3e".into(),
            stroke_width: 4.0,
            show_cursor: false,
            magnifier: true,
            copy_on_save: true,
            notify: true,
        }
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".config"))
}

/// Carpeta de imágenes del usuario, según `user-dirs.dirs`.
fn pictures_dir() -> PathBuf {
    let text = std::fs::read_to_string(config_home().join("user-dirs.dirs")).unwrap_or_default();
    parse_pictures(&text, &home()).unwrap_or_else(|| home().join("Pictures"))
}

fn parse_pictures(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text.lines().find_map(|l| l.trim().strip_prefix("XDG_PICTURES_DIR="))?.trim_matches('"');
    Some(match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    })
}

impl Config {
    pub fn path() -> PathBuf {
        config_home().join("shot-rs/config.toml")
    }

    pub fn load() -> Result<Self> {
        let path = Self::path();
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).with_context(|| format!("{} no es válido", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("no se puede leer {}", path.display())),
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        std::fs::create_dir_all(path.parent().context("ruta sin carpeta")?)?;
        std::fs::write(path, toml::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn valid_filename(&self) -> bool {
        use std::fmt::Write;
        let mut name = String::new();
        write!(name, "{}", chrono::Local::now().naive_local().format(&self.filename)).is_ok()
            && !name.trim().is_empty()
            && !name.contains(['/', '\0'])
            && name.len() + 1 + self.format.extension().len() <= 255
    }

    /// Ruta libre para una captura hecha ahora.
    pub fn new_path(&self) -> PathBuf {
        self.path_at(&chrono::Local::now().naive_local())
    }

    fn path_at(&self, now: &chrono::NaiveDateTime) -> PathBuf {
        use std::fmt::Write;
        let mut name = String::new();
        // Una plantilla mal escrita no debe impedir guardar.
        if write!(name, "{}", now.format(&self.filename)).is_err() || name.trim().is_empty() {
            name = now.format("Captura_%Y-%m-%d_%H-%M-%S").to_string();
        }
        let name = name.replace(['/', '\0'], "-");
        let ext = self.format.extension();
        let mut path = self.save_dir.join(format!("{name}.{ext}"));
        let mut n = 2;
        while path.exists() {
            path = self.save_dir.join(format!("{name}_{n}.{ext}"));
            n += 1;
        }
        path
    }

    pub fn rgb(&self) -> [u8; 3] {
        parse_hex(&self.color).unwrap_or([240, 62, 62])
    }
}

/// `#rrggbb` o `rrggbb`.
pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at() -> chrono::NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(3, 4, 5).unwrap()
    }

    #[test]
    fn plantilla_de_nombre() {
        let mut c = Config { save_dir: "/no-existe".into(), ..Config::default() };
        assert_eq!(c.path_at(&at()), Path::new("/no-existe/Captura_2026-01-02_03-04-05.png"));
        c.filename = "../../fuera/%d".into();
        assert_eq!(c.path_at(&at()), Path::new("/no-existe/..-..-fuera-02.png"));
        c.filename = "%Q".into();
        assert_eq!(c.path_at(&at()), Path::new("/no-existe/Captura_2026-01-02_03-04-05.png"));
    }

    #[test]
    fn hexadecimal_y_carpeta() {
        assert_eq!(parse_hex("#0a0B0c"), Some([10, 11, 12]));
        assert_eq!(parse_hex("ñññ"), None);
        let dirs = "# x\nXDG_PICTURES_DIR=\"$HOME/Imágenes\"\n";
        assert_eq!(parse_pictures(dirs, Path::new("/home/u")), Some("/home/u/Imágenes".into()));
    }

    #[test]
    fn configuracion_anterior_conserva_el_dibujo() {
        let old = r##"filename = "Foto_%Y"
color = "#db361e"
stroke_width = 8.0
format = "jpeg"
copy_on_save = false"##;
        let c: Config = toml::from_str(old).unwrap();
        assert_eq!(c.rgb(), [219, 54, 30]);
        assert_eq!(c.stroke_width, 8.);
        assert!(!c.copy_on_save);
        assert!(c.valid_filename());
        assert_eq!(toml::from_str::<Config>(&toml::to_string(&c).unwrap()).unwrap(), c);
        for name in ["", "%Q", "../x"] {
            assert!(!Config { filename: name.into(), ..c.clone() }.valid_filename());
        }
    }
}
