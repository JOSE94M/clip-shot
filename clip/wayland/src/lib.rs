//! Portapapeles en Wayland mediante data-control (ext o wlr), con la
//! aplicación activa y el pegado por teclado virtual.

mod data_control;
mod paste;
mod toplevel;

use anyhow::{Context, Result, bail};
use clip_core::{ClipEvent, ClipboardBackend, Provider};
use data_control::{Control, Device, Offer};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle,
    backend::ObjectId,
    delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry::WlRegistry, wl_seat::WlSeat},
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;

/// Marca nuestras propias ofertas para no volver a guardarlas.
const OWN: &str = "application/x-clip-rs-own";

pub struct WaylandClipboard {
    conn: Connection,
    qh: QueueHandle<State>,
    control: Control,
    device: Device,
    seat: WlSeat,
    keyboard: Option<ZwpVirtualKeyboardManagerV1>,
    focused: Arc<Mutex<Option<String>>>,
    empty: Arc<AtomicBool>,
}

struct State {
    offers: HashMap<ObjectId, Vec<String>>,
    toplevels: HashMap<ObjectId, toplevel::Toplevel>,
    cosmic_info: Option<toplevel::CosmicInfo>,
    focused: Arc<Mutex<Option<String>>>,
    empty: Arc<AtomicBool>,
    jobs: mpsc::Sender<Job>,
    finished: bool,
}

/// Lectura pendiente. Se hace fuera del hilo de Wayland, en orden.
enum Job {
    Read { offer: Offer, mimes: Vec<String>, app: Option<String> },
    Cleared,
}

impl WaylandClipboard {
    /// Conecta y empieza a vigilar. Los eventos llegan por `events`; si el
    /// canal se cierra, el compositor ha terminado.
    pub fn start(max_item: impl Fn() -> u64 + Send + 'static, events: mpsc::Sender<ClipEvent>) -> Result<Self> {
        let conn = Connection::connect_to_env().context("no hay una sesión Wayland accesible")?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
        let qh = queue.handle();
        let Some(control) = Control::bind(&globals, &qh) else {
            bail!(
                "este compositor no ofrece data-control (ext-data-control-v1 ni wlr-data-control).\n\
                 - COSMIC: arranca la sesión con COSMIC_DATA_CONTROL_ENABLED=1.\n\
                 - GNOME: no lo permite a ninguna aplicación externa; usa la sesión X11 o una extensión del Shell."
            );
        };
        let seat: WlSeat = globals.bind(&qh, 1..=7, ())?;
        let keyboard = globals.bind(&qh, 1..=1, ()).ok();
        let focused = Arc::new(Mutex::new(None));
        let empty = Arc::new(AtomicBool::new(false));
        let (jobs, inbox) = mpsc::channel();
        let mut state = State {
            offers: HashMap::new(),
            toplevels: HashMap::new(),
            cosmic_info: None,
            focused: focused.clone(),
            empty: empty.clone(),
            jobs,
            finished: false,
        };
        toplevel::bind(&globals, &qh, &mut state);
        // Primero las ventanas, para saber quién es el dueño de lo primero que se lea.
        queue.roundtrip(&mut state)?;
        let device = control.device(&seat, &qh);
        conn.flush()?;

        let reader = conn.clone();
        std::thread::Builder::new().name("lectura".into()).stack_size(256 * 1024).spawn(move || {
            for job in inbox {
                let event = match job {
                    Job::Cleared => ClipEvent::Cleared,
                    Job::Read { offer, mimes, app } => {
                        let clip = data_control::read_offer(&reader, &offer, &mimes, max_item());
                        offer.destroy();
                        let _ = reader.flush();
                        clip.map_or(ClipEvent::Ignored, |(clip, secret)| ClipEvent::Copied { clip, app, secret })
                    }
                };
                if events.send(event).is_err() {
                    break;
                }
            }
        })?;
        std::thread::Builder::new().name("wayland".into()).stack_size(256 * 1024).spawn(move || {
            while !state.finished {
                if let Err(e) = queue.blocking_dispatch(&mut state) {
                    eprintln!("conexión Wayland terminada: {e}");
                    break;
                }
            }
        })?;
        Ok(Self { conn, qh, control, device, seat, keyboard, focused, empty })
    }
}

impl ClipboardBackend for WaylandClipboard {
    fn set(&self, mut mimes: Vec<String>, provider: Provider) -> Result<()> {
        mimes.push(OWN.into());
        self.control.set_selection(&self.device, &self.qh, mimes, provider);
        self.conn.flush()?;
        Ok(())
    }

    fn paste(&self, with_shift: bool) -> Result<()> {
        let manager = self.keyboard.as_ref().context("el compositor no permite teclado virtual")?;
        paste::press_paste(&self.conn, manager, &self.seat, &self.qh, with_shift)
    }

    fn is_empty(&self) -> bool {
        self.empty.load(Ordering::Relaxed)
    }

    fn focused_app(&self) -> Option<String> {
        self.focused.lock().unwrap().clone()
    }
}

impl State {
    fn new_offer(&mut self, id: ObjectId) {
        self.offers.insert(id, Vec::new());
    }

    fn offer_mime(&mut self, id: &ObjectId, mime: String) {
        if let Some(list) = self.offers.get_mut(id) {
            list.push(mime);
        }
    }

    fn selection(&mut self, offer: Option<Offer>) {
        self.empty.store(offer.is_none(), Ordering::Relaxed);
        let Some(offer) = offer else {
            let _ = self.jobs.send(Job::Cleared);
            return;
        };
        let mimes = self.offers.remove(&offer.id()).unwrap_or_default();
        if mimes.iter().any(|m| m == OWN) {
            offer.destroy();
            return;
        }
        let app = self.focused.lock().unwrap().clone();
        let _ = self.jobs.send(Job::Read { offer, mimes, app });
    }

    /// La selección primaria (ratón) no se guarda.
    fn primary(&mut self, offer: Option<Offer>) {
        if let Some(offer) = offer {
            self.offers.remove(&offer.id());
            offer.destroy();
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(State: ignore WlSeat);
