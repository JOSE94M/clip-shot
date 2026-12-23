//! Pegado automático: Ctrl+V (o Ctrl+Mayús+V) con un teclado virtual.

use crate::State;
use anyhow::Result;
use rustix::fs::{MemfdFlags, memfd_create};
use std::{fs::File, io::Write, os::fd::AsFd, thread::sleep, time::Duration};
use wayland_client::{Connection, QueueHandle, delegate_noop, protocol::wl_seat::WlSeat};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};

/// Mapa mínimo: así «v» es «v» aunque el teclado real tenga otra distribución.
const KEYMAP: &str = r#"xkb_keymap {
xkb_keycodes "clip" { minimum = 8; maximum = 255; <LCTL> = 37; <LFSH> = 50; <AB04> = 55; };
xkb_types "clip" { include "complete" };
xkb_compatibility "clip" { include "complete" };
xkb_symbols "clip" {
    key <LCTL> { [ Control_L ] };
    key <LFSH> { [ Shift_L ] };
    key <AB04> { [ v, V ] };
    modifier_map Control { <LCTL> };
    modifier_map Shift { <LFSH> };
};
};
"#;

const CTRL: (u32, u32) = (29, 4);
const SHIFT: (u32, u32) = (42, 1);
const KEY_V: u32 = 47;

pub fn press_paste(
    conn: &Connection,
    manager: &ZwpVirtualKeyboardManagerV1,
    seat: &WlSeat,
    qh: &QueueHandle<State>,
    with_shift: bool,
) -> Result<()> {
    let kb = manager.create_virtual_keyboard(seat, qh, ());
    let mut file = File::from(memfd_create("keymap", MemfdFlags::CLOEXEC)?);
    file.write_all(KEYMAP.as_bytes())?;
    file.write_all(&[0])?;
    kb.keymap(1, file.as_fd(), KEYMAP.len() as u32 + 1);

    let held: &[(u32, u32)] = if with_shift { &[CTRL, SHIFT] } else { &[CTRL] };
    let mask = held.iter().fold(0, |m, k| m | k.1);
    let pause = || -> Result<()> {
        conn.flush()?;
        sleep(Duration::from_millis(8));
        Ok(())
    };
    pause()?;
    held.iter().for_each(|k| kb.key(0, k.0, 1));
    kb.modifiers(mask, 0, 0, 0);
    pause()?;
    kb.key(1, KEY_V, 1);
    pause()?;
    kb.key(2, KEY_V, 0);
    held.iter().for_each(|k| kb.key(3, k.0, 0));
    kb.modifiers(0, 0, 0, 0);
    pause()?;
    kb.destroy();
    conn.flush()?;
    Ok(())
}

delegate_noop!(State: ZwpVirtualKeyboardManagerV1);
delegate_noop!(State: ZwpVirtualKeyboardV1);
