//! Qué aplicación está activa: protocolo de COSMIC o, en Hyprland, Sway y
//! similares, wlr-foreign-toplevel.

use crate::State;
use cosmic_protocols::toplevel_info::v1::client::{
    zcosmic_toplevel_handle_v1::{self as cosmic_handle, ZcosmicToplevelHandleV1},
    zcosmic_toplevel_info_v1::{self as cosmic_info, ZcosmicToplevelInfoV1},
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, backend::ObjectId, event_created_child, globals::GlobalList,
};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1::{self as ext_handle, ExtForeignToplevelHandleV1},
    ext_foreign_toplevel_list_v1::{self as ext_list, ExtForeignToplevelListV1},
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self as wlr_handle, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self as wlr_manager, ZwlrForeignToplevelManagerV1},
};

pub type CosmicInfo = ZcosmicToplevelInfoV1;

/// Valor de «activated» en ambos protocolos.
const ACTIVATED: u32 = 2;

#[derive(Default)]
pub struct Toplevel {
    app_id: Option<String>,
    active: bool,
}

pub fn bind(globals: &GlobalList, qh: &QueueHandle<State>, st: &mut State) {
    if let Ok(info) = globals.bind::<ZcosmicToplevelInfoV1, _, _>(qh, 2..=3, ())
        && globals.bind::<ExtForeignToplevelListV1, _, _>(qh, 1..=1, ()).is_ok()
    {
        st.cosmic_info = Some(info);
        return;
    }
    let _ = globals.bind::<ZwlrForeignToplevelManagerV1, _, _>(qh, 1..=3, ());
}

fn is_active(state: &[u8]) -> bool {
    state.chunks_exact(4).any(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) == ACTIVATED)
}

impl State {
    fn update(&mut self, id: ObjectId, change: impl FnOnce(&mut Toplevel)) {
        let t = self.toplevels.entry(id).or_default();
        change(t);
        if t.active && t.app_id.is_some() {
            *self.focused.lock().unwrap() = t.app_id.clone();
        }
    }
}

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    fn event(
        st: &mut Self,
        _: &ExtForeignToplevelListV1,
        ev: ext_list::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let ext_list::Event::Toplevel { toplevel } = ev
            && let Some(info) = &st.cosmic_info
        {
            info.get_cosmic_toplevel(&toplevel, qh, toplevel.id());
        }
    }
    event_created_child!(State, ExtForeignToplevelListV1, [0 => (ExtForeignToplevelHandleV1, ())]);
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        st: &mut Self,
        h: &ExtForeignToplevelHandleV1,
        ev: ext_handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match ev {
            ext_handle::Event::AppId { app_id } => st.update(h.id(), |t| t.app_id = Some(app_id)),
            ext_handle::Event::Closed => {
                st.toplevels.remove(&h.id());
                h.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZcosmicToplevelInfoV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZcosmicToplevelInfoV1,
        _: cosmic_info::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
    event_created_child!(State, ZcosmicToplevelInfoV1, [0 => (ZcosmicToplevelHandleV1, ObjectId::null())]);
}

/// El dato asociado es el id de la ventana `ext` a la que corresponde.
impl Dispatch<ZcosmicToplevelHandleV1, ObjectId> for State {
    fn event(
        st: &mut Self,
        _: &ZcosmicToplevelHandleV1,
        ev: cosmic_handle::Event,
        ext: &ObjectId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let cosmic_handle::Event::State { state } = ev {
            st.update(ext.clone(), |t| t.active = is_active(&state));
        }
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwlrForeignToplevelManagerV1,
        _: wlr_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
    event_created_child!(State, ZwlrForeignToplevelManagerV1, [0 => (ZwlrForeignToplevelHandleV1, ())]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for State {
    fn event(
        st: &mut Self,
        h: &ZwlrForeignToplevelHandleV1,
        ev: wlr_handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match ev {
            wlr_handle::Event::AppId { app_id } => st.update(h.id(), |t| t.app_id = Some(app_id)),
            wlr_handle::Event::State { state } => st.update(h.id(), |t| t.active = is_active(&state)),
            wlr_handle::Event::Closed => {
                st.toplevels.remove(&h.id());
                h.destroy();
            }
            _ => {}
        }
    }
}
