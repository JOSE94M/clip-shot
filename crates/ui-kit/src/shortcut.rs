//! Atajo de teclado global de COSMIC: leerlo, cambiarlo y elegirlo en una ventana.
//!
//! COSMIC guarda los atajos propios en un archivo RON que vuelve a leer al
//! cambiar. Se edita como texto para no tocar las demás entradas.

use crate::{MUTED, egui};
use anyhow::{Context, Result};
use std::{fs, io::ErrorKind, path::PathBuf};

const APP: &str = "com.system76.CosmicSettings.Shortcuts";
const DEFAULTS: &str = "/usr/share/cosmic/com.system76.CosmicSettings.Shortcuts/v1/defaults";
/// Nombre en el archivo y nombre visible.
const MODIFIERS: [(&str, &str); 4] = [("Super", "Super"), ("Ctrl", "Ctrl"), ("Alt", "Alt"), ("Shift", "Mayús")];
const NAMED: [(&str, &str); 7] = [
    ("Print", "Impr Pant"),
    ("Insert", "Insert"),
    ("Home", "Inicio"),
    ("End", "Fin"),
    ("Page_Up", "Re Pág"),
    ("Page_Down", "Av Pág"),
    ("space", "Espacio"),
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shortcut {
    /// En el orden de [`MODIFIERS`].
    modifiers: [bool; 4],
    key: String,
}

impl Shortcut {
    /// Una letra sin modificador dejaría de poder escribirse.
    fn usable(&self) -> bool {
        let function = self.key.len() > 1 && self.key.starts_with('F');
        !self.key.is_empty() && (self.modifiers[..3].contains(&true) || function || matches!(&*self.key, "Print" | "Insert"))
    }

    fn label(&self) -> String {
        let mut parts: Vec<&str> =
            MODIFIERS.iter().zip(self.modifiers).filter(|(_, on)| *on).map(|((_, name), _)| *name).collect();
        let key = key_label(&self.key);
        parts.push(&key);
        parts.join("+")
    }
}

fn key_label(key: &str) -> String {
    NAMED.iter().find(|(k, _)| *k == key).map_or_else(|| key.to_uppercase(), |(_, name)| name.to_string())
}

fn keys() -> impl Iterator<Item = String> {
    let plain = ('a'..='z').chain('0'..='9').map(String::from);
    plain.chain((1..=12).map(|n| format!("F{n}"))).chain(NAMED.iter().map(|(k, _)| k.to_string()))
}

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    Text(String),
    Sign(char),
}

struct Entry<'a> {
    source: &'a str,
    shortcut: Shortcut,
    action: String,
    /// Orden que lanza, si es de ese tipo.
    command: Option<String>,
}

/// Separa el texto en piezas con su posición. `None` si algo no cuadra.
fn tokens(text: &str) -> Option<Vec<(usize, usize, Token)>> {
    let mut out = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if c.is_whitespace() {
            continue;
        }
        if c == '/' {
            match chars.next()?.1 {
                '/' => while chars.next_if(|(_, c)| *c != '\n').is_some() {},
                // Los comentarios de bloque no se usan aquí: mejor no tocar.
                _ => return None,
            }
            continue;
        }
        let token = if c == '"' {
            let mut s = String::new();
            loop {
                match chars.next()?.1 {
                    '"' => break,
                    '\\' => s.push(chars.next()?.1),
                    c => s.push(c),
                }
            }
            Token::Text(s)
        } else if c.is_alphanumeric() || c == '_' {
            let mut s = String::from(c);
            while let Some((_, c)) = chars.next_if(|(_, c)| c.is_alphanumeric() || matches!(c, '_' | '.')) {
                s.push(c);
            }
            Token::Word(s)
        } else {
            Token::Sign(c)
        };
        out.push((start, chars.peek().map_or(text.len(), |(i, _)| *i), token));
    }
    Some(out)
}

fn parse(text: &str) -> Option<Vec<Entry<'_>>> {
    let all = tokens(text)?;
    let [(_, _, Token::Sign('{')), inner @ .., (_, _, Token::Sign('}'))] = all.as_slice() else { return None };
    let (mut out, mut depth, mut from) = (Vec::new(), 0i32, 0);
    for (i, (_, _, t)) in inner.iter().enumerate() {
        match t {
            Token::Sign('(' | '[' | '{') => depth += 1,
            Token::Sign(')' | ']' | '}') => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return None;
        }
        let comma = depth == 0 && *t == Token::Sign(',');
        if comma || i + 1 == inner.len() {
            let part = &inner[from..if comma { i } else { i + 1 }];
            if !part.is_empty() {
                out.push(entry(text, part)?);
            }
            from = i + 1;
        }
    }
    (depth == 0).then_some(out)
}

/// `(modifiers: [Super], key: "v", …): Spawn("orden")`
fn entry<'a>(text: &'a str, part: &[(usize, usize, Token)]) -> Option<Entry<'a>> {
    let mut depth = 0;
    let split = part.iter().position(|(_, _, t)| {
        match t {
            Token::Sign('(' | '[') => depth += 1,
            Token::Sign(')' | ']') => depth -= 1,
            _ => {}
        }
        depth == 0 && *t == Token::Sign(':')
    })?;
    let (binding, action) = (&part[..split], &part[split + 1..]);
    let field = |name: &str| binding.iter().position(|(_, _, t)| matches!(t, Token::Word(w) if w == name));
    let mut shortcut = Shortcut::default();
    if let Some(i) = field("modifiers") {
        for (_, _, t) in binding[i..].iter().take_while(|(_, _, t)| *t != Token::Sign(']')) {
            if let Token::Word(w) = t
                && let Some(n) = MODIFIERS.iter().position(|(m, _)| m == w)
            {
                shortcut.modifiers[n] = true;
            }
        }
    }
    if let Some(i) = field("key") {
        shortcut.key = binding[i..].iter().find_map(|(_, _, t)| if let Token::Text(s) = t { Some(s.clone()) } else { None })?;
    }
    let command = match action {
        [(_, _, Token::Word(w)), (_, _, Token::Sign('(')), (_, _, Token::Text(s)), ..] if w == "Spawn" => Some(s.clone()),
        _ => None,
    };
    let end = part.last()?.1;
    Some(Entry {
        source: text[part[0].0..end].trim_end(),
        shortcut,
        action: text[action.first()?.0..end].trim_end().to_owned(),
        command,
    })
}

/// Mismo archivo con `command` en `shortcut`, en lugar de lo que hubiera ahí.
fn replace(text: &str, shortcut: &Shortcut, command: &str, name: &str) -> Option<String> {
    let mut out = String::from("{\n");
    for e in parse(text)? {
        let same_key = e.shortcut.modifiers == shortcut.modifiers && e.shortcut.key.eq_ignore_ascii_case(&shortcut.key);
        if !same_key && e.command.as_deref() != Some(command) {
            out += &format!("    {},\n", e.source);
        }
    }
    let modifiers: Vec<&str> =
        MODIFIERS.iter().zip(shortcut.modifiers).filter(|(_, on)| *on).map(|((m, _), _)| *m).collect();
    out += &format!(
        "    (\n        modifiers: [{}],\n        key: {:?},\n        description: Some({name:?}),\n    ): Spawn({command:?}),\n}}",
        modifiers.join(", "),
        shortcut.key
    );
    Some(out)
}

/// Qué hace ya esa combinación, si no es `command`.
fn taken(text: &str, shortcut: &Shortcut, command: &str) -> Option<String> {
    let e = parse(text)?.into_iter().find(|e| {
        e.shortcut.modifiers == shortcut.modifiers && e.shortcut.key.eq_ignore_ascii_case(&shortcut.key)
    })?;
    (e.command.as_deref() != Some(command)).then(|| e.command.unwrap_or(e.action))
}

fn path() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))
        .context("falta HOME")?;
    Ok(base.join("cosmic").join(APP).join("v1/custom"))
}

fn load() -> Result<String> {
    match fs::read_to_string(path()?) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok("{}".into()),
        other => Ok(other?),
    }
}

/// Guarda el atajo y deja una copia del archivo anterior en `custom.bak`.
fn store(shortcut: &Shortcut, command: &str, name: &str) -> Result<()> {
    let (path, old) = (path()?, load()?);
    let new = replace(&old, shortcut, command, name).context("no se entiende el archivo de atajos de COSMIC")?;
    let dir = path.parent().context("ruta sin carpeta")?;
    fs::create_dir_all(dir)?;
    // Fuera de «v1»: ahí COSMIC toma cada archivo por un ajuste.
    fs::write(dir.with_file_name("custom.bak"), old)?;
    let temp = dir.with_file_name("custom.new");
    fs::write(&temp, new)?;
    Ok(fs::rename(temp, path)?)
}

/// Controles para elegir el atajo que lanza una orden.
pub struct ShortcutEditor {
    command: &'static str,
    name: &'static str,
    edited: Shortcut,
    /// Atajo ocupado que se ha avisado: el siguiente clic lo sustituye.
    warned: Option<Shortcut>,
    message: Option<(bool, String)>,
}

impl ShortcutEditor {
    pub fn new(command: &'static str, name: &'static str, suggested_key: &str) -> Self {
        let current = load().ok().and_then(|text| {
            parse(&text)?.into_iter().find(|e| e.command.as_deref() == Some(command)).map(|e| e.shortcut)
        });
        let message = current.as_ref().map(|s| (true, format!("Ahora se abre con {}.", s.label())));
        let suggested = Shortcut { modifiers: [true, false, false, false], key: suggested_key.into() };
        Self { command, name, edited: current.unwrap_or(suggested), warned: None, message }
    }

    /// Solo COSMIC guarda los atajos de una forma que se pueda cambiar desde aquí.
    pub fn available() -> bool {
        std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_uppercase().contains("COSMIC"))
    }

    fn save(&mut self) {
        let s = self.edited.clone();
        if !s.usable() {
            self.message = Some((false, "Añade Super, Ctrl o Alt a esa tecla.".into()));
            return;
        }
        let custom = load().unwrap_or_default();
        let defaults = fs::read_to_string(DEFAULTS).unwrap_or_default();
        let taken = taken(&custom, &s, self.command).or_else(|| {
            // Uno propio ya tapa al de fábrica.
            let own = parse(&custom)?.iter().any(|e| e.shortcut == s);
            if own { None } else { taken(&defaults, &s, self.command) }
        });
        if let (Some(other), true) = (taken, self.warned.as_ref() != Some(&s)) {
            self.message = Some((false, format!("{} ya se usa para «{other}». Pulsa otra vez para sustituirlo.", s.label())));
            self.warned = Some(s);
            return;
        }
        self.warned = None;
        self.message = Some(match store(&s, self.command, self.name) {
            Ok(()) => (true, format!("Hecho: {}.", s.label())),
            Err(e) => (false, format!("No se ha podido cambiar: {e:#}")),
        });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for ((_, name), on) in MODIFIERS.iter().zip(&mut self.edited.modifiers) {
                ui.checkbox(on, *name);
            }
            egui::ComboBox::from_id_salt(self.command)
                .width(90.0)
                .height(220.0)
                .selected_text(key_label(&self.edited.key))
                .show_ui(ui, |ui| {
                    for key in keys() {
                        let label = key_label(&key);
                        ui.selectable_value(&mut self.edited.key, key, label);
                    }
                });
        });
        ui.add_space(6.0);
        let sure = self.warned.as_ref() == Some(&self.edited);
        if ui.button(if sure { "Sustituir" } else { "Cambiar atajo" }).clicked() {
            self.save();
        }
        if let Some((ok, text)) = &self.message {
            let color = if *ok { MUTED } else { egui::Color32::from_rgb(255, 135, 135) };
            ui.add_space(4.0);
            ui.label(egui::RichText::new(text).small().color(color));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"{
    (
        modifiers: [
            Ctrl,
        ],
        key: "p",
        description: Some("con key: \"v\", dentro"),
    ): Spawn("flameshot gui --clipboard"),
    // (modifiers: [Super], key: "x"): Close,
    (modifiers: [Super], key: "v"): Spawn("copyq toggle"),
    (modifiers: [Super, Shift]): Disable,
}"#;

    fn sc(modifiers: [bool; 4], key: &str) -> Shortcut {
        Shortcut { modifiers, key: key.into() }
    }

    #[test]
    fn sustituye_solo_la_combinacion_elegida() {
        let super_v = sc([true, false, false, false], "v");
        assert_eq!(taken(FILE, &super_v, "clip-rs toggle").as_deref(), Some("copyq toggle"));
        let new = replace(FILE, &super_v, "clip-rs toggle", "Historial").unwrap();
        let e = parse(&new).unwrap();
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].source, parse(FILE).unwrap()[0].source);
        assert_eq!(e[1].action, "Disable");
        assert_eq!((&e[2].shortcut, e[2].command.as_deref()), (&super_v, Some("clip-rs toggle")));
        assert_eq!(taken(&new, &super_v, "clip-rs toggle"), None);
        // Al cambiar de tecla, la anterior queda libre.
        let moved = replace(&new, &sc([false, true, true, false], "F5"), "clip-rs toggle", "Historial").unwrap();
        assert_eq!(parse(&moved).unwrap().len(), 3);
        assert_eq!(taken(&moved, &super_v, "otra"), None);
    }

    #[test]
    fn archivo_vacio_o_roto() {
        assert!(replace("{}", &sc([true, false, false, false], "v"), "x", "y").is_some());
        for bad in ["", "{(key: \"v\"", "{ /* */ }", "{ ) }", "{ \"sin cerrar }"] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn entiende_los_atajos_de_fabrica_si_estan() {
        if let Ok(text) = fs::read_to_string(DEFAULTS) {
            assert!(parse(&text).unwrap().len() > 20);
        }
    }

    #[test]
    fn no_deja_atajos_que_impidan_escribir() {
        assert!(!sc([false, false, false, true], "a").usable());
        assert!(sc([false; 4], "Print").usable() && sc([false; 4], "F9").usable());
        assert!(!sc([false; 4], "f").usable());
    }
}
