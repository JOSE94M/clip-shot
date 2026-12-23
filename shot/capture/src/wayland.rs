use crate::Frame;
use anyhow::{Context, Result, bail};
use cosmic_protocols::toplevel_info::v1::client::{
    zcosmic_toplevel_handle_v1::{self as cosmic_handle, ZcosmicToplevelHandleV1},
    zcosmic_toplevel_info_v1::{self as cosmic_info, ZcosmicToplevelInfoV1},
};
use rustix::{
    fs::{MemfdFlags, ftruncate, memfd_create},
    mm::{MapFlags, ProtFlags, mmap, munmap},
};
use std::{
    os::fd::{AsFd, OwnedFd},
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child,
    globals::{GlobalList, GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_output::{self, Transform, WlOutput},
        wl_registry::WlRegistry,
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
    },
};
use wayland_protocols::{
    ext::{
        foreign_toplevel_list::v1::client::{
            ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
            ext_foreign_toplevel_list_v1::{self as ext_list, ExtForeignToplevelListV1},
        },
        image_capture_source::v1::client::{
            ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1,
            ext_image_capture_source_v1::ExtImageCaptureSourceV1,
            ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
        },
        image_copy_capture::v1::client::{
            ext_image_copy_capture_frame_v1::{self as copy_frame, ExtImageCopyCaptureFrameV1},
            ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
            ext_image_copy_capture_session_v1::{self as copy_session, ExtImageCopyCaptureSessionV1},
        },
    },
    xdg::xdg_output::zv1::client::{
        zxdg_output_manager_v1::ZxdgOutputManagerV1,
        zxdg_output_v1::{self, ZxdgOutputV1},
    },
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self as wlr_frame, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

pub struct Session {
    globals: GlobalList,
    queue: EventQueue<State>,
    state: State,
}

struct State {
    outputs: Vec<Output>,
    grabs: Vec<Grab>,
    cosmic: Option<ZcosmicToplevelInfoV1>,
    active: Option<ExtForeignToplevelHandleV1>,
}

struct Output {
    proxy: WlOutput,
    name: String,
    transform: Transform,
    /// Posición y tamaño lógicos.
    area: [i32; 4],
}

/// Una captura en curso.
#[derive(Default)]
struct Grab {
    size: (u32, u32),
    stride: u32,
    formats: Vec<Format>,
    constraints_ready: bool,
    map: Option<Map>,
    format: Option<Format>,
    transform: Option<Transform>,
    y_invert: bool,
    result: Option<bool>,
}

impl Session {
    pub fn connect() -> Result<Self> {
        let conn = Connection::connect_to_env().context("no hay una sesión Wayland accesible")?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
        let qh = queue.handle();
        let found = globals.contents().with_list(|l| {
            l.iter()
                .filter(|g| g.interface == WlOutput::interface().name)
                .map(|g| (g.name, g.version.min(4)))
                .collect::<Vec<_>>()
        });
        let outputs = found
            .into_iter()
            .enumerate()
            .map(|(i, (name, version))| Output {
                proxy: globals.registry().bind(name, version, &qh, i),
                name: String::new(),
                transform: Transform::Normal,
                area: [0; 4],
            })
            .collect::<Vec<_>>();
        if let Ok(m) = globals.bind::<ZxdgOutputManagerV1, _, _>(&qh, 1..=3, ()) {
            for (i, o) in outputs.iter().enumerate() {
                m.get_xdg_output(&o.proxy, &qh, i);
            }
        }
        let mut state = State { outputs, grabs: Vec::new(), cosmic: None, active: None };
        queue.roundtrip(&mut state)?;
        Ok(Self { globals, queue, state })
    }

    pub fn areas(&self) -> Vec<(String, [i32; 4])> {
        self.state.outputs.iter().map(|o| (o.name.clone(), o.area)).collect()
    }

    pub fn capture_outputs(&mut self, cursor: bool) -> Result<Vec<Frame>> {
        let qh = self.queue.handle();
        let sources = self.globals.bind::<ExtOutputImageCaptureSourceManagerV1, _, _>(&qh, 1..=1, ());
        let copier = self.globals.bind::<ExtImageCopyCaptureManagerV1, _, _>(&qh, 1..=1, ());
        let mut frames = if let (Ok(sources), Ok(copier)) = (sources, copier) {
            let list = self.state.outputs.iter().map(|o| sources.create_source(&o.proxy, &qh, ())).collect();
            self.copy(&copier, list, cursor)?
        } else if let Ok(m) = self.globals.bind::<ZwlrScreencopyManagerV1, _, _>(&qh, 1..=3, ()) {
            self.screencopy(&m, cursor)?
        } else {
            bail!("el compositor no ofrece captura directa");
        };
        for (f, o) in frames.iter_mut().zip(&self.state.outputs) {
            f.name = o.name.clone();
            f.logical = if o.area[2] > 0 { o.area } else { f.logical };
        }
        Ok(frames)
    }

    pub fn capture_active_window(&mut self, cursor: bool) -> Result<Frame> {
        let qh = self.queue.handle();
        let unsupported = "este compositor no permite capturar una ventana suelta; usa «shot-rs region»";
        let sources: ExtForeignToplevelImageCaptureSourceManagerV1 =
            self.globals.bind(&qh, 1..=1, ()).context(unsupported)?;
        let copier: ExtImageCopyCaptureManagerV1 = self.globals.bind(&qh, 1..=1, ()).context(unsupported)?;
        self.state.cosmic = Some(self.globals.bind(&qh, 2..=3, ()).context(unsupported)?);
        let _list: ExtForeignToplevelListV1 = self.globals.bind(&qh, 1..=1, ()).context(unsupported)?;
        // El estado de las ventanas llega en un ciclo posterior del compositor.
        let limit = Instant::now() + Duration::from_millis(300);
        while self.state.active.is_none() && Instant::now() < limit {
            self.queue.roundtrip(&mut self.state)?;
            std::thread::sleep(Duration::from_millis(2));
        }
        let handle = self.state.active.clone().context("no hay ninguna ventana activa")?;
        let source = sources.create_source(&handle, &qh, ());
        let mut frames = self.copy(&copier, vec![source], cursor)?;
        frames.pop().context("la ventana no se ha podido capturar")
    }

    fn copy(
        &mut self,
        manager: &ExtImageCopyCaptureManagerV1,
        sources: Vec<ExtImageCaptureSourceV1>,
        cursor: bool,
    ) -> Result<Vec<Frame>> {
        let qh = self.queue.handle();
        let shm: WlShm = self.globals.bind(&qh, 1..=1, ())?;
        let options = if cursor { Options::PaintCursors } else { Options::empty() };
        self.state.grabs = sources.iter().map(|_| Grab::default()).collect();
        let sessions: Vec<_> =
            sources.iter().enumerate().map(|(i, s)| manager.create_session(s, options, &qh, i)).collect();
        self.wait(|g| g.constraints_ready)?;
        for (i, session) in sessions.iter().enumerate() {
            let g = &mut self.state.grabs[i];
            g.stride = g.size.0 * 4;
            let buffer = g.allocate(&shm, &qh)?;
            let frame = session.create_frame(&qh, i);
            frame.attach_buffer(&buffer);
            frame.damage_buffer(0, 0, g.size.0 as i32, g.size.1 as i32);
            frame.capture();
        }
        self.finish()
    }

    fn screencopy(&mut self, manager: &ZwlrScreencopyManagerV1, cursor: bool) -> Result<Vec<Frame>> {
        let qh = self.queue.handle();
        let shm: WlShm = self.globals.bind(&qh, 1..=1, ())?;
        self.state.grabs = self.state.outputs.iter().map(|_| Grab::default()).collect();
        let frames: Vec<_> = self
            .state
            .outputs
            .iter()
            .enumerate()
            .map(|(i, o)| manager.capture_output(cursor as i32, &o.proxy, &qh, i))
            .collect();
        self.wait(|g| g.constraints_ready)?;
        for (i, frame) in frames.iter().enumerate() {
            let transform = self.state.outputs[i].transform;
            let g = &mut self.state.grabs[i];
            g.transform = Some(transform);
            let buffer = g.allocate(&shm, &qh)?;
            frame.copy(&buffer);
        }
        self.finish()
    }

    fn wait(&mut self, ready: impl Fn(&Grab) -> bool) -> Result<()> {
        while !self.state.grabs.iter().all(|g| ready(g) || g.result == Some(false)) {
            self.queue.blocking_dispatch(&mut self.state)?;
        }
        if self.state.grabs.iter().any(|g| g.result == Some(false)) {
            bail!("el compositor ha rechazado la captura");
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<Vec<Frame>> {
        self.wait(|g| g.result.is_some())?;
        std::mem::take(&mut self.state.grabs).into_iter().map(Grab::into_frame).collect()
    }
}

impl Grab {
    fn allocate(&mut self, shm: &WlShm, qh: &QueueHandle<State>) -> Result<WlBuffer> {
        const PREFERRED: [Format; 4] = [Format::Abgr8888, Format::Xbgr8888, Format::Argb8888, Format::Xrgb8888];
        let format = PREFERRED.into_iter().find(|f| self.formats.contains(f)).context("formato de captura no admitido")?;
        let (w, h) = self.size;
        let len = self.stride as usize * h as usize;
        if len == 0 || self.stride < w * 4 {
            bail!("tamaño de captura no válido");
        }
        let map = Map::new(len)?;
        let pool = shm.create_pool(map.fd.as_fd(), len as i32, qh, ());
        let buffer = pool.create_buffer(0, w as i32, h as i32, self.stride as i32, format, qh, ());
        pool.destroy();
        self.map = Some(map);
        self.format = Some(format);
        Ok(buffer)
    }

    fn into_frame(self) -> Result<Frame> {
        let map = self.map.context("captura vacía")?;
        let (w, h) = self.size;
        let bgr = matches!(self.format, Some(Format::Argb8888 | Format::Xrgb8888));
        let mut pixels = Vec::with_capacity(w as usize * h as usize * 4);
        let rows = map.bytes().chunks_exact(self.stride as usize);
        let mut push = |row: &[u8]| {
            let row = row[..w as usize * 4].chunks_exact(4);
            if bgr {
                pixels.extend(row.flat_map(|p| [p[2], p[1], p[0], 255]));
            } else {
                pixels.extend(row.flat_map(|p| [p[0], p[1], p[2], 255]));
            }
        };
        if self.y_invert { rows.rev().for_each(&mut push) } else { rows.for_each(&mut push) }

        let img = image::RgbaImage::from_raw(w, h, pixels).context("captura incompleta")?;
        let img = upright(img, self.transform.unwrap_or(Transform::Normal));
        let (width, height) = img.dimensions();
        Ok(Frame {
            name: String::new(),
            width,
            height,
            pixels: img.into_raw(),
            logical: [0, 0, width as i32, height as i32],
        })
    }
}

/// Endereza la imagen de un monitor girado.
fn upright(img: image::RgbaImage, t: Transform) -> image::RgbaImage {
    use image::imageops::{flip_horizontal, rotate90, rotate180, rotate270};
    match t {
        Transform::_90 => rotate90(&img),
        Transform::_180 => rotate180(&img),
        Transform::_270 => rotate270(&img),
        Transform::Flipped => flip_horizontal(&img),
        Transform::Flipped90 => flip_horizontal(&rotate90(&img)),
        Transform::Flipped180 => flip_horizontal(&rotate180(&img)),
        Transform::Flipped270 => flip_horizontal(&rotate270(&img)),
        _ => img,
    }
}

struct Map {
    fd: OwnedFd,
    ptr: *mut std::ffi::c_void,
    len: usize,
}

impl Map {
    fn new(len: usize) -> Result<Self> {
        let fd = memfd_create("captura", MemfdFlags::CLOEXEC)?;
        ftruncate(&fd, len as u64)?;
        // SAFETY: mapa nuevo sobre un descriptor propio del tamaño indicado.
        let ptr = unsafe { mmap(std::ptr::null_mut(), len, ProtFlags::READ, MapFlags::SHARED, &fd, 0)? };
        Ok(Self { fd, ptr, len })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: `ptr` apunta a `len` bytes válidos; el compositor ya ha
        // terminado de escribir cuando se leen.
        unsafe { std::slice::from_raw_parts(self.ptr.cast(), self.len) }
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        // SAFETY: mapa propio, liberado una sola vez.
        let _ = unsafe { munmap(self.ptr, self.len) };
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

impl Dispatch<WlOutput, usize> for State {
    fn event(st: &mut Self, _: &WlOutput, ev: wl_output::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        // Durante el primer reparto los monitores ya están en la lista.
        let Some(o) = st.outputs.get_mut(*i) else { return };
        match ev {
            wl_output::Event::Name { name } => o.name = name,
            wl_output::Event::Geometry { transform: WEnum::Value(t), .. } => o.transform = t,
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputV1, usize> for State {
    fn event(st: &mut Self, _: &ZxdgOutputV1, ev: zxdg_output_v1::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(o) = st.outputs.get_mut(*i) else { return };
        match ev {
            zxdg_output_v1::Event::LogicalPosition { x, y } => (o.area[0], o.area[1]) = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => (o.area[2], o.area[3]) = (width, height),
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, usize> for State {
    fn event(
        st: &mut Self,
        _: &ExtImageCopyCaptureSessionV1,
        ev: copy_session::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(g) = st.grabs.get_mut(*i) else { return };
        match ev {
            copy_session::Event::BufferSize { width, height } if g.map.is_none() => g.size = (width, height),
            copy_session::Event::ShmFormat { format: WEnum::Value(f) } => g.formats.push(f),
            copy_session::Event::Done => g.constraints_ready = true,
            copy_session::Event::Stopped => {
                g.result.get_or_insert(false);
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, usize> for State {
    fn event(
        st: &mut Self,
        _: &ExtImageCopyCaptureFrameV1,
        ev: copy_frame::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(g) = st.grabs.get_mut(*i) else { return };
        match ev {
            copy_frame::Event::Transform { transform: WEnum::Value(t) } => g.transform = Some(t),
            copy_frame::Event::Ready => g.result = Some(true),
            copy_frame::Event::Failed { .. } => g.result = Some(false),
            _ => {}
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, usize> for State {
    fn event(
        st: &mut Self,
        frame: &ZwlrScreencopyFrameV1,
        ev: wlr_frame::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(g) = st.grabs.get_mut(*i) else { return };
        match ev {
            wlr_frame::Event::Buffer { format: WEnum::Value(f), width, height, stride } => {
                (g.size, g.stride) = ((width, height), stride);
                g.formats.push(f);
                // Antes de la versión 3 no hay `buffer_done`.
                g.constraints_ready |= frame.version() < 3;
            }
            wlr_frame::Event::BufferDone => g.constraints_ready = true,
            wlr_frame::Event::Flags { flags: WEnum::Value(f) } => g.y_invert = f.contains(wlr_frame::Flags::YInvert),
            wlr_frame::Event::Ready { .. } => g.result = Some(true),
            wlr_frame::Event::Failed => g.result = Some(false),
            _ => {}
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
            && let Some(info) = &st.cosmic
        {
            info.get_cosmic_toplevel(&toplevel, qh, Some(toplevel.clone()));
        }
    }
    event_created_child!(State, ExtForeignToplevelListV1, [0 => (ExtForeignToplevelHandleV1, ())]);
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
    event_created_child!(State, ZcosmicToplevelInfoV1, [0 => (ZcosmicToplevelHandleV1, None)]);
}

impl Dispatch<ZcosmicToplevelHandleV1, Option<ExtForeignToplevelHandleV1>> for State {
    fn event(
        st: &mut Self,
        _: &ZcosmicToplevelHandleV1,
        ev: cosmic_handle::Event,
        ext: &Option<ExtForeignToplevelHandleV1>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        const ACTIVATED: u32 = 2;
        if let cosmic_handle::Event::State { state } = ev
            && state.chunks_exact(4).any(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) == ACTIVATED)
        {
            st.active = ext.clone();
        }
    }
}

delegate_noop!(State: ignore WlShm);
delegate_noop!(State: WlShmPool);
delegate_noop!(State: ignore WlBuffer);
delegate_noop!(State: ZxdgOutputManagerV1);
delegate_noop!(State: ignore ExtForeignToplevelHandleV1);
delegate_noop!(State: ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(State: ExtForeignToplevelImageCaptureSourceManagerV1);
delegate_noop!(State: ExtImageCaptureSourceV1);
delegate_noop!(State: ExtImageCopyCaptureManagerV1);
delegate_noop!(State: ZwlrScreencopyManagerV1);
