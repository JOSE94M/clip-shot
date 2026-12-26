//! El portapapeles del escritorio, para las aplicaciones que lo piden con
//! `App::clipboard`. Se puede ofrecer lo mismo en varios formatos a la vez.

use crate::window::State;
use egui::Event;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    pipe::{PipeFlags, pipe_with},
};
use std::{
    fs::File,
    io::{Read, Write},
    os::fd::{AsFd, OwnedFd},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, delegate_noop, event_created_child,
    globals::GlobalList,
    protocol::{
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::WlDataDeviceManager,
        wl_data_offer::{self, WlDataOffer},
        wl_data_source::{self, WlDataSource},
        wl_seat::WlSeat,
    },
};

/// Tipo y contenido.
pub type Format = (String, Vec<u8>);

const TEXT: [&str; 4] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING"];
/// Lo que se acepta de otra aplicación, y lo que se le espera entre trozo y trozo.
const MOST: u64 = 16 << 20;
const PATIENCE: Timespec = Timespec { tv_sec: 5, tv_nsec: 0 };

/// Lo que la aplicación pide y recibe. La ventana lo atiende tras cada fotograma.
#[derive(Default)]
pub struct Clipboard {
    offer: Option<Vec<Format>>,
    wanted: Option<&'static [&'static str]>,
    received: Option<Option<Format>>,
}

impl Clipboard {
    /// Copia algo en los formatos dados.
    pub fn copy(&mut self, formats: Vec<Format>) {
        self.offer = Some(formats);
    }

    /// Retira lo copiado desde esta ventana, si sigue ahí.
    pub fn clear(&mut self) {
        self.offer = Some(vec![]);
    }

    /// Pide lo que haya en el primero de estos formatos que exista.
    pub fn request(&mut self, formats: &'static [&'static str]) {
        self.wanted = Some(formats);
    }

    /// La respuesta a `request`, una sola vez: `Some(None)` si no había nada.
    pub fn received(&mut self) -> Option<Option<Format>> {
        self.received.take()
    }

    /// Lo atiende sin compositor, con `kept` como portapapeles. Para pruebas.
    pub fn serve(&mut self, kept: &mut Vec<Format>) {
        if let Some(formats) = self.offer.take() {
            *kept = formats;
        }
        if let Some(wanted) = self.wanted.take() {
            self.received = Some(wanted.iter().find_map(|w| kept.iter().find(|(mime, _)| mime == w)).cloned());
        }
    }
}

/// La parte de Wayland.
pub(crate) struct Desk {
    manager: WlDataDeviceManager,
    device: WlDataDevice,
    /// Lo que hay copiado, sea de quien sea, y lo que se arrastra por encima.
    offer: Option<WlDataOffer>,
    drag: Option<WlDataOffer>,
    /// Lo copiado aquí, mientras nadie copie otra cosa.
    source: Option<WlDataSource>,
    tx: Sender<(bool, Option<Format>)>,
    rx: Receiver<(bool, Option<Format>)>,
    wake: Arc<OwnedFd>,
}

type Mimes = Mutex<Vec<String>>;
type Formats = Arc<Vec<Format>>;

impl Desk {
    pub fn new(globals: &GlobalList, seat: &WlSeat, qh: &QueueHandle<State>, wake: Arc<OwnedFd>) -> Option<Self> {
        let manager: WlDataDeviceManager = globals.bind(qh, 1..=3, ()).ok()?;
        let device = manager.get_data_device(seat, qh, ());
        let (tx, rx) = channel();
        Some(Self { manager, device, offer: None, drag: None, source: None, tx, rx, wake })
    }

    /// Hace lo que la aplicación haya pedido y le entrega lo que haya llegado.
    /// Devuelve el texto pegado y si hay algo nuevo que enseñar.
    pub fn serve(&mut self, app: &mut Clipboard, serial: u32, qh: &QueueHandle<State>) -> (Option<Event>, bool) {
        if let Some(formats) = app.offer.take() {
            self.copy(formats, serial, qh);
        }
        if let Some(wanted) = app.wanted.take() {
            self.read(wanted, false);
        }
        let mut text = None;
        let mut fresh = false;
        for (is_text, got) in self.rx.try_iter() {
            fresh = true;
            if !is_text {
                app.received = Some(got);
            } else if let Some((_, bytes)) = got {
                text = Some(Event::Paste(String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
        (text, fresh)
    }

    pub fn copy_text(&mut self, text: &str, serial: u32, qh: &QueueHandle<State>) {
        self.copy(TEXT.map(|mime| (mime.into(), text.into())).into(), serial, qh);
    }

    pub fn paste_text(&self) {
        self.read(&TEXT, true);
    }

    fn copy(&mut self, formats: Vec<Format>, serial: u32, qh: &QueueHandle<State>) {
        if formats.is_empty() {
            if let Some(source) = self.source.take() {
                self.device.set_selection(None, serial);
                source.destroy();
            }
            return;
        }
        let formats = Arc::new(formats);
        let source = self.manager.create_data_source(qh, formats.clone());
        formats.iter().for_each(|(mime, _)| source.offer(mime.clone()));
        self.device.set_selection(Some(&source), serial);
        if let Some(old) = self.source.replace(source) {
            old.destroy();
        }
    }

    /// Lee en otro hilo: quien copió puede tardar, y puede ser esta misma ventana.
    fn read(&self, wanted: &[&str], is_text: bool) {
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        let done = move |got| {
            let _ = tx.send((is_text, got));
            let _ = rustix::io::write(&*wake, &1u64.to_ne_bytes());
        };
        let found = self.offer.as_ref().and_then(|offer| {
            let mimes = offer.data::<Mimes>()?.lock().unwrap();
            let mime = wanted.iter().find(|w| mimes.iter().any(|m| m == *w))?.to_string();
            let (reader, writer) = pipe_with(PipeFlags::CLOEXEC).ok()?;
            offer.receive(mime.clone(), writer.as_fd());
            Some((mime, reader))
        });
        let Some((mime, reader)) = found else { return done(None) };
        std::thread::spawn(move || done(read_all(reader).map(|bytes| (mime, bytes))));
    }
}

/// `None` si tarda demasiado, falla o no cabe: a medias no sirve.
fn read_all(fd: OwnedFd) -> Option<Vec<u8>> {
    let (mut out, mut file, mut chunk) = (Vec::new(), File::from(fd), [0; 16384]);
    loop {
        if poll(&mut [PollFd::new(&file, PollFlags::IN)], Some(&PATIENCE)).ok()? == 0 {
            return None;
        }
        match file.read(&mut chunk).ok()? {
            0 => return Some(out),
            n => out.extend_from_slice(&chunk[..n]),
        }
        if out.len() as u64 > MOST {
            return None;
        }
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(st: &mut Self, _: &WlDataDevice, ev: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some(desk) = &mut st.desk else { return };
        let old = match ev {
            wl_data_device::Event::Selection { id } => std::mem::replace(&mut desk.offer, id),
            wl_data_device::Event::Enter { id, .. } => std::mem::replace(&mut desk.drag, id),
            wl_data_device::Event::Leave | wl_data_device::Event::Drop => desk.drag.take(),
            _ => None,
        };
        if let Some(old) = old {
            old.destroy();
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, Mimes::default()),
    ]);
}

impl Dispatch<WlDataOffer, Mimes> for State {
    fn event(_: &mut Self, _: &WlDataOffer, ev: wl_data_offer::Event, mimes: &Mimes, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_data_offer::Event::Offer { mime_type } = ev {
            mimes.lock().unwrap().push(mime_type);
        }
    }
}

impl Dispatch<WlDataSource, Formats> for State {
    fn event(
        st: &mut Self,
        source: &WlDataSource,
        ev: wl_data_source::Event,
        formats: &Formats,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match ev {
            wl_data_source::Event::Send { mime_type, fd } => {
                let formats = formats.clone();
                std::thread::spawn(move || {
                    if let Some((_, bytes)) = formats.iter().find(|(mime, _)| *mime == mime_type) {
                        // Si quien pega se cansa de leer, no hay nada que hacer.
                        let _ = File::from(fd).write_all(bytes);
                    }
                });
            }
            wl_data_source::Event::Cancelled => {
                if let Some(desk) = &mut st.desk
                    && desk.source.as_ref() == Some(source)
                {
                    desk.source = None;
                }
                source.destroy();
            }
            _ => {}
        }
    }
}

delegate_noop!(State: ignore WlDataDeviceManager);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_todo_o_nada() {
        let (reader, writer) = pipe_with(PipeFlags::CLOEXEC).unwrap();
        let thread = std::thread::spawn(move || File::from(writer).write_all(&vec![7; 300_000]));
        assert_eq!(read_all(reader).unwrap().len(), 300_000);
        thread.join().unwrap().unwrap();
        let (reader, writer) = pipe_with(PipeFlags::CLOEXEC).unwrap();
        std::thread::spawn(move || File::from(writer).write_all(&vec![7; MOST as usize + 1]));
        assert!(read_all(reader).is_none());
    }
}
