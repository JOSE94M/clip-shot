//! El portapapeles del escritorio y arrastrar y soltar, para las aplicaciones
//! que lo piden con `App::clipboard`. En Wayland son casi lo mismo: quien da
//! ofrece varios formatos a la vez y quien recibe elige uno.

use crate::window::State;
use egui::{Event, Pos2, Vec2};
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
    Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child,
    globals::GlobalList,
    protocol::{
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::{DndAction, WlDataDeviceManager},
        wl_data_offer::{self, WlDataOffer},
        wl_data_source::{self, WlDataSource},
        wl_seat::WlSeat,
        wl_surface::WlSurface,
    },
};

/// Tipo y contenido.
pub type Format = (String, Vec<u8>);

const TEXT: [&str; 4] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING"];
/// Lo que se acepta de otra aplicación, y lo que se le espera entre trozo y trozo.
const MOST: u64 = 16 << 20;
const PATIENCE: Timespec = Timespec { tv_sec: 5, tv_nsec: 0 };

/// Qué pasa con lo que se arrastra al soltarlo.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    Copy,
    Move,
}

/// Lo que se empieza a arrastrar.
pub struct Drag {
    pub formats: Vec<Format>,
    /// Quien lo reciba puede quedárselo, no solo copiarlo.
    pub can_move: bool,
    /// Lo que acompaña al ratón, con la flecha en su esquina.
    pub size: Vec2,
    pub paint: Box<dyn Fn(&egui::Ui)>,
}

/// Lo que se está arrastrando por encima de la ventana, venga de donde venga.
#[derive(Clone, Debug)]
pub struct Over {
    pub pos: Pos2,
    pub can_copy: bool,
    pub can_move: bool,
    /// En el primero de los formatos que se aceptan; nada mientras llega.
    pub data: Option<Arc<Format>>,
    /// Ya se ha soltado, para esto. Hay que contestar con `Clipboard::finish`.
    pub dropped: Option<Act>,
}

/// Lo que pasaría al soltar donde está ahora el ratón.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Answer {
    pub act: Act,
    /// El escritorio no puede cambiarlo por lo otro.
    pub only: bool,
}

/// Lo que la aplicación pide y recibe. La ventana lo atiende tras cada fotograma.
#[derive(Default)]
pub struct Clipboard {
    offer: Option<Vec<Format>>,
    wanted: Option<&'static [&'static str]>,
    received: Option<Option<Format>>,
    accepted: &'static [&'static str],
    drag: Option<Drag>,
    over: Option<Over>,
    answer: Option<Option<Answer>>,
    finished: Option<bool>,
}

impl Clipboard {
    /// Uno en el que también se pueden soltar estos formatos.
    pub fn accepting(formats: &'static [&'static str]) -> Self {
        Self { accepted: formats, ..Self::default() }
    }

    /// Empieza a arrastrar algo. El botón del ratón tiene que estar pulsado.
    pub fn drag(&mut self, drag: Drag) {
        self.drag = Some(drag);
    }

    pub fn over(&self) -> Option<&Over> {
        self.over.as_ref()
    }

    /// Dice qué pasaría al soltar aquí; con `None`, que no se puede.
    pub fn answer(&mut self, answer: Option<Answer>) {
        self.answer = Some(answer);
    }

    /// Lo soltado ya está atendido, o se rechaza.
    pub fn finish(&mut self, done: bool) {
        self.finished = Some(done);
        self.over = None;
    }

    /// Hace de compositor con lo que se arrastra. Para pruebas.
    pub fn carry(&mut self, over: Option<Over>) {
        (self.over, self.answer, self.finished) = (over, None, None);
    }

    /// Lo último que ha dicho la aplicación: qué arrastra, qué pasaría al
    /// soltar y si ha atendido lo soltado. Para pruebas.
    pub fn told(&mut self) -> (Option<Drag>, Option<Answer>, Option<bool>) {
        (self.drag.take(), self.answer.flatten(), self.finished)
    }

    pub(crate) fn take_drag(&mut self) -> Option<Drag> {
        self.drag.take()
    }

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
    /// Lo que hay copiado, sea de quien sea.
    offer: Option<WlDataOffer>,
    /// Lo que se arrastra por encima, y si la aplicación aún no sabe lo último.
    hover: Option<Hover>,
    moved: bool,
    /// Lo copiado aquí, mientras nadie copie otra cosa.
    source: Option<WlDataSource>,
    tx: Sender<(For, Option<Format>)>,
    rx: Receiver<(For, Option<Format>)>,
    wake: Arc<OwnedFd>,
}

/// Para qué se ha leído algo.
#[derive(Clone, Copy)]
enum For {
    App,
    Text,
    /// Lo que entró con este número.
    Hover(u32),
}

struct Hover {
    offer: WlDataOffer,
    serial: u32,
    pos: Pos2,
    /// El formato elegido, su contenido y si ya se ha pedido.
    mime: Option<String>,
    data: Option<Arc<Format>>,
    asked: bool,
    sent: Option<Answer>,
    dropped: Option<Act>,
}

/// Lo que se sabe de algo ofrecido.
struct Offered {
    mimes: Vec<String>,
    /// Lo que deja hacer quien lo arrastra y lo que ha elegido el escritorio.
    actions: DndAction,
    chosen: DndAction,
}

impl Default for Offered {
    fn default() -> Self {
        Self { mimes: vec![], actions: DndAction::None, chosen: DndAction::None }
    }
}

type Offer = Mutex<Offered>;
type Formats = Arc<Vec<Format>>;

impl Desk {
    pub fn new(globals: &GlobalList, seat: &WlSeat, qh: &QueueHandle<State>, wake: Arc<OwnedFd>) -> Option<Self> {
        let manager: WlDataDeviceManager = globals.bind(qh, 1..=3, ()).ok()?;
        let device = manager.get_data_device(seat, qh, ());
        let (tx, rx) = channel();
        Some(Self { manager, device, offer: None, hover: None, moved: false, source: None, tx, rx, wake })
    }

    /// Hace lo que la aplicación haya pedido y le entrega lo que haya llegado.
    /// Devuelve el texto pegado y si hay algo nuevo que enseñar.
    pub fn serve(&mut self, app: &mut Clipboard, serial: u32, qh: &QueueHandle<State>) -> (Option<Event>, bool) {
        if let Some(formats) = app.offer.take() {
            self.copy(formats, serial, qh);
        }
        if let Some(wanted) = app.wanted.take() {
            self.read(self.offer.as_ref(), wanted, For::App);
        }
        self.reply(app);
        let mut text = None;
        let mut fresh = false;
        for (what, got) in self.rx.try_iter() {
            fresh = true;
            match (what, got) {
                (For::App, got) => app.received = Some(got),
                (For::Text, Some((_, bytes))) => text = Some(Event::Paste(String::from_utf8_lossy(&bytes).into_owned())),
                (For::Hover(serial), Some(got)) => {
                    if let Some(hover) = self.hover.as_mut().filter(|h| h.serial == serial) {
                        hover.data = Some(Arc::new(got));
                        self.moved = true;
                    }
                }
                (_, None) => {}
            }
        }
        if std::mem::take(&mut self.moved) {
            fresh = true;
            self.ask_hover(app.accepted);
            app.over = self.hover.as_ref().and_then(Hover::seen);
        }
        (text, fresh)
    }

    /// Le cuenta al escritorio lo que la aplicación dice de lo que tiene encima.
    fn reply(&mut self, app: &mut Clipboard) {
        let (answer, finished) = (app.answer.take(), app.finished.take());
        let Some(hover) = &mut self.hover else { return };
        if let Some(done) = finished
            && hover.dropped.is_some()
        {
            if done && hover.offer.version() >= 3 {
                hover.offer.finish();
            }
            hover.offer.destroy();
            self.hover = None;
        } else if let Some(answer) = answer
            && hover.dropped.is_none()
            && hover.sent != answer
        {
            hover.sent = answer;
            hover.offer.accept(hover.serial, hover.mime.clone().filter(|_| answer.is_some()));
            if hover.offer.version() >= 3 {
                let act = answer.map_or(DndAction::None, |a| a.act.into());
                let all = if answer.is_some_and(|a| !a.only) { DndAction::Copy | DndAction::Move } else { act };
                hover.offer.set_actions(all, act);
            }
        }
    }

    /// Lo lee en cuanto entra: hasta saber qué es no se sabe si cabe aquí.
    fn ask_hover(&mut self, accepted: &[&str]) {
        let Some(hover) = self.hover.as_mut().filter(|h| !h.asked) else { return };
        hover.asked = true;
        hover.mime = offered(&hover.offer, |o| Some(accepted.iter().find(|w| o.mimes.iter().any(|m| m == *w))?.to_string()));
        let (serial, mime) = (hover.serial, hover.mime.clone());
        if let (Some(hover), Some(mime)) = (&self.hover, mime) {
            self.read(Some(&hover.offer), &[&mime], For::Hover(serial));
        }
    }

    /// Empieza a arrastrar algo desde `origin`, con `icon` junto al ratón.
    pub fn drag(&self, drag: &Drag, origin: &WlSurface, icon: &WlSurface, press: u32, qh: &QueueHandle<State>) -> WlDataSource {
        let source = self.manager.create_data_source(qh, Arc::new(drag.formats.clone()));
        drag.formats.iter().for_each(|(mime, _)| source.offer(mime.clone()));
        if source.version() >= 3 {
            source.set_actions(if drag.can_move { DndAction::Copy | DndAction::Move } else { DndAction::Copy });
        }
        self.device.start_drag(Some(&source), origin, Some(icon), press);
        source
    }

    pub fn copy_text(&mut self, text: &str, serial: u32, qh: &QueueHandle<State>) {
        self.copy(TEXT.map(|mime| (mime.into(), text.into())).into(), serial, qh);
    }

    pub fn paste_text(&self) {
        self.read(self.offer.as_ref(), &TEXT, For::Text);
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
    fn read(&self, offer: Option<&WlDataOffer>, wanted: &[&str], what: For) {
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        let done = move |got| {
            let _ = tx.send((what, got));
            let _ = rustix::io::write(&*wake, &1u64.to_ne_bytes());
        };
        let found = offer.and_then(|offer| {
            let mime = offered(offer, |o| Some(wanted.iter().find(|w| o.mimes.iter().any(|m| m == *w))?.to_string()))?;
            let (reader, writer) = pipe_with(PipeFlags::CLOEXEC).ok()?;
            offer.receive(mime.clone(), writer.as_fd());
            Some((mime, reader))
        });
        let Some((mime, reader)) = found else { return done(None) };
        std::thread::spawn(move || done(read_all(reader).map(|bytes| (mime, bytes))));
    }
}

impl Hover {
    /// Lo que ve la aplicación, si es algo que acepta.
    fn seen(&self) -> Option<Over> {
        self.mime.as_ref()?;
        let actions = offered(&self.offer, |o| Some(o.actions)).unwrap_or(DndAction::None);
        // Sin esta versión no se negocia: siempre se copia.
        let old = self.offer.version() < 3;
        Some(Over {
            pos: self.pos,
            can_copy: old || actions.contains(DndAction::Copy),
            can_move: actions.contains(DndAction::Move),
            data: self.data.clone(),
            dropped: self.dropped,
        })
    }

    /// Lo acordado al soltar, si se había aceptado.
    fn agreed(&self) -> Option<Act> {
        self.sent?;
        match offered(&self.offer, |o| Some(o.chosen))? {
            _ if self.offer.version() < 3 => Some(Act::Copy),
            DndAction::Copy => Some(Act::Copy),
            DndAction::Move => Some(Act::Move),
            _ => None,
        }
    }
}

impl From<Act> for DndAction {
    fn from(act: Act) -> Self {
        match act {
            Act::Copy => Self::Copy,
            Act::Move => Self::Move,
        }
    }
}

fn offered<T>(offer: &WlDataOffer, read: impl FnOnce(&Offered) -> Option<T>) -> Option<T> {
    read(&offer.data::<Offer>()?.lock().unwrap())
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
        let gone = match ev {
            wl_data_device::Event::Selection { id } => std::mem::replace(&mut desk.offer, id),
            wl_data_device::Event::Enter { serial, x, y, id, .. } => {
                desk.moved = true;
                let pos = Pos2::new(x as f32, y as f32);
                let (mime, data, sent, dropped) = (None, None, None, None);
                let new = id.map(|offer| Hover { offer, serial, pos, mime, data, asked: false, sent, dropped });
                std::mem::replace(&mut desk.hover, new).map(|h| h.offer)
            }
            wl_data_device::Event::Motion { x, y, .. } => {
                if let Some(hover) = desk.hover.as_mut().filter(|h| h.dropped.is_none()) {
                    hover.pos = Pos2::new(x as f32, y as f32);
                    desk.moved = true;
                }
                None
            }
            wl_data_device::Event::Drop => {
                desk.moved = true;
                if let Some(hover) = &mut desk.hover {
                    hover.dropped = hover.agreed();
                }
                desk.hover.take_if(|h| h.dropped.is_none()).map(|h| h.offer)
            }
            // Tras soltar también avisa de que sale, y lo soltado sigue valiendo.
            wl_data_device::Event::Leave => {
                desk.moved = true;
                desk.hover.take_if(|h| h.dropped.is_none()).map(|h| h.offer)
            }
            _ => None,
        };
        if let Some(gone) = gone {
            gone.destroy();
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, Offer::default()),
    ]);
}

impl Dispatch<WlDataOffer, Offer> for State {
    fn event(_: &mut Self, _: &WlDataOffer, ev: wl_data_offer::Event, offer: &Offer, _: &Connection, _: &QueueHandle<Self>) {
        let mut offer = offer.lock().unwrap();
        match ev {
            wl_data_offer::Event::Offer { mime_type } => offer.mimes.push(mime_type),
            wl_data_offer::Event::SourceActions { source_actions: WEnum::Value(actions) } => offer.actions = actions,
            wl_data_offer::Event::Action { dnd_action: WEnum::Value(action) } => offer.chosen = action,
            _ => {}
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
            wl_data_source::Event::DndFinished => st.end_drag(source),
            wl_data_source::Event::Cancelled => {
                st.end_drag(source);
                if let Some(desk) = &mut st.desk
                    && desk.source.as_ref() == Some(source)
                {
                    desk.source = None;
                    source.destroy();
                }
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
