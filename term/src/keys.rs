//! Lo que se le manda al programa por cada tecla y cada gesto del ratón.

use alacritty_terminal::term::TermMode;
use ui_kit::egui::{Key, Modifiers};

/// Lo que no llega como texto.
pub fn key(key: Key, m: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    let code = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    let letter = |c: char| match code {
        1 if mode.contains(TermMode::APP_CURSOR) => format!("\x1bO{c}"),
        1 => format!("\x1b[{c}"),
        _ => format!("\x1b[1;{code}{c}"),
    };
    let first = |c: char| if code == 1 { format!("\x1bO{c}") } else { format!("\x1b[1;{code}{c}") };
    let tilde = |n: u8| if code == 1 { format!("\x1b[{n}~") } else { format!("\x1b[{n};{code}~") };
    let escaped = |s: &str| if m.alt { format!("\x1b{s}") } else { s.into() };
    Some(
        match key {
            Key::Enter => escaped("\r"),
            Key::Backspace => escaped(if m.ctrl { "\x08" } else { "\x7f" }),
            Key::Tab if m.shift => "\x1b[Z".into(),
            Key::Tab => escaped("\t"),
            Key::Escape => escaped("\x1b"),
            Key::ArrowUp => letter('A'),
            Key::ArrowDown => letter('B'),
            Key::ArrowRight => letter('C'),
            Key::ArrowLeft => letter('D'),
            Key::Home => letter('H'),
            Key::End => letter('F'),
            Key::Insert => tilde(2),
            Key::Delete => tilde(3),
            Key::PageUp => tilde(5),
            Key::PageDown => tilde(6),
            Key::F1 => first('P'),
            Key::F2 => first('Q'),
            Key::F3 => first('R'),
            Key::F4 => first('S'),
            Key::F5 => tilde(15),
            Key::F6 => tilde(17),
            Key::F7 => tilde(18),
            Key::F8 => tilde(19),
            Key::F9 => tilde(20),
            Key::F10 => tilde(21),
            Key::F11 => tilde(23),
            Key::F12 => tilde(24),
            Key::Space if m.ctrl => escaped("\0"),
            Key::Space if m.alt => "\x1b ".into(),
            _ => {
                let mut name = key.symbol_or_name().chars();
                let (Some(c), None) = (name.next(), name.next()) else { return None };
                match c {
                    'A'..='Z' | '[' | '\\' | ']' if m.ctrl => escaped(&((c as u8 & 0x1f) as char).to_string()),
                    // Como en xterm: Ctrl+- y Ctrl+/ deshacen en el shell.
                    '−' | '/' if m.ctrl => escaped("\x1f"),
                    _ if m.alt && !m.ctrl => format!("\x1b{}", if m.shift { c } else { c.to_ascii_lowercase() }),
                    _ => return None,
                }
            }
        }
        .into_bytes(),
    )
}

/// Un gesto del ratón para el programa que lo pide. `button`: 0 izquierdo,
/// 1 central, 2 derecho, 64 y 65 la rueda; con 32 más, moviéndose.
pub fn mouse(button: u8, pressed: bool, (column, row): (usize, usize), m: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    let code = button + 4 * m.shift as u8 + 8 * m.alt as u8 + 16 * m.ctrl as u8;
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed { 'M' } else { 'm' };
        return Some(format!("\x1b[<{code};{};{}{end}", column + 1, row + 1).into_bytes());
    }
    // La forma antigua no llega más allá de la columna 223.
    let place = |v: usize| u8::try_from(v + 33).ok();
    let code = if pressed { code } else { code | 3 };
    Some(vec![0x1b, b'[', b'M', code + 32, place(column)?, place(row)?])
}

/// Un texto pegado, sin códigos de control: lo copiado de una web no puede dar
/// órdenes ni salirse de las marcas con las que se envuelve.
pub fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    let text: String = text.chars().filter(|c| !c.is_control() || matches!(c, '\r' | '\t')).collect();
    if mode.contains(TermMode::BRACKETED_PASTE) { format!("\x1b[200~{text}\x1b[201~") } else { text }.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pressed(k: Key, m: Modifiers) -> String {
        String::from_utf8(key(k, m, TermMode::NONE).unwrap()).unwrap()
    }

    #[test]
    fn teclas_con_y_sin_modificadores() {
        let (none, ctrl, alt, shift) = (Modifiers::NONE, Modifiers::CTRL, Modifiers::ALT, Modifiers::SHIFT);
        for (k, m, want) in [
            (Key::ArrowUp, none, "\x1b[A"),
            (Key::ArrowRight, ctrl, "\x1b[1;5C"),
            (Key::Delete, none, "\x1b[3~"),
            (Key::Delete, shift, "\x1b[3;2~"),
            (Key::F1, none, "\x1bOP"),
            (Key::F5, ctrl, "\x1b[15;5~"),
            (Key::C, ctrl, "\x03"),
            (Key::B, alt, "\x1bb"),
            (Key::Backspace, alt, "\x1b\x7f"),
            (Key::Tab, shift, "\x1b[Z"),
            (Key::Minus, ctrl | shift, "\x1f"),
        ] {
            assert_eq!(pressed(k, m), want, "{k:?} {m:?}");
        }
        assert_eq!(key(Key::ArrowUp, none, TermMode::APP_CURSOR).unwrap(), b"\x1bOA");
        // Las letras sueltas llegan como texto.
        assert!(key(Key::A, none, TermMode::NONE).is_none());
        assert!(key(Key::Space, none, TermMode::NONE).is_none());
    }

    #[test]
    fn raton_nuevo_y_antiguo() {
        let m = Modifiers::NONE;
        assert_eq!(mouse(0, true, (4, 9), m, TermMode::SGR_MOUSE).unwrap(), b"\x1b[<0;5;10M");
        assert_eq!(mouse(0, false, (4, 9), m, TermMode::SGR_MOUSE).unwrap(), b"\x1b[<0;5;10m");
        assert_eq!(mouse(0, true, (0, 0), m, TermMode::NONE).unwrap(), b"\x1b[M !!");
        assert!(mouse(0, true, (300, 0), m, TermMode::NONE).is_none());
    }

    #[test]
    fn lo_pegado_no_puede_dar_ordenes() {
        assert_eq!(paste("a\nb\r\nc\td", TermMode::NONE), b"a\rb\rc\td");
        assert_eq!(paste("x\x1b[201~\x03y", TermMode::BRACKETED_PASTE), b"\x1b[200~x[201~y\x1b[201~");
    }
}
