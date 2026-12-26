//! Atajo de teclado global de COSMIC: leerlo, cambiarlo y elegirlo en una ventana.
//!
//! COSMIC guarda los atajos propios en un archivo RON que vuelve a leer al
//! cambiar. Se edita como texto para no tocar las demás entradas.

use crate::palette;
use crate::egui;
use anyhow::{Context, Result};
use std::{fs, io::ErrorKind, path::PathBuf};

const APP: &str = "com.system76.CosmicSettings.Shortcuts";
const DEFAULTS: &str = "/usr/share/cosmic/com.system76.CosmicSettings.Shortcuts/v1/defaults";
/// Nombre en el archivo y nombre visible.
const MODIFIERS: [(&str, &str); 4] = [("Super", "Super"), ("Ctrl", "Ctrl"), ("Alt", "Alt"), ("Shift", "Mayús")];
const NAMED: [(&str, &str); 8] = [
    ("ntilde", "Ñ"),
    ("Print", "Impr Pant"),
    ("Insert", "Insert"),
    ("Home", "Inicio"),
    ("End", "Fin"),
    ("Prior", "Re Pág"),
    ("Next", "Av Pág"),
    ("space", "Espacio"),
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shortcut {
    /// En el orden de [`MODIFIERS`].
    pub(crate) modifiers: [bool; 4],
    pub(crate) key: String,
}

impl Shortcut {
    /// Una letra sin modificador dejaría de poder escribirse.
    fn usable(&self) -> bool {
        if self.key.is_empty() || self.key == "Escape" {
            return false;
        }
        if self.modifiers[..3].contains(&true) {
            return true;
        }
        // El teclado numérico también escribe con Bloq Num, aunque el
        // símbolo de nivel cero sea de navegación (KP_End, KP_Insert…).
        if self.key.starts_with("dead_") || self.key.starts_with("KP_") || self.key == "Multi_key" {
            return false;
        }
        let Some(xkb) = xkbcommon_dl::xkbcommon_option() else { return false };
        let Ok(name) = std::ffi::CString::new(self.key.as_str()) else { return false };
        // SAFETY: nombre terminado en NUL, y símbolo comprobado antes de convertirlo.
        unsafe {
            let sym = (xkb.xkb_keysym_from_name)(name.as_ptr(), xkbcommon_dl::xkb_keysym_flags::XKB_KEYSYM_NO_FLAGS);
            sym != 0 && matches!((xkb.xkb_keysym_to_utf32)(sym), 0..=31 | 127)
        }
    }

    fn same_binding(&self, other: &Self) -> bool {
        self.modifiers == other.modifiers && canonical(&self.key).eq_ignore_ascii_case(canonical(&other.key))
    }

    fn label(&self) -> String {
        let mut parts: Vec<&str> =
            MODIFIERS.iter().zip(self.modifiers).filter(|(_, on)| *on).map(|((_, name), _)| *name).collect();
        let key = key_label(&self.key);
        parts.push(&key);
        parts.join("+")
    }
}

/// XKB acepta alias como Prior y Page_Up para el mismo símbolo.
fn canonical(key: &str) -> &str {
    match key {
        "Page_Up" => "Prior",
        "Page_Down" => "Next",
        _ => key,
    }
}

fn key_label(key: &str) -> String {
    let key = canonical(key);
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
    start: usize,
    comma: Option<usize>,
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
                let mut e = entry(text, part)?;
                e.comma = comma.then_some(inner[i].0);
                out.push(e);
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
        shortcut.key =
            binding[i..].iter().find_map(|(_, _, t)| if let Token::Text(s) = t { Some(s.clone()) } else { None })?;
    }
    let command = match action {
        [(_, _, Token::Word(w)), (_, _, Token::Sign('(')), (_, _, Token::Text(s)), ..] if w == "Spawn" => {
            Some(s.clone())
        }
        _ => None,
    };
    let end = part.last()?.1;
    Some(Entry {
        start: part[0].0,
        comma: None,
        source: text[part[0].0..end].trim_end(),
        shortcut,
        action: text[action.first()?.0..end].trim_end().to_owned(),
        command,
    })
}

/// Mismo archivo con `command` en `shortcut`, en lugar de lo que hubiera ahí.
fn replace(text: &str, shortcut: &Shortcut, command: &str, name: &str) -> Option<String> {
    let modifiers: Vec<&str> =
        MODIFIERS.iter().zip(shortcut.modifiers).filter(|(_, on)| *on).map(|((m, _), _)| *m).collect();
    let binding = format!(
        "(\n        modifiers: [{}],\n        key: {:?},\n        description: Some({name:?}),\n    ): Spawn({command:?})",
        modifiers.join(", "),
        shortcut.key
    );
    // Editar solo los intervalos afectados. Conservar comentarios, espacios
    // y la coma opcional de la última entrada.
    let mut out = text.to_owned();
    let mut replaced = false;
    for e in parse(text)?.into_iter().rev() {
        let same_key = e.shortcut.same_binding(shortcut);
        if same_key || e.command.as_deref() == Some(command) {
            let range = e.start..e.start + e.source.len();
            if replaced {
                if let Some(comma) = e.comma {
                    out.remove(comma);
                }
                out.replace_range(range, "");
            } else {
                out.replace_range(range, &binding);
                replaced = true;
            }
        }
    }
    if !replaced {
        let open = tokens(text)?.first()?.1;
        out.insert_str(open, &format!("\n    {binding},\n"));
    }
    Some(out)
}

/// Qué hace ya esa combinación, si no es `command`.
fn taken(text: &str, shortcut: &Shortcut, command: &str) -> Option<String> {
    let e = parse(text)?.into_iter().find(|e| e.shortcut.same_binding(shortcut))?;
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
fn store(old: &str, new: &str) -> Result<()> {
    let path = path()?;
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
    pub(crate) detecting: bool,
    pub(crate) extra_keys: Option<Vec<String>>,
    /// Atajo ocupado que se ha avisado: el siguiente clic lo sustituye.
    warned: Option<(Shortcut, String)>,
    pending: bool,
    message: Option<(bool, String)>,
}

impl ShortcutEditor {
    pub fn new(command: &'static str, name: &'static str, suggested_key: &str) -> Self {
        Self::with_modifiers(command, name, suggested_key, [true, false, false, false])
    }

    /// Sugerencia para una orden sin asignar. Orden: Super, Ctrl, Alt, Mayús.
    pub fn with_modifiers(
        command: &'static str,
        name: &'static str,
        suggested_key: &str,
        modifiers: [bool; 4],
    ) -> Self {
        let current = load().ok().and_then(|text| {
            parse(&text)?.into_iter().find(|e| e.command.as_deref() == Some(command)).map(|e| e.shortcut)
        });
        let message = current.as_ref().map(|s| (true, format!("Ahora se abre con {}.", s.label())));
        let suggested = Shortcut { modifiers, key: suggested_key.into() };
        Self {
            command,
            name,
            detecting: false,
            extra_keys: None,
            edited: current.unwrap_or(suggested),
            warned: None,
            pending: false,
            message,
        }
    }

    /// Solo COSMIC guarda los atajos de una forma que se pueda cambiar desde aquí.
    pub fn available() -> bool {
        std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_uppercase().contains("COSMIC"))
    }

    pub(crate) fn add_keys(&mut self, mut extra: Vec<String>) {
        let standard: std::collections::HashSet<_> = keys().collect();
        extra.retain(|k| !standard.contains(k) && k != "Escape");
        extra.sort();
        extra.dedup();
        self.extra_keys = Some(extra);
    }

    pub(crate) fn detected(&mut self, shortcut: Shortcut) {
        self.detecting = false;
        if shortcut.key == "Escape" {
            return;
        }
        self.warned = None;
        if shortcut.usable() {
            self.edited = shortcut;
            self.pending = true;
            self.message = None;
        } else {
            self.message = Some((false, "Añade Super, Ctrl o Alt a esa tecla.".into()));
        }
    }

    pub fn confirming(&self) -> bool {
        self.warned.is_some()
    }

    pub fn cancel_detection(&mut self) {
        self.detecting = false;
    }

    /// Valida todos los cambios antes de escribir una única copia de seguridad.
    pub fn save_pending(editors: &mut [Self]) -> Result<()> {
        if editors.iter().any(|e| e.detecting) {
            anyhow::bail!("Termina la detección o pulsa Esc.");
        }
        if !editors.iter().any(|e| e.pending) {
            return Ok(());
        }
        let old = load()?;
        let defaults = fs::read_to_string(DEFAULTS).unwrap_or_default();
        let mut new = old.clone();
        let mut warnings = Vec::new();
        for (i, editor) in editors.iter().enumerate().filter(|(_, e)| e.pending) {
            let s = &editor.edited;
            if !s.usable() {
                anyhow::bail!("{}: añade Super, Ctrl o Alt.", editor.name);
            }
            if let Some(other) = editors[..i].iter().find(|e| e.pending && e.edited.same_binding(s)) {
                anyhow::bail!("{} y {} tienen el mismo atajo.", other.name, editor.name);
            }
            let own = parse(&old)
                .context("No se entiende el archivo de atajos de COSMIC")?
                .iter()
                .any(|e| e.shortcut.same_binding(s));
            if let Some(other) = taken(if own { &old } else { &defaults }, s, editor.command) {
                warnings.push((i, (s.clone(), other)));
            }
            new = replace(&new, s, editor.command, editor.name)
                .context("No se entiende el archivo de atajos de COSMIC")?;
        }
        if warnings.iter().any(|(i, conflict)| editors[*i].warned.as_ref() != Some(conflict)) {
            let mut messages = Vec::new();
            for (i, (key, action)) in warnings {
                messages.push(format!("{} ya se usa para «{action}».", key.label()));
                editors[i].warned = Some((key, action));
            }
            anyhow::bail!("{} Pulsa «Sustituir» para confirmar.", messages.join(" "));
        }
        if new != old {
            store(&old, &new)?;
        }
        for editor in editors {
            editor.pending = false;
            editor.warned = None;
            editor.message = None;
        }
        Ok(())
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.controls(ui, true);
    }

    pub fn form_fields(&mut self, ui: &mut egui::Ui) {
        self.controls(ui, false);
    }

    fn controls(&mut self, ui: &mut egui::Ui, standalone: bool) {
        if self.detecting {
            ui.label("Pulsa la combinación. Esc cancela la detección.");
            ui.small("Si el escritorio la intercepta, cancela y elígela en la lista.");
            if ui.button("Cancelar").clicked() {
                self.detecting = false;
            }
            return;
        }
        let before = self.edited.clone();
        ui.horizontal(|ui| {
            for ((_, name), on) in MODIFIERS.iter().zip(&mut self.edited.modifiers) {
                ui.checkbox(on, *name);
            }
            egui::ComboBox::from_id_salt(self.command)
                .width(90.0)
                .height(220.0)
                .selected_text(key_label(&self.edited.key))
                .show_ui(ui, |ui| {
                    for key in keys().chain(self.extra_keys.iter().flatten().cloned()) {
                        let label = key_label(&key);
                        if ui.selectable_value(&mut self.edited.key, key, label).clicked() {
                            self.pending = true;
                        }
                    }
                });
        });
        ui.add_space(6.0);
        if before != self.edited {
            self.pending = true;
            self.warned = None;
            self.message = None;
        }
        ui.horizontal(|ui| {
            if ui.button("Detectar").clicked() {
                self.detecting = true;
            }
            if standalone && ui.button(if self.confirming() { "Sustituir" } else { "Cambiar atajo" }).clicked() {
                self.pending = true;
                self.message = Some(match Self::save_pending(std::slice::from_mut(self)) {
                    Ok(()) => (true, format!("Hecho: {}.", self.edited.label())),
                    Err(e) => (false, format!("{e:#}")),
                });
            } else if !standalone && self.pending {
                ui.small("Atajo pendiente de guardar");
            }
        });
        if let Some((ok, text)) = &self.message {
            let color = if *ok { palette().muted } else { palette().highlight };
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
        assert_eq!(e[2].action, "Disable");
        assert!(new.contains("// (modifiers: [Super], key: \"x\"): Close,"));
        assert_eq!((&e[1].shortcut, e[1].command.as_deref()), (&super_v, Some("clip-rs toggle")));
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
    fn cancelar_o_rechazar_no_cambia_el_atajo() {
        let mut editor = ShortcutEditor {
            command: "prueba",
            name: "Prueba",
            edited: sc([false; 4], "Print"),
            detecting: true,
            extra_keys: None,
            warned: None,
            pending: false,
            message: None,
        };
        editor.detected(sc([false; 4], "Escape"));
        assert!(!editor.detecting && editor.message.is_none());
        for key in ["ntilde", "comma", "dead_acute", "Farsi_0", "space", "a", "KP_End"] {
            editor.detecting = true;
            editor.detected(sc([false; 4], key));
            assert!(!editor.detecting && matches!(editor.message, Some((false, _))), "{key}");
            assert_eq!(editor.edited.key, "Print");
        }
        let combo = sc([false, true, false, false], "ntilde");
        editor.detected(combo.clone());
        assert_eq!(editor.edited, combo);
    }

    #[test]
    fn re_pag_se_llama_igual_con_sus_dos_nombres() {
        assert_eq!((key_label("Prior"), key_label("Page_Up")), ("Re Pág".into(), "Re Pág".into()));
        assert_eq!(key_label("Next"), "Av Pág");
    }

    #[test]
    fn no_deja_atajos_que_impidan_escribir() {
        assert!(!sc([false, false, false, true], "a").usable());
        assert!(sc([false; 4], "Print").usable() && sc([false; 4], "F9").usable());
        assert!(!sc([false; 4], "f").usable());
    }
}
