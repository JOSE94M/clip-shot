//! Traducción de teclas con libxkbcommon (cargada al vuelo) y teclas muertas.

use egui::Key;
use std::{ffi::CString, os::fd::OwnedFd, ptr};
use xkbcommon_dl::*;

pub struct Keyboard {
    ctx: *mut xkb_context,
    keymap: *mut xkb_keymap,
    state: *mut xkb_state,
    compose: *mut xkb_compose_state,
    super_down: bool,
    pub modifiers: egui::Modifiers,
}

pub struct Pressed {
    pub key: Option<Key>,
    pub text: Option<String>,
}

impl Keyboard {
    pub fn new(fd: OwnedFd, size: usize) -> Option<Self> {
        let xkb = xkbcommon_option()?;
        // SAFETY: el compositor entrega un descriptor con `size` bytes de
        // keymap terminado en NUL; se copia antes de pasarlo a xkbcommon.
        unsafe {
            let map = rustix::mm::mmap(
                ptr::null_mut(),
                size,
                rustix::mm::ProtFlags::READ,
                rustix::mm::MapFlags::PRIVATE,
                &fd,
                0,
            )
            .ok()?;
            let bytes = std::slice::from_raw_parts(map as *const u8, size);
            let text = CString::new(bytes.split(|b| *b == 0).next().unwrap_or_default());
            let _ = rustix::mm::munmap(map, size);
            let text = text.ok()?;

            let ctx = (xkb.xkb_context_new)(xkb_context_flags::XKB_CONTEXT_NO_FLAGS);
            let keymap = (xkb.xkb_keymap_new_from_string)(
                ctx,
                text.as_ptr(),
                xkb_keymap_format::XKB_KEYMAP_FORMAT_TEXT_V1,
                xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS,
            );
            if keymap.is_null() {
                (xkb.xkb_context_unref)(ctx);
                return None;
            }
            let state = (xkb.xkb_state_new)(keymap);
            Some(Self {
                ctx,
                keymap,
                state,
                compose: new_compose(ctx),
                super_down: false,
                modifiers: Default::default(),
            })
        }
    }

    pub fn update_modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        let xkb = xkbcommon_handle();
        // SAFETY: `state` es válido mientras exista `self`.
        unsafe {
            (xkb.xkb_state_update_mask)(self.state, depressed, latched, locked, 0, 0, group);
            let active = |name: &std::ffi::CStr| {
                (xkb.xkb_state_mod_name_is_active)(
                    self.state,
                    name.as_ptr(),
                    xkb_state_component::XKB_STATE_MODS_EFFECTIVE,
                ) > 0
            };
            self.super_down = active(c"Mod4");
            let ctrl = active(c"Control");
            self.modifiers =
                egui::Modifiers { alt: active(c"Mod1"), ctrl, shift: active(c"Shift"), mac_cmd: false, command: ctrl };
        }
    }

    /// Nivel base de la distribución activa, antes de Mayús, Bloq Mayús y compose.
    pub fn shortcut(&self, code: u32) -> Option<crate::shortcut::Shortcut> {
        let xkb = xkbcommon_handle();
        let key = code.checked_add(8)?;
        let mut syms = ptr::null();
        // SAFETY: el mapa conserva los símbolos durante la consulta. Solo se
        // lee el primero cuando xkb confirma que existe un único símbolo.
        let sym = unsafe {
            let group = (xkb.xkb_state_key_get_layout)(self.state, key);
            if (xkb.xkb_keymap_key_get_syms_by_level)(self.keymap, key, group, 0, &mut syms) != 1 {
                return None;
            }
            *syms
        };
        // No terminar la detección al pulsar un modificador.
        if matches!(sym, 0 | 0xffe1..=0xffee | 0xfe03 | 0xfe11 | 0xff7e) {
            return None;
        }
        // SAFETY: read_utf8 proporciona un búfer válido con su capacidad.
        let name = read_utf8(|buf, len| unsafe { (xkb.xkb_keysym_get_name)(sym, buf, len) })?;
        let m = self.modifiers;
        Some(crate::shortcut::Shortcut { modifiers: [self.super_down, m.ctrl, m.alt, m.shift], key: name })
    }

    /// Alternativa manual si el compositor reserva la combinación.
    pub fn shortcut_keys(&self) -> Vec<String> {
        let xkb = xkbcommon_handle();
        // SAFETY: el mapa pertenece a este teclado.
        let (min, max) =
            unsafe { ((xkb.xkb_keymap_min_keycode)(self.keymap), (xkb.xkb_keymap_max_keycode)(self.keymap)) };
        (min.max(8)..=max).filter_map(|code| self.shortcut(code - 8).map(|s| s.key)).collect()
    }

    pub fn repeats(&self, code: u32) -> bool {
        // SAFETY: `keymap` es válido mientras exista `self`.
        unsafe { (xkbcommon_handle().xkb_keymap_key_repeats)(self.keymap, code + 8) == 1 }
    }

    pub fn press(&mut self, code: u32) -> Pressed {
        let xkb = xkbcommon_handle();
        // SAFETY: `state` y `compose` son válidos mientras exista `self`.
        let (sym, mut text) = unsafe {
            let sym = (xkb.xkb_state_key_get_one_sym)(self.state, code + 8);
            let text = read_utf8(|buf, len| (xkb.xkb_state_key_get_utf8)(self.state, code + 8, buf, len));
            (sym, text)
        };
        if !self.compose.is_null() {
            let c = xkbcommon_compose_handle();
            // SAFETY: igual que arriba.
            unsafe {
                (c.xkb_compose_state_feed)(self.compose, sym);
                match (c.xkb_compose_state_get_status)(self.compose) {
                    xkb_compose_status::XKB_COMPOSE_COMPOSING => return Pressed { key: None, text: None },
                    xkb_compose_status::XKB_COMPOSE_COMPOSED => {
                        text = read_utf8(|buf, len| (c.xkb_compose_state_get_utf8)(self.compose, buf, len));
                        (c.xkb_compose_state_reset)(self.compose);
                        return Pressed { key: None, text };
                    }
                    xkb_compose_status::XKB_COMPOSE_CANCELLED => {
                        (c.xkb_compose_state_reset)(self.compose);
                        return Pressed { key: None, text: None };
                    }
                    _ => {}
                }
            }
        }
        let printable = !self.modifiers.ctrl && !self.modifiers.alt;
        let text = text.filter(|t| printable && !t.chars().any(char::is_control));
        Pressed { key: key_from_sym(sym), text }
    }

    pub fn key(&self, code: u32) -> Option<Key> {
        // SAFETY: `state` es válido mientras exista `self`.
        key_from_sym(unsafe { (xkbcommon_handle().xkb_state_key_get_one_sym)(self.state, code + 8) })
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        let xkb = xkbcommon_handle();
        // SAFETY: punteros propios, liberados una sola vez.
        unsafe {
            if !self.compose.is_null() {
                (xkbcommon_compose_handle().xkb_compose_state_unref)(self.compose);
            }
            (xkb.xkb_state_unref)(self.state);
            (xkb.xkb_keymap_unref)(self.keymap);
            (xkb.xkb_context_unref)(self.ctx);
        }
    }
}

unsafe fn new_compose(ctx: *mut xkb_context) -> *mut xkb_compose_state {
    let Some(c) = xkbcommon_compose_option() else { return ptr::null_mut() };
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_else(|| "C".into());
    let Ok(locale) = CString::new(locale) else { return ptr::null_mut() };
    // SAFETY: `ctx` es válido; la tabla se libera tras crear el estado, que
    // conserva su propia referencia.
    unsafe {
        let table = (c.xkb_compose_table_new_from_locale)(
            ctx,
            locale.as_ptr(),
            xkb_compose_compile_flags::XKB_COMPOSE_COMPILE_NO_FLAGS,
        );
        if table.is_null() {
            return ptr::null_mut();
        }
        let state = (c.xkb_compose_state_new)(table, xkb_compose_state_flags::XKB_COMPOSE_STATE_NO_FLAGS);
        (c.xkb_compose_table_unref)(table);
        state
    }
}

fn read_utf8(f: impl Fn(*mut std::ffi::c_char, usize) -> i32) -> Option<String> {
    let mut buf = [0u8; 64];
    let n = f(buf.as_mut_ptr().cast(), buf.len());
    if n <= 0 || n as usize >= buf.len() {
        return None;
    }
    String::from_utf8(buf[..n as usize].to_vec()).ok()
}

fn key_from_sym(sym: u32) -> Option<Key> {
    Some(match sym {
        0xff1b => Key::Escape,
        0xff0d | 0xff8d => Key::Enter,
        0xff09 | 0xfe20 => Key::Tab,
        0xff08 => Key::Backspace,
        0xffff | 0xff9f => Key::Delete,
        0xff63 | 0xff9e => Key::Insert,
        0xff50 | 0xff95 => Key::Home,
        0xff57 | 0xff9c => Key::End,
        0xff55 | 0xff9a => Key::PageUp,
        0xff56 | 0xff9b => Key::PageDown,
        0xff51 | 0xff96 => Key::ArrowLeft,
        0xff52 | 0xff97 => Key::ArrowUp,
        0xff53 | 0xff98 => Key::ArrowRight,
        0xff54 | 0xff99 => Key::ArrowDown,
        0x20 => Key::Space,
        0xffbe..=0xffc9 => return Key::from_name(&format!("F{}", sym - 0xffbd)),
        0x21..=0x7e => return Key::from_name(&(sym as u8 as char).to_ascii_uppercase().to_string()),
        0xffab => Key::Plus,
        0xffad => Key::Minus,
        0xffb0..=0xffb9 => return Key::from_name(&(sym - 0xffb0).to_string()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spanish() -> Keyboard {
        let xkb = xkbcommon_handle();
        let names = xkb_rule_names {
            layout: c"es".as_ptr(),
            rules: ptr::null(),
            model: ptr::null(),
            variant: ptr::null(),
            options: ptr::null(),
        };
        // SAFETY: distribución fija y punteros válidos hasta que Keyboard los libere.
        unsafe {
            let ctx = (xkb.xkb_context_new)(xkb_context_flags::XKB_CONTEXT_NO_FLAGS);
            assert!(!ctx.is_null());
            let keymap =
                (xkb.xkb_keymap_new_from_names)(ctx, &names, xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS);
            assert!(!keymap.is_null());
            let state = (xkb.xkb_state_new)(keymap);
            assert!(!state.is_null());
            Keyboard { ctx, keymap, state, compose: new_compose(ctx), super_down: false, modifiers: Default::default() }
        }
    }

    #[test]
    fn detecta_super_v_sin_confundir_el_modificador() {
        let mut kb = spanish();
        assert!(kb.shortcut(125).is_none());
        kb.update_modifiers(1 << 6, 0, 0, 0);
        let s = kb.shortcut(47).unwrap();
        assert_eq!(s.modifiers, [true, false, false, false]);
        assert_eq!(s.key, "v");
    }

    #[test]
    fn detecta_enie_y_signos_sin_mayusculas() {
        let mut kb = spanish();
        kb.update_modifiers(1 | 4 | 8, 0, 0, 0);
        let s = kb.shortcut(39).unwrap();
        assert_eq!(s.modifiers, [false, true, true, true]);
        assert_eq!(s.key, "ntilde");
        assert_eq!(kb.shortcut(51).unwrap().key, "comma");
        assert_eq!(kb.shortcut(40).unwrap().key, "dead_acute");
    }

    #[test]
    fn detecta_impr_pant_incluso_con_alt() {
        let mut kb = spanish();
        assert_eq!(kb.shortcut(99).unwrap().key, "Print");
        kb.update_modifiers(8, 0, 0, 0);
        assert_eq!(kb.shortcut(99).unwrap().key, "Print");
    }

    #[test]
    fn detecta_escape() {
        assert_eq!(spanish().shortcut(1).unwrap().key, "Escape");
    }
}
