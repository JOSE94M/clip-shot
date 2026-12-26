use anyhow::{Result, ensure};
use egui::Color32 as Color;
use serde::{Deserialize, Serialize};
use std::{cell::Cell, fs, path::PathBuf};

pub const PRESETS: [(&str, [&str; 4]); 5] = [
    ("Ciruela", ["#19161F", "#302A39", "#F8F3FF", "#C8A2FF"]),
    ("Cobre", ["#1C1715", "#342A26", "#FFF5EC", "#FFAF72"]),
    ("Cereza", ["#20141B", "#39232F", "#FFF1F6", "#FF8BAF"]),
    ("Grafito", ["#141416", "#29292D", "#F6F6F8", "#E0DFE5"]),
    ("Noche", ["#17161B", "#24232A", "#EEECF2", "#B7A6FF"]),
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Theme {
    pub colors: [String; 4],
}
impl Default for Theme {
    fn default() -> Self {
        Self::preset(0)
    }
}
pub fn parse(s: &str) -> Option<Color> {
    let digits = s.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(digits, 16).ok()?;
    Some(Color::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
}
fn luminance(c: Color) -> f32 {
    let linear = |x: u8| {
        let v = x as f32 / 255.;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}
fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
fn mix(a: Color, b: Color, t: u16) -> Color {
    let f = |x: u8, y: u8| ((x as u16 * (100 - t) + y as u16 * t) / 100) as u8;
    Color::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

#[derive(Clone, Copy, PartialEq)]
pub struct Palette {
    pub bg: Color,
    pub card: Color,
    pub text: Color,
    pub accent: Color,
    pub field: Color,
    pub hover: Color,
    pub border: Color,
    pub muted: Color,
    pub on_accent: Color,
    pub highlight: Color,
}
impl Theme {
    pub fn preset(index: usize) -> Self {
        Self { colors: PRESETS[index].1.map(String::from) }
    }
    pub fn palette(&self) -> Result<Palette> {
        let [Some(bg), Some(card), Some(text), Some(accent)] = self.colors.each_ref().map(|s| parse(s)) else {
            anyhow::bail!("Usa #RRGGBB en los cuatro colores.")
        };
        ensure!(luminance(bg) <= 0.18 && luminance(card) <= 0.18, "Elige un fondo y tarjetas más oscuros.");
        let base = if luminance(bg) > luminance(card) { bg } else { card };
        ensure!(
            luminance(text) > luminance(base) && contrast(text, base) >= 4.5,
            "El texto necesita un contraste de 4,5 con fondo y tarjetas."
        );
        let field = mix(bg, Color::BLACK, 28);
        let hover = (0..=10).rev().map(|t| mix(card, text, t)).find(|c| contrast(text, *c) >= 4.5).unwrap_or(card);
        let surface = if luminance(hover) > luminance(base) { hover } else { base };
        let readable = |source| {
            (0..=20)
                .map(|i| mix(source, text, i * 5))
                .find(|c| luminance(*c) > luminance(surface) && contrast(*c, surface) >= 4.5)
                .unwrap_or(text)
        };
        let on_accent = if contrast(Color::BLACK, accent) >= 4.5 { Color::BLACK } else { Color::WHITE };
        Ok(Palette {
            bg,
            card,
            text,
            accent,
            field,
            hover,
            border: mix(card, text, 25),
            muted: readable(mix(text, card, 30)),
            on_accent,
            highlight: readable(accent),
        })
    }
    pub fn activate(&self) -> Result<()> {
        let p = self.palette()?;
        ACTIVE.set(p);
        Ok(())
    }
    pub fn save(&self, app: &str) -> Result<()> {
        self.palette()?;
        write_config(&config_path(app, "theme.toml"), self)
    }
}
thread_local! {static ACTIVE:Cell<Palette>=Cell::new(Theme::default().palette().unwrap());}
pub fn palette() -> Palette {
    ACTIVE.get()
}
pub fn current_theme() -> Theme {
    let p = palette();
    Theme { colors: [p.bg, p.card, p.text, p.accent].map(|c| format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())) }
}
pub fn config_path(app: &str, file: &str) -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"))
        .join(app)
        .join(file)
}
pub fn write_config(path: &std::path::Path, value: &impl Serialize) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let data = toml::to_string_pretty(value)?;
    fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut file = fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&tmp)?;
    let result = file.write_all(data.as_bytes()).and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    Ok(result?)
}
pub fn load_theme(app: &str) {
    load_theme_or(app, Theme::default());
}
/// Como `load_theme`, con otros colores mientras no se elijan unos.
pub fn load_theme_or(app: &str, usual: Theme) {
    let result = (|| -> Result<()> {
        usual.activate()?;
        let path = config_path(app, "theme.toml");
        if path.try_exists()? {
            toml::from_str::<Theme>(&fs::read_to_string(path)?)?.activate()?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        eprintln!("Tema de fábrica: {e:#}");
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn colores_invalidos() {
        for bad in ["12", "#ñññ", "#12+456", "#FF00XX", "123456", "##123456"] {
            assert!(parse(bad).is_none());
        }
        let mut t = Theme::default();
        t.colors[2] = t.colors[1].clone();
        assert!(t.palette().is_err());
    }
    #[test]
    fn contraste() {
        for i in 0..PRESETS.len() {
            let mut t = Theme::preset(i);
            for accent in ["#000000", "#757575", "#FFFFFF", "#990011"] {
                t.colors[3] = accent.into();
                let p = t.palette().unwrap();
                for bg in [p.bg, p.card, p.field, p.hover] {
                    for fg in [p.text, p.highlight, p.muted] {
                        assert!(contrast(fg, bg) >= 4.5);
                    }
                }
                assert!(contrast(p.on_accent, p.accent) >= 4.5);
            }
        }
    }
    #[test]
    fn guardar_y_leer() {
        let path = std::env::temp_dir().join(format!("theme-{}.toml", std::process::id()));
        for i in 0..2 {
            let theme = Theme::preset(i);
            write_config(&path, &theme).unwrap();
            assert_eq!(toml::from_str::<Theme>(&fs::read_to_string(&path).unwrap()).unwrap(), theme);
        }
        fs::remove_file(path).unwrap();
    }
}
