//! `ext-data-control-v1` y su antecesor `wlr-data-control` tienen las mismas
//! peticiones y eventos: se generan los dos a la vez.

use crate::{OWN, State};
use clip_core::{Clip, Provider};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    pipe::{PipeFlags, pipe_with},
};
use std::{
    fs::File,
    io::{Read, Write},
    os::fd::{AsFd, OwnedFd},
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, backend::ObjectId, delegate_noop, event_created_child,
    globals::GlobalList, protocol::wl_seat::WlSeat,
};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self as ext_device, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::{self as ext_offer, ExtDataControlOfferV1},
    ext_data_control_source_v1::{self as ext_source, ExtDataControlSourceV1},
};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1::{self as wlr_device, ZwlrDataControlDeviceV1},
    zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
    zwlr_data_control_offer_v1::{self as wlr_offer, ZwlrDataControlOfferV1},
    zwlr_data_control_source_v1::{self as wlr_source, ZwlrDataControlSourceV1},
};

macro_rules! data_control {
    ($($variant:ident: $manager:ident, $device:ident $dev:ident, $offer:ident $off:ident, $source:ident $src:ident;)+) => {
        pub enum Control { $($variant($manager)),+ }
        pub enum Device { $($variant($device)),+ }
        pub enum Offer { $($variant($offer)),+ }

        impl Control {
            /// El primero que ofrezca el compositor, en orden de preferencia.
            pub fn bind(globals: &GlobalList, qh: &QueueHandle<State>) -> Option<Self> {
                $(if let Ok(m) = globals.bind::<$manager, _, _>(qh, 1..=1, ()) {
                    return Some(Self::$variant(m));
                })+
                None
            }

            pub fn device(&self, seat: &WlSeat, qh: &QueueHandle<State>) -> Device {
                match self { $(Self::$variant(m) => Device::$variant(m.get_data_device(seat, qh, ()))),+ }
            }

            pub fn set_selection(&self, device: &Device, qh: &QueueHandle<State>, mimes: Vec<String>, provider: Provider) {
                match (self, device) {
                    $((Self::$variant(m), Device::$variant(d)) => {
                        let source = m.create_data_source(qh, Source(provider));
                        mimes.into_iter().for_each(|mime| source.offer(mime));
                        d.set_selection(Some(&source));
                    })+
                    _ => unreachable!("gestor y dispositivo se crean juntos"),
                }
            }
        }

        impl Offer {
            pub fn id(&self) -> ObjectId {
                match self { $(Self::$variant(o) => o.id()),+ }
            }
            pub fn destroy(&self) {
                match self { $(Self::$variant(o) => o.destroy()),+ }
            }
            fn receive(&self, mime: &str, fd: &OwnedFd) {
                match self { $(Self::$variant(o) => o.receive(mime.into(), fd.as_fd())),+ }
            }
        }

        $(
            delegate_noop!(State: $manager);

            impl Dispatch<$device, ()> for State {
                fn event(st: &mut Self, _: &$device, ev: $dev::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
                    match ev {
                        $dev::Event::DataOffer { id } => st.new_offer(id.id()),
                        $dev::Event::Selection { id } => st.selection(id.map(Offer::$variant)),
                        $dev::Event::PrimarySelection { id } => st.primary(id.map(Offer::$variant)),
                        $dev::Event::Finished => st.finished = true,
                        _ => {}
                    }
                }
                event_created_child!(State, $device, [0 => ($offer, ())]);
            }

            impl Dispatch<$offer, ()> for State {
                fn event(st: &mut Self, o: &$offer, ev: $off::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
                    if let $off::Event::Offer { mime_type } = ev {
                        st.offer_mime(&o.id(), mime_type);
                    }
                }
            }

            impl Dispatch<$source, Source> for State {
                fn event(_: &mut Self, s: &$source, ev: $src::Event, data: &Source, _: &Connection, _: &QueueHandle<Self>) {
                    match ev {
                        $src::Event::Send { mime_type, fd } => data.serve(mime_type, fd),
                        $src::Event::Cancelled => s.destroy(),
                        _ => {}
                    }
                }
            }
        )+
    };
}

data_control! {
    Ext: ExtDataControlManagerV1, ExtDataControlDeviceV1 ext_device, ExtDataControlOfferV1 ext_offer, ExtDataControlSourceV1 ext_source;
    Wlr: ZwlrDataControlManagerV1, ZwlrDataControlDeviceV1 wlr_device, ZwlrDataControlOfferV1 wlr_offer, ZwlrDataControlSourceV1 wlr_source;
}

pub struct Source(Provider);

impl Source {
    /// Quien pega puede leer despacio o no leer: cada envío va en su hilo.
    fn serve(&self, mime: String, fd: OwnedFd) {
        if mime == OWN {
            return;
        }
        let provider = self.0.clone();
        let _ = std::thread::Builder::new().name("pegado".into()).stack_size(256 * 1024).spawn(move || {
            let _ = File::from(fd).write_all(&provider(&mime));
        });
    }
}

const TEXT: [&str; 4] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING"];
const IMAGES: [&str; 3] = ["image/png", "image/webp", "image/jpeg"];

/// Elige qué guardar de una oferta y lo lee, y dice si es una contraseña.
/// `None` si no hay nada que guardar.
pub fn read_offer(conn: &Connection, offer: &Offer, mimes: &[String], max: u64) -> Option<(Clip, bool)> {
    let has = |m: &str| mimes.iter().any(|x| x == m);
    let read = |m: &str| read_mime(conn, offer, m, max);
    let read_text = |m: &str| read(m).map(|b| String::from_utf8_lossy(&b).into_owned());

    let secret = has("x-kde-passwordManagerHint") && read("x-kde-passwordManagerHint").is_none_or(|v| v == b"secret");
    let clip = if has("text/uri-list") {
        Clip::Files(read_text("text/uri-list")?)
    } else if let Some(mime) = TEXT.into_iter().find(|m| has(m)) {
        let text = read_text(mime)?;
        let html = if has("text/html") { read_text("text/html") } else { None };
        Clip::Text { text, html }
    } else {
        let mime = IMAGES.into_iter().find(|m| has(m))?;
        Clip::Image { mime: mime.into(), bytes: read(mime)? }
    };
    (!clip.is_empty()).then_some((clip, secret))
}

/// Lee un tipo con límite de tamaño y de espera, por si el dueño se cuelga.
fn read_mime(conn: &Connection, offer: &Offer, mime: &str, max: u64) -> Option<Vec<u8>> {
    let (rx, tx) = pipe_with(PipeFlags::CLOEXEC).ok()?;
    offer.receive(mime, &tx);
    conn.flush().ok()?;
    drop(tx);
    let mut file = File::from(rx);
    let mut out = Vec::new();
    let mut chunk = vec![0; 64 * 1024];
    loop {
        let wait = Timespec { tv_sec: 2, tv_nsec: 0 };
        if poll(&mut [PollFd::new(&file, PollFlags::IN)], Some(&wait)).ok()? == 0 {
            return None;
        }
        match file.read(&mut chunk).ok()? {
            0 => return Some(out),
            n => out.extend_from_slice(&chunk[..n]),
        }
        if out.len() as u64 > max {
            return None;
        }
    }
}
