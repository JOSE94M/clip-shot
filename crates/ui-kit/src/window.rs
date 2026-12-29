//! Ventanas Wayland y bucle de eventos.

use crate::{
    clipboard::{Clipboard, Desk, Drag},
    keyboard::Keyboard,
    shortcut::{Shortcut, ShortcutEditor},
    raster::{Canvas, Painter},
};
use anyhow::{Context as _, Result, bail};
use egui::{Color32, CursorIcon, Event, Pos2, Rect, pos2, vec2};
use rustix::{
    event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll},
    fs::{MemfdFlags, ftruncate, memfd_create},
    mm::{MapFlags, ProtFlags, mmap, munmap},
};
use std::{
    os::fd::{AsFd, BorrowedFd},
    sync::Arc,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum, backend::WaylandError, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::{self, WlBuffer},
        wl_callback::{self, WlCallback},
        wl_data_source::WlDataSource,
        wl_compositor::WlCompositor,
        wl_keyboard::{self, WlKeyboard},
        wl_output::{self, WlOutput},
        wl_pointer::{self, WlPointer},
        wl_registry::WlRegistry,
        wl_seat::{self, WlSeat},
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::{self, WlSurface},
    },
};
use wayland_protocols::{
    wp::{
        keyboard_shortcuts_inhibit::zv1::client::{
            zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1 as InhibitManager,
            zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1 as Inhibitor,
        },
        cursor_shape::v1::client::{
            wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
            wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
        },
        fractional_scale::v1::client::{
            wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
            wp_fractional_scale_v1::{self, WpFractionalScaleV1},
        },
        viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    },
    xdg::{
        decoration::zv1::client::{
            zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
            zxdg_toplevel_decoration_v1::{self, ZxdgToplevelDecorationV1},
        },
        foreign::zv2::client::{zxdg_imported_v2::ZxdgImportedV2, zxdg_importer_v2::ZxdgImporterV2},
        shell::client::{
            xdg_surface::{self, XdgSurface},
            xdg_toplevel::{self, XdgToplevel},
            xdg_wm_base::{self, XdgWmBase},
        },
    },
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

/// Pausa tras un fotograma que no ha cambiado nada. El compositor no marca el
/// ritmo de lo que no se pinta, y un ratón puede avisar 1000 veces por segundo.
const UNCHANGED_PAUSE: Duration = Duration::from_millis(8);

/// Lo mínimo entre dos fotogramas de una ventana que se pinta por partes: si no
/// para de cambiar, más de 125 por segundo no se aprovechan.
const PARTS_PACE: Duration = Duration::from_millis(8);

/// Fotogramas iguales que se pintan tras cada cambio antes de empezar a
/// saltárselos: sin ellos, COSMIC no llega a mostrar la ventana de ajustes.
const SETTLE_FRAMES: u8 = 2;

/// Dónde y cómo se abre la interfaz.
#[derive(Clone, Debug)]
pub enum Placement {
    /// Una superficie transparente sobre el monitor activo: la aplicación
    /// dibuja su panel dentro y puede cerrarse al pulsar fuera.
    ActiveOutput,
    /// Una superficie a pantalla completa por cada monitor.
    EveryOutput,
    /// Ventana sin marco, siempre visible, que se mueve con `App::position`.
    Floating { output: Option<String>, width: u32, height: u32 },
    /// Ventana normal del escritorio.
    Toplevel { title: String, app_id: String, width: u32, height: u32 },
}

#[derive(Clone, Debug, Default)]
pub struct OutputInfo {
    pub name: String,
}

/// Los fotogramas van numerados desde 1.
#[derive(Clone, Copy, Debug)]
pub struct Frames {
    /// El que conserva el lienzo; 0 si no conserva nada y hay que pintarlo todo.
    pub kept: u64,
    /// El que se ve ahora; 0 si hay que pintar aunque no haya nada nuevo.
    pub shown: u64,
    /// El que se está pintando.
    pub now: u64,
}

/// Despierta una ventana desde otro hilo. `Context::request_repaint` no avisa si
/// egui ya tenía pedido otro fotograma, y lo nuevo esperaría a ese.
#[derive(Clone)]
pub struct Waker(Arc<std::os::fd::OwnedFd>);

impl Waker {
    /// El de la ventana que dibuja `ctx`. No hay si se dibuja sin escritorio.
    pub fn of(ctx: &egui::Context) -> Option<Self> {
        ctx.data(|d| d.get_temp(egui::Id::NULL))
    }

    pub fn wake(&self) {
        let _ = rustix::io::write(&*self.0, &1u64.to_ne_bytes());
    }
}

pub trait App {
    /// Se llama una vez por ventana, antes de su primer fotograma.
    fn opened(&mut self, _win: usize, _output: &OutputInfo) {}
    /// Pinta el fondo completo. Devuelve `false` si no hay fondo: entonces la
    /// ventana es transparente y solo se repinta lo que dibuja egui.
    fn background(&mut self, _win: usize, _canvas: &mut Canvas, _scale: f32) -> bool {
        false
    }
    /// En lugar de `background`, para un fondo que cambia por partes: pinta lo
    /// que haya cambiado después del fotograma `kept` y dice dónde. Si no hay
    /// nada nuevo después de `shown`, no pinta y devuelve la lista vacía.
    /// Encima se pone lo que egui tenga en esas zonas.
    fn repaint(&mut self, _win: usize, _canvas: &mut Canvas, _scale: f32, _frames: Frames) -> Option<Vec<PxRect>> {
        None
    }
    fn ui(&mut self, win: usize, ui: &mut egui::Ui);
    fn shortcut_editor(&mut self, _win: usize) -> Option<&mut ShortcutEditor> {
        None
    }
    fn finished(&self) -> bool;
    /// Se ha pedido cerrar una `Toplevel`. Con `false` sigue abierta.
    fn close(&mut self) -> bool {
        true
    }
    /// Lo devuelven las aplicaciones que copian y pegan.
    fn clipboard(&mut self) -> Option<&mut Clipboard> {
        None
    }
    /// Título de una `Toplevel`, si cambia. De fábrica, el del principio.
    fn title(&self) -> Option<String> {
        None
    }
    /// Hasta dónde se puede encoger una `Toplevel`. De fábrica, nada.
    fn min_size(&self) -> Option<(u32, u32)> {
        None
    }
    /// La ventana de otra aplicación de la que depende una `Toplevel`, por el
    /// nombre que le dio `xdg-foreign`: queda delante de ella.
    fn parent(&self) -> Option<&str> {
        None
    }
    /// Posición de una ventana `Floating`, en puntos.
    fn position(&self) -> (i32, i32) {
        (0, 0)
    }
}

/// Abre las ventanas y no vuelve hasta que la aplicación termina, el
/// compositor las cierra o `cancel` recibe datos (o se cierra).
pub fn run(app: &mut dyn App, placement: Placement, cancel: Option<BorrowedFd>) -> Result<()> {
    let conn = Connection::connect_to_env().context("no hay una sesión Wayland accesible")?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();

    let outputs = globals.contents().with_list(|list| {
        list.iter()
            .filter(|g| g.interface == WlOutput::interface().name)
            .map(|g| (g.name, g.version.min(4)))
            .collect::<Vec<_>>()
    });
    let outputs = outputs
        .into_iter()
        .enumerate()
        .map(|(i, (name, version))| {
            let proxy = globals.registry().bind::<WlOutput, _, _>(name, version, &qh, i);
            (proxy, OutputInfo::default())
        })
        .collect();

    let shapes = globals.bind::<WpCursorShapeManagerV1, _, _>(&qh, 1..=1, ()).ok();
    let mut st = State {
        app_events: Vec::new(),
        compositor: globals.bind(&qh, 4..=6, ())?,
        shm: globals.bind(&qh, 1..=1, ())?,
        native_rgba: false,
        outputs,
        windows: Vec::new(),
        seat: globals.bind::<WlSeat, _, _>(&qh, 1..=9, ()).ok(),
        shapes,
        shape_device: None,
        pointer: None,
        pointer_serial: 0,
        pointer_win: 0,
        pointer_pos: Pos2::ZERO,
        cursor: None,
        inhibit_manager: globals.bind(&qh, 1..=1, ()).ok(),
        inhibitor: None,
        detecting: None,
        captured: None,
        keyboard: None,
        keyboard_win: 0,
        keyboard_focus: false,
        repeat: None,
        repeat_info: (25, 600),
        closed: false,
        close_asked: false,
        desk: None,
        serial: 0,
        press: None,
        dragging: None,
        start: Instant::now(),
    };
    // Formatos de shm, nombres de monitores y capacidades del asiento.
    queue.roundtrip(&mut st)?;

    let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
    let fractional: Option<WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let layer_shell: Option<ZwlrLayerShellV1> = globals.bind(&qh, 1..=4, ()).ok();
    let wm_base: Option<XdgWmBase> = globals.bind(&qh, 1..=6, ()).ok();

    let targets: Vec<Option<usize>> = match &placement {
        Placement::EveryOutput => (0..st.outputs.len()).map(Some).collect(),
        Placement::Floating { output: Some(name), .. } => {
            vec![st.outputs.iter().position(|(_, info)| &info.name == name)]
        }
        _ => vec![None],
    };
    // Con `Context::request_repaint`, otros hilos despiertan la ventana.
    let wake = Arc::new(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?);
    if app.clipboard().is_some()
        && let Some(seat) = &st.seat
    {
        st.desk = Desk::new(&globals, seat, &qh, wake.clone());
    }
    for target in targets {
        let win = st.windows.len();
        let surface = st.compositor.create_surface(&qh, win);
        let viewport = viewporter.as_ref().map(|v| v.get_viewport(&surface, &qh, ()));
        if let (Some(f), Some(_)) = (&fractional, &viewport) {
            f.get_fractional_scale(&surface, &qh, win);
        }
        let output = target.map(|i| st.outputs[i].0.clone());
        let use_layer = !matches!(placement, Placement::Toplevel { .. });
        let mut size = (0, 0);
        let role = if let (true, Some(shell)) = (use_layer, &layer_shell) {
            let ls =
                shell.get_layer_surface(&surface, output.as_ref(), Layer::Overlay, "ui-kit".into(), &qh, win);
            match &placement {
                Placement::Floating { width, height, .. } => {
                    size = (*width, *height);
                    ls.set_size(*width, *height);
                    ls.set_anchor(Anchor::Top | Anchor::Left);
                    let (x, y) = app.position();
                    ls.set_margin(y, 0, 0, x);
                    ls.set_exclusive_zone(-1);
                    ls.set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
                }
                _ => {
                    ls.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
                    ls.set_exclusive_zone(-1);
                    ls.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
                }
            }
            Role::Layer(ls)
        } else if let Some(base) = &wm_base {
            let xs = base.get_xdg_surface(&surface, &qh, win);
            let top = xs.get_toplevel(&qh, win);
            let mut decoration = None;
            match &placement {
                Placement::Toplevel { title, app_id, width, height } => {
                    size = (*width, *height);
                    top.set_title(title.clone());
                    top.set_app_id(app_id.clone());
                    let min = app.min_size().unwrap_or(size);
                    top.set_min_size(min.0 as i32, min.1 as i32);
                    if let Ok(deco) = globals.bind::<ZxdgDecorationManagerV1, _, _>(&qh, 1..=1, ()) {
                        let d = deco.get_toplevel_decoration(&top, &qh, ());
                        d.set_mode(zxdg_toplevel_decoration_v1::Mode::ServerSide);
                        decoration = Some(d);
                    }
                    if let Some(parent) = app.parent()
                        && let Ok(importer) = globals.bind::<ZxdgImporterV2, _, _>(&qh, 1..=1, ())
                    {
                        importer.import_toplevel(parent.into(), &qh, ()).set_parent_of(&surface);
                    }
                }
                Placement::Floating { width, height, .. } => size = (*width, *height),
                _ => top.set_fullscreen(output.as_ref()),
            }
            Role::Xdg(xs, top, decoration)
        } else {
            bail!("el compositor no ofrece ni layer-shell ni xdg-shell");
        };
        surface.commit();

        let ctx = egui::Context::default();
        crate::dark_theme(&ctx);
        // Ctrl y + agrandaría lo dibujado, pero no la ventana: se saldría.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let (waker, here) = (Waker(wake.clone()), std::thread::current().id());
        ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, waker.clone()));
        ctx.set_request_repaint_callback(move |_| {
            // Lo que se pide al dibujar ya sale en `repaint_delay`.
            if std::thread::current().id() != here {
                waker.wake();
            }
        });
        app.opened(win, &target.map(|i| st.outputs[i].1.clone()).unwrap_or_default());
        st.windows.push(Window {
            surface,
            viewport,
            role,
            ctx,
            painter: Painter::default(),
            size,
            scale: 1.0,
            configured: false,
            dirty: true,
            waiting_frame: false,
            repaint_at: None,
            paused_until: st.start,
            opaque: false,
            shapes: Vec::new(),
            settled: 0,
            frame: 0,
            ui_frame: 0,
            next_part: None,
            title: None,
            events: Vec::new(),
            buffers: [None, None],
            on_screen: EMPTY,
            margin: app.position(),
        });
    }

    let debug = std::env::var_os("UI_KIT_TIMING").is_some();
    let mut first = true;
    while !st.closed && !app.finished() {
        let now = Instant::now();
        st.fire_repeat(now);
        if std::mem::take(&mut st.close_asked) {
            if app.close() {
                break;
            }
            st.windows.iter_mut().for_each(|w| w.dirty = true);
        }
        st.serve(app, &qh)?;
        for win in 0..st.windows.len() {
            st.windows[win].events.extend(
                st.app_events.extract_if(.., |(w, _)| *w == win).map(|(_, e)| e),
            );
            st.move_floating(win, app.position());
            if st.windows[win].wants_frame(now) {
                if let Some(editor) = app.shortcut_editor(win) {
                    if editor.extra_keys.is_none() && let Some(kb) = &st.keyboard {
                        editor.add_keys(kb.shortcut_keys());
                    }
                    if st.detecting == Some(win) && let Some(shortcut) = st.captured.take() {
                        editor.detected(shortcut);
                    }
                }
                let colors = crate::palette();
                st.draw(win, app, &qh)?;
                st.windows[win].rename(app.title());
                if crate::palette() != colors {
                    // Cada salida tiene su propio contexto. También hay que
                    // invalidar las que no recibieron el evento del selector.
                    for w in &mut st.windows {
                        crate::dark_theme(&w.ctx);
                        w.dirty = true;
                        w.settled = 0;
                        w.paused_until = now;
                        w.repaint_at = Some(now);
                    }
                }
                let detecting = app.shortcut_editor(win).is_some_and(|editor| editor.detecting);
                if detecting && st.detecting.is_none() {
                    st.repeat = None;
                    st.detecting = Some(win);
                    if let (Some(manager), Some(seat)) = (&st.inhibit_manager, &st.seat) {
                        st.inhibitor = Some(manager.inhibit_shortcuts(&st.windows[win].surface, seat, &qh, ()));
                    }
                } else if !detecting && st.detecting == Some(win) {
                    st.stop_detection();
                }
                if debug && std::mem::take(&mut first) {
                    eprintln!("primer fotograma: {:.1} ms", st.start.elapsed().as_secs_f64() * 1e3);
                }
            }
        }
        if app.finished() {
            break;
        }
        // Lo que haya pedido al dibujar no puede esperar al siguiente fotograma.
        st.serve(app, &qh)?;

        queue.flush()?;
        if queue.dispatch_pending(&mut st)? > 0 {
            continue;
        }
        let Some(guard) = queue.prepare_read() else { continue };
        let timeout = st.next_deadline().map(|t| {
            let d = t.saturating_duration_since(Instant::now());
            Timespec { tv_sec: d.as_secs() as _, tv_nsec: d.subsec_nanos() as _ }
        });
        let wl_fd = guard.connection_fd();
        let mut fds = vec![PollFd::new(&wl_fd, PollFlags::IN), PollFd::new(&*wake, PollFlags::IN)];
        if let Some(fd) = &cancel {
            fds.push(PollFd::new(fd, PollFlags::IN));
        }
        match poll(&mut fds, timeout.as_ref()) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
        if fds.get(2).is_some_and(|f| !f.revents().is_empty()) {
            break;
        }
        if !fds[1].revents().is_empty() {
            let _ = rustix::io::read(&*wake, &mut [0u8; 8]);
            let now = Instant::now();
            for w in &mut st.windows {
                w.repaint_at = Some(now);
                // Lo que avisa de fuera trae algo nuevo: no espera a la pausa.
                if let Some(next) = w.next_part {
                    w.paused_until = w.paused_until.min(next);
                }
            }
        }
        if fds[0].revents().is_empty() {
            drop(guard);
        } else {
            // Despertar sin un mensaje completo que leer no es un error.
            match guard.read() {
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                other => drop(other?),
            }
        }
        queue.dispatch_pending(&mut st)?;
    }

    st.stop_detection();
    for w in &st.windows {
        match &w.role {
            Role::Layer(l) => l.destroy(),
            Role::Xdg(s, t, decoration) => {
                // El protocolo exige soltarla antes que la ventana.
                if let Some(d) = decoration {
                    d.destroy();
                }
                t.destroy();
                s.destroy();
            }
        }
    }
    // La ventana ya no se ve, pero su superficie sigue viva hasta que el
    // compositor confirma que ha soltado el teclado: quien pega después
    // necesita que el foco haya vuelto, y eso puede tardar más de 100 ms.
    let limit = Instant::now() + Duration::from_millis(400);
    while st.keyboard_focus && Instant::now() < limit {
        queue.roundtrip(&mut st)?;
        std::thread::sleep(Duration::from_millis(2));
    }
    st.windows.iter().for_each(|w| w.surface.destroy());
    let _ = queue.roundtrip(&mut st);
    Ok(())
}

enum Role {
    Layer(ZwlrLayerSurfaceV1),
    Xdg(XdgSurface, XdgToplevel, Option<ZxdgToplevelDecorationV1>),
}

/// Rectángulo en píxeles `[x0, y0, x1, y1)`.
pub type PxRect = [i32; 4];
const EMPTY: PxRect = [i32::MAX, i32::MAX, 0, 0];

fn union(a: PxRect, b: PxRect) -> PxRect {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

struct Window {
    surface: WlSurface,
    viewport: Option<WpViewport>,
    role: Role,
    ctx: egui::Context,
    painter: Painter,
    /// Tamaño lógico.
    size: (u32, u32),
    scale: f32,
    configured: bool,
    dirty: bool,
    waiting_frame: bool,
    repaint_at: Option<Instant>,
    paused_until: Instant,
    /// Si la aplicación pinta su propio fondo, que puede cambiar sin avisar.
    opaque: bool,
    /// Lo que se ve ahora, para no repintar lo mismo.
    shapes: Vec<egui::epaint::ClippedShape>,
    /// Fotogramas iguales pintados desde el último cambio.
    settled: u8,
    /// Número del último fotograma enviado, y del último en que cambió lo de egui.
    frame: u64,
    ui_frame: u64,
    /// Si se pinta por partes, cuándo puede ir la siguiente.
    next_part: Option<Instant>,
    title: Option<String>,
    events: Vec<Event>,
    buffers: [Option<Buffer>; 2],
    on_screen: PxRect,
    margin: (i32, i32),
}

impl Window {
    fn pixel_size(&self) -> (usize, usize) {
        let px = |v: u32| ((v as f32 * self.scale).round() as usize).max(1);
        (px(self.size.0), px(self.size.1))
    }

    fn rename(&mut self, title: Option<String>) {
        if title != self.title
            && let (Some(title), Role::Xdg(_, top, _)) = (&title, &self.role)
        {
            top.set_title(title.clone());
        }
        self.title = title;
    }

    fn wants_frame(&self, now: Instant) -> bool {
        self.configured
            && !self.waiting_frame
            && (self.dirty || self.next_frame(now).is_some_and(|t| t <= now))
            && self.has_free_buffer()
    }

    /// Cuándo toca el siguiente fotograma, salvo que haya que pintarlo ya.
    fn next_frame(&self, now: Instant) -> Option<Instant> {
        let due = if self.events.is_empty() { self.repaint_at } else { Some(now) };
        due.map(|t| t.max(self.paused_until))
    }

    fn has_free_buffer(&self) -> bool {
        self.buffers.iter().any(|b| b.as_ref().is_none_or(|b| !b.busy))
    }
}

struct Buffer {
    proxy: WlBuffer,
    ptr: *mut std::ffi::c_void,
    len: usize,
    size: (usize, usize),
    busy: bool,
    painted: PxRect,
    /// Fotograma que contiene; 0 si ninguno.
    frame: u64,
}

impl Buffer {
    fn new(shm: &WlShm, qh: &QueueHandle<State>, size: (usize, usize), rgba: bool, id: (usize, usize)) -> Result<Self> {
        let len = size.0 * size.1 * 4;
        let fd = memfd_create("ui-kit", MemfdFlags::CLOEXEC)?;
        ftruncate(&fd, len as u64)?;
        // SAFETY: mapa nuevo de `len` bytes sobre un descriptor propio.
        let ptr = unsafe {
            mmap(std::ptr::null_mut(), len, ProtFlags::READ | ProtFlags::WRITE, MapFlags::SHARED, &fd, 0)?
        };
        let pool = shm.create_pool(fd.as_fd(), len as i32, qh, ());
        let format = if rgba { wl_shm::Format::Abgr8888 } else { wl_shm::Format::Argb8888 };
        let proxy = pool.create_buffer(0, size.0 as i32, size.1 as i32, size.0 as i32 * 4, format, qh, id);
        pool.destroy();
        Ok(Self { proxy, ptr, len, size, busy: false, painted: EMPTY, frame: 0 })
    }

    fn pixels(&mut self) -> &mut [Color32] {
        // SAFETY: `ptr` apunta a `len` bytes propios, alineados a página, y
        // `Color32` es `[u8; 4]` sin valores inválidos.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.cast(), self.len / 4) }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.proxy.destroy();
        // SAFETY: mapa propio, liberado una sola vez.
        let _ = unsafe { munmap(self.ptr, self.len) };
    }
}

struct Repeat {
    code: u32,
    at: Instant,
}

pub(crate) struct State {
    /// Eventos pendientes de repartir: (ventana, evento).
    app_events: Vec<(usize, Event)>,
    compositor: WlCompositor,
    shm: WlShm,
    native_rgba: bool,
    outputs: Vec<(WlOutput, OutputInfo)>,
    windows: Vec<Window>,
    seat: Option<WlSeat>,
    shapes: Option<WpCursorShapeManagerV1>,
    shape_device: Option<WpCursorShapeDeviceV1>,
    pointer: Option<WlPointer>,
    pointer_serial: u32,
    pointer_win: usize,
    pointer_pos: Pos2,
    cursor: Option<Shape>,
    inhibit_manager: Option<InhibitManager>,
    inhibitor: Option<Inhibitor>,
    detecting: Option<usize>,
    captured: Option<Shortcut>,
    keyboard: Option<Keyboard>,
    keyboard_win: usize,
    keyboard_focus: bool,
    repeat: Option<Repeat>,
    /// (teclas por segundo, retardo inicial en ms)
    repeat_info: (i32, i32),
    closed: bool,
    close_asked: bool,
    pub desk: Option<Desk>,
    /// La última pulsación: copiar exige decir cuál lo pidió.
    serial: u32,
    /// La que mantiene pulsado el botón izquierdo.
    press: Option<u32>,
    /// Lo que se arrastra desde aquí y lo que acompaña al ratón.
    dragging: Option<(WlDataSource, WlSurface, Buffer)>,
    start: Instant,
}

impl State {
    fn modifiers(&self) -> egui::Modifiers {
        self.keyboard.as_ref().map(|k| k.modifiers).unwrap_or_default()
    }

    fn push(&mut self, win: usize, event: Event) {
        self.app_events.push((win, event));
    }

    fn next_deadline(&self) -> Option<Instant> {
        // Si aún no se puede pintar, ya despertará el compositor: un plazo
        // vencido aquí haría girar el bucle sin descanso.
        let ready = self.windows.iter().filter(|w| !w.waiting_frame && w.has_free_buffer());
        let now = Instant::now();
        let repaint = ready.filter_map(|w| w.next_frame(now)).min();
        [repaint, self.repeat.as_ref().map(|r| r.at)].into_iter().flatten().min()
    }

    fn stop_detection(&mut self) {
        self.detecting = None;
        self.captured = None;
        if let Some(inhibitor) = self.inhibitor.take() {
            inhibitor.destroy();
        }
    }

    fn fire_repeat(&mut self, now: Instant) {
        let Some(r) = self.repeat.as_mut().filter(|r| r.at <= now) else { return };
        r.at = now + Duration::from_millis(1000 / self.repeat_info.0.max(1) as u64);
        let code = r.code;
        self.key_down(code, true);
    }

    fn key_down(&mut self, code: u32, repeat: bool) {
        let Some(kb) = &mut self.keyboard else { return };
        let pressed = kb.press(code);
        let (modifiers, win) = (kb.modifiers, self.keyboard_win);
        if let Some(key) = pressed.key {
            self.push(win, Event::Key { key, physical_key: None, pressed: true, repeat, modifiers });
            // En un campo de texto; fuera de él, la aplicación atiende la tecla.
            if modifiers.command_only()
                && let Some(desk) = &self.desk
                && self.windows[win].ctx.text_edit_focused()
            {
                match key {
                    egui::Key::C => self.push(win, Event::Copy),
                    egui::Key::X => self.push(win, Event::Cut),
                    egui::Key::V => desk.paste_text(),
                    _ => {}
                }
            }
        }
        if let Some(text) = pressed.text {
            self.push(win, Event::Text(text));
        }
    }

    /// Copiar, pegar y arrastrar, entre la aplicación y el escritorio.
    fn serve(&mut self, app: &mut dyn App, qh: &QueueHandle<Self>) -> Result<()> {
        let (Some(desk), Some(clipboard)) = (&mut self.desk, app.clipboard()) else { return Ok(()) };
        let (text, fresh) = desk.serve(clipboard, self.serial, qh);
        let drag = clipboard.take_drag();
        let win = self.keyboard_win;
        self.app_events.extend(text.map(|event| (win, event)));
        if fresh {
            let now = Instant::now();
            self.windows.iter_mut().for_each(|w| w.repaint_at = Some(now));
        }
        drag.map_or(Ok(()), |drag| self.start_drag(drag, qh))
    }

    fn start_drag(&mut self, drag: Drag, qh: &QueueHandle<Self>) -> Result<()> {
        let win = self.pointer_win;
        // Si ya se ha soltado el botón, no hay nada que arrastrar.
        let (Some(desk), Some(press)) = (&self.desk, self.press.take()) else { return Ok(()) };
        let scale = self.windows[win].scale.ceil().max(1.0);
        let size = ((drag.size.x * scale) as usize, (drag.size.y * scale) as usize);
        let mut buffer = Buffer::new(&self.shm, qh, size, self.native_rgba, (win, 0))?;
        let ctx = egui::Context::default();
        crate::dark_theme(&ctx);
        let mut input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, drag.size)), ..Default::default() };
        if let Some(v) = input.viewports.get_mut(&egui::ViewportId::ROOT) {
            v.native_pixels_per_point = Some(scale);
        }
        let out = ctx.run_ui(input, |ui| (drag.paint)(ui));
        let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
        let mut canvas = Canvas { width: size.0, height: size.1, pixels: buffer.pixels() };
        Painter::default().paint(&mut canvas, &prims, out.textures_delta, scale);
        if !self.native_rgba {
            swap_red_blue(&mut canvas, [0, 0, size.0 as i32, size.1 as i32]);
        }

        // No es ninguna de las ventanas: lo que se avise de ella no cuenta.
        let icon = self.compositor.create_surface(qh, usize::MAX);
        let source = desk.drag(&drag, &self.windows[win].surface, &icon, press, qh);
        icon.set_buffer_scale(scale as i32);
        icon.attach(Some(&buffer.proxy), 0, 0);
        icon.damage_buffer(0, 0, size.0 as i32, size.1 as i32);
        icon.commit();
        self.stop_dragging();
        self.dragging = Some((source, icon, buffer));
        // El compositor se queda con el ratón: nadie más dirá que se ha soltado.
        let (pos, modifiers) = (self.pointer_pos, self.modifiers());
        self.push(win, Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers });
        self.push(win, Event::PointerGone);
        Ok(())
    }

    pub fn end_drag(&mut self, source: &WlDataSource) {
        if self.dragging.as_ref().is_some_and(|(s, ..)| s == source) {
            self.stop_dragging();
        }
    }

    fn stop_dragging(&mut self) {
        if let Some((source, icon, _)) = self.dragging.take() {
            source.destroy();
            icon.destroy();
        }
    }

    fn move_floating(&mut self, win: usize, pos: (i32, i32)) {
        let w = &mut self.windows[win];
        if w.margin != pos
            && let Role::Layer(l) = &w.role
        {
            w.margin = pos;
            l.set_margin(pos.1, 0, 0, pos.0);
            w.surface.commit();
        }
    }

    fn draw(&mut self, win: usize, app: &mut dyn App, qh: &QueueHandle<Self>) -> Result<()> {
        let w = &mut self.windows[win];
        let size = w.pixel_size();
        let slot = w.buffers.iter().position(|b| b.as_ref().is_none_or(|b| !b.busy)).unwrap_or(0);
        if w.buffers[slot].as_ref().is_none_or(|b| b.size != size) {
            w.buffers[slot] = Some(Buffer::new(&self.shm, qh, size, self.native_rgba, (win, slot))?);
        }
        let buffer = w.buffers[slot].as_mut().expect("recién creado");

        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w.size.0 as f32, w.size.1 as f32))),
            time: Some(self.start.elapsed().as_secs_f64()),
            events: std::mem::take(&mut w.events),
            focused: true,
            max_texture_side: Some(8192),
            ..Default::default()
        };
        if let Some(v) = input.viewports.get_mut(&egui::ViewportId::ROOT) {
            v.native_pixels_per_point = Some(w.scale);
        }
        let out = w.ctx.run_ui(input, |ui| app.ui(win, ui));
        if let Some(desk) = &mut self.desk {
            for command in &out.platform_output.commands {
                if let egui::OutputCommand::CopyText(text) = command {
                    desk.copy_text(text, self.serial, qh);
                }
            }
        }
        let delay = out.viewport_output.values().map(|v| v.repaint_delay).min().unwrap_or(Duration::MAX);
        w.repaint_at = Instant::now().checked_add(delay).filter(|_| delay < Duration::from_secs(3600));
        let same = !w.dirty && !w.opaque && out.textures_delta.is_empty() && out.shapes == w.shapes;
        let frame = w.frame + 1;
        if !same {
            w.ui_frame = frame;
        }
        let kept = if buffer.frame >= w.ui_frame { buffer.frame } else { 0 };
        let settled = same && w.settled >= SETTLE_FRAMES;
        let shown = if settled { w.frame } else { 0 };
        let mut canvas = Canvas { width: size.0, height: size.1, pixels: buffer.pixels() };
        let parts = app.repaint(win, &mut canvas, w.scale, Frames { kept, shown, now: frame });
        if parts.is_some() && w.next_part.is_none() {
            w.next_part = Some(self.start);
        }
        if parts.as_ref().is_none_or(Vec::is_empty) && settled {
            w.paused_until = Instant::now() + UNCHANGED_PAUSE;
            if win == self.pointer_win {
                self.set_cursor(out.platform_output.cursor_icon);
            }
            return Ok(());
        }
        w.settled = if same { w.settled.saturating_add(1) } else { 0 };
        w.shapes.clone_from(&out.shapes);
        let prims = w.ctx.tessellate(out.shapes, out.pixels_per_point);

        let previous = buffer.painted;
        let mut canvas = Canvas { width: size.0, height: size.1, pixels: buffer.pixels() };
        let full = [0, 0, size.0 as i32, size.1 as i32];
        if let Some(parts) = &parts
            && kept > 0
        {
            for part in parts {
                let over = within(&prims, *part, w.scale);
                if !over.is_empty() {
                    w.painter.paint(&mut canvas, &over, Default::default(), w.scale);
                }
                if !self.native_rgba {
                    swap_red_blue(&mut canvas, *part);
                }
                w.surface.damage_buffer(part[0], part[1], part[2] - part[0], part[3] - part[1]);
            }
            if parts.is_empty() {
                w.surface.damage_buffer(0, 0, full[2], full[3]);
            }
            return self.send(win, slot, frame, out.platform_output.cursor_icon, qh);
        }
        w.opaque = parts.is_none() && app.background(win, &mut canvas, w.scale);
        let whole = w.opaque || parts.is_some();
        let painted = if whole { full } else { bounds(&prims, w.scale, full) };
        if !whole && previous[0] < previous[2] {
            for y in previous[1]..previous[3] {
                let row = y as usize * size.0;
                canvas.pixels[row + previous[0] as usize..row + previous[2] as usize].fill(Color32::TRANSPARENT);
            }
        }
        w.painter.paint(&mut canvas, &prims, out.textures_delta, w.scale);
        if !self.native_rgba {
            swap_red_blue(&mut canvas, painted);
        }
        buffer.painted = painted;

        let damage = union(w.on_screen, painted);
        w.on_screen = painted;
        if damage[0] < damage[2] {
            w.surface.damage_buffer(damage[0], damage[1], damage[2] - damage[0], damage[3] - damage[1]);
        }
        self.send(win, slot, frame, out.platform_output.cursor_icon, qh)
    }

    /// Le da al compositor lo que se acaba de pintar en ese búfer.
    fn send(&mut self, win: usize, slot: usize, frame: u64, cursor: CursorIcon, qh: &QueueHandle<Self>) -> Result<()> {
        let w = &mut self.windows[win];
        let buffer = w.buffers[slot].as_mut().expect("recién pintado");
        match &w.viewport {
            Some(v) => v.set_destination(w.size.0 as i32, w.size.1 as i32),
            None => w.surface.set_buffer_scale(w.scale as i32),
        }
        w.surface.attach(Some(&buffer.proxy), 0, 0);
        w.surface.frame(qh, win);
        w.surface.commit();
        buffer.busy = true;
        buffer.frame = frame;
        w.frame = frame;
        w.waiting_frame = true;
        w.dirty = false;
        if let Some(next) = &mut w.next_part {
            *next = Instant::now() + PARTS_PACE;
            w.paused_until = *next;
        }

        if win == self.pointer_win {
            self.set_cursor(cursor);
        }
        Ok(())
    }

    fn set_cursor(&mut self, icon: CursorIcon) {
        let shape = match icon {
            CursorIcon::PointingHand => Shape::Pointer,
            CursorIcon::Text => Shape::Text,
            CursorIcon::Crosshair => Shape::Crosshair,
            CursorIcon::Move | CursorIcon::AllScroll => Shape::Move,
            CursorIcon::Grab => Shape::Grab,
            CursorIcon::Grabbing => Shape::Grabbing,
            CursorIcon::ResizeHorizontal => Shape::EwResize,
            CursorIcon::ResizeVertical => Shape::NsResize,
            CursorIcon::ResizeNwSe => Shape::NwseResize,
            CursorIcon::ResizeNeSw => Shape::NeswResize,
            _ => Shape::Default,
        };
        if self.cursor != Some(shape)
            && let Some(dev) = &self.shape_device
        {
            dev.set_shape(self.pointer_serial, shape);
            self.cursor = Some(shape);
        }
    }

    fn configure(&mut self, win: usize, width: u32, height: u32) {
        let Some(w) = self.windows.get_mut(win) else { return };
        if width > 0 && height > 0 {
            w.size = (width, height);
        }
        w.configured = w.size.0 > 0 && w.size.1 > 0;
        w.dirty = true;
    }

    fn window_of(&self, surface: &WlSurface) -> usize {
        self.windows.iter().position(|w| &w.surface == surface).unwrap_or(0)
    }
}

fn swap_red_blue(canvas: &mut Canvas, area: PxRect) {
    for y in area[1].max(0)..area[3] {
        let row = y as usize * canvas.width;
        for p in &mut canvas.pixels[row + area[0] as usize..row + area[2] as usize] {
            let [r, g, b, a] = p.to_array();
            *p = Color32::from_rgba_premultiplied(b, g, r, a);
        }
    }
}

/// Las mallas que tocan una zona, recortadas a ella.
fn within(prims: &[egui::ClippedPrimitive], part: PxRect, scale: f32) -> Vec<egui::ClippedPrimitive> {
    let [x0, y0, x1, y1] = part.map(|v| v as f32 / scale);
    let part = Rect::from_min_max(pos2(x0, y0), pos2(x1, y1));
    let touches = |p: &&egui::ClippedPrimitive| match &p.primitive {
        egui::epaint::Primitive::Mesh(m) => !m.is_empty() && m.calc_bounds().intersect(p.clip_rect).intersect(part).is_positive(),
        _ => false,
    };
    let cut = |p: &egui::ClippedPrimitive| egui::ClippedPrimitive { clip_rect: p.clip_rect.intersect(part), ..p.clone() };
    prims.iter().filter(touches).map(cut).collect()
}

/// Zona que ocupan las mallas, recortada al lienzo.
fn bounds(prims: &[egui::ClippedPrimitive], scale: f32, full: PxRect) -> PxRect {
    let mut out = EMPTY;
    for p in prims {
        if let egui::epaint::Primitive::Mesh(m) = &p.primitive
            && !m.is_empty()
        {
            let r = m.calc_bounds().intersect(p.clip_rect);
            if r.is_positive() {
                let lo = |v: f32| (v * scale).floor() as i32 - 1;
                let hi = |v: f32| (v * scale).ceil() as i32 + 1;
                out = union(out, [lo(r.min.x), lo(r.min.y), hi(r.max.x), hi(r.max.y)]);
            }
        }
    }
    if out[0] >= out[2] || out[1] >= out[3] {
        return EMPTY;
    }
    [out[0].max(0), out[1].max(0), out[2].min(full[2]), out[3].min(full[3])]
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

impl Dispatch<WlShm, ()> for State {
    fn event(st: &mut Self, _: &WlShm, ev: wl_shm::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_shm::Event::Format { format: WEnum::Value(wl_shm::Format::Abgr8888) } = ev {
            st.native_rgba = true;
        }
    }
}

impl Dispatch<WlOutput, usize> for State {
    fn event(st: &mut Self, _: &WlOutput, ev: wl_output::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_output::Event::Name { name } = ev {
            st.outputs[*i].1.name = name;
        }
    }
}

impl Dispatch<WlSurface, usize> for State {
    fn event(st: &mut Self, _: &WlSurface, ev: wl_surface::Event, win: &usize, _: &Connection, _: &QueueHandle<Self>) {
        // Solo cuenta si el compositor no tiene escalado fraccionario.
        if let wl_surface::Event::PreferredBufferScale { factor } = ev
            && let Some(w) = st.windows.get_mut(*win)
            && w.viewport.is_none()
        {
            w.scale = factor as f32;
            w.dirty = true;
        }
    }
}

impl Dispatch<WpFractionalScaleV1, usize> for State {
    fn event(
        st: &mut Self,
        _: &WpFractionalScaleV1,
        ev: wp_fractional_scale_v1::Event,
        win: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = ev
            && let Some(w) = st.windows.get_mut(*win)
        {
            w.scale = scale as f32 / 120.0;
            w.dirty = true;
        }
    }
}

impl Dispatch<WlBuffer, (usize, usize)> for State {
    fn event(
        st: &mut Self,
        proxy: &WlBuffer,
        ev: wl_buffer::Event,
        (win, slot): &(usize, usize),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = ev
            && let Some(b) = st.windows[*win].buffers[*slot].as_mut().filter(|b| &b.proxy == proxy)
        {
            b.busy = false;
        }
    }
}

impl Dispatch<WlCallback, usize> for State {
    fn event(st: &mut Self, _: &WlCallback, ev: wl_callback::Event, win: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_callback::Event::Done { .. } = ev {
            st.windows[*win].waiting_frame = false;
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, usize> for State {
    fn event(
        st: &mut Self,
        ls: &ZwlrLayerSurfaceV1,
        ev: zwlr_layer_surface_v1::Event,
        win: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match ev {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => {
                ls.ack_configure(serial);
                st.configure(*win, width, height);
            }
            zwlr_layer_surface_v1::Event::Closed => st.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<XdgWmBase, ()> for State {
    fn event(_: &mut Self, base: &XdgWmBase, ev: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = ev {
            base.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, usize> for State {
    fn event(st: &mut Self, xs: &XdgSurface, ev: xdg_surface::Event, win: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = ev {
            xs.ack_configure(serial);
            st.configure(*win, 0, 0);
        }
    }
}

impl Dispatch<XdgToplevel, usize> for State {
    fn event(st: &mut Self, _: &XdgToplevel, ev: xdg_toplevel::Event, win: &usize, _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            xdg_toplevel::Event::Configure { width, height, .. } if width > 0 && height > 0 => {
                st.windows[*win].size = (width as u32, height as u32);
            }
            xdg_toplevel::Event::Close => st.close_asked = true,
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(st: &mut Self, seat: &WlSeat, ev: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = ev else { return };
        if caps.contains(wl_seat::Capability::Keyboard) && st.keyboard.is_none() {
            seat.get_keyboard(qh, ());
        }
        if caps.contains(wl_seat::Capability::Pointer) && st.pointer.is_none() {
            let pointer = seat.get_pointer(qh, ());
            st.shape_device = st.shapes.as_ref().map(|m| m.get_pointer(&pointer, qh, ()));
            st.pointer = Some(pointer);
        }
    }
}

impl Dispatch<WlKeyboard, ()> for State {
    fn event(st: &mut Self, _: &WlKeyboard, ev: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
                st.keyboard = Keyboard::new(fd, size as usize);
            }
            wl_keyboard::Event::Enter { surface, .. } => {
                st.keyboard_win = st.window_of(&surface);
                st.keyboard_focus = true;
                st.push(st.keyboard_win, Event::WindowFocused(true));
            }
            wl_keyboard::Event::Leave { .. } => {
                st.repeat = None;
                st.keyboard_focus = false;
                // Sin el teclado no se sabe cuándo se sueltan.
                if let Some(kb) = &mut st.keyboard {
                    kb.update_modifiers(0, 0, 0, 0);
                    st.push(st.keyboard_win, Event::ModifiersChanged(Default::default()));
                }
            }
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                if let Some(kb) = &mut st.keyboard {
                    kb.update_modifiers(mods_depressed, mods_latched, mods_locked, group);
                    let event = Event::ModifiersChanged(kb.modifiers);
                    st.push(st.keyboard_win, event);
                }
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => st.repeat_info = (rate, delay),
            wl_keyboard::Event::Key { serial, key: code, state: WEnum::Value(state), .. } => {
                st.serial = serial;
                // No pasar la combinación a compose, la repetición o los
                // controles de egui (en particular, Esc no cierra la ventana).
                if let Some(win) = st.detecting {
                    if state == wl_keyboard::KeyState::Pressed && st.captured.is_none() {
                        st.captured = st.keyboard.as_ref().and_then(|kb| kb.shortcut(code));
                        st.windows[win].dirty = true;
                    }
                    return;
                }
                if state == wl_keyboard::KeyState::Pressed {
                    st.key_down(code, false);
                    if st.repeat_info.0 > 0 && st.keyboard.as_ref().is_some_and(|k| k.repeats(code)) {
                        let at = Instant::now() + Duration::from_millis(st.repeat_info.1.max(1) as u64);
                        st.repeat = Some(Repeat { code, at });
                    }
                } else {
                    if st.repeat.as_ref().is_some_and(|r| r.code == code) {
                        st.repeat = None;
                    }
                    if let Some(key) = st.keyboard.as_ref().and_then(|k| k.key(code)) {
                        let modifiers = st.modifiers();
                        let event = Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers };
                        st.push(st.keyboard_win, event);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(st: &mut Self, _: &WlPointer, ev: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            wl_pointer::Event::Enter { serial, surface, surface_x, surface_y } => {
                st.pointer_serial = serial;
                st.pointer_win = st.window_of(&surface);
                st.pointer_pos = pos2(surface_x as f32, surface_y as f32);
                st.cursor = None;
                st.set_cursor(CursorIcon::Default);
                st.push(st.pointer_win, Event::PointerMoved(st.pointer_pos));
            }
            wl_pointer::Event::Leave { .. } => st.push(st.pointer_win, Event::PointerGone),
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                st.pointer_pos = pos2(surface_x as f32, surface_y as f32);
                st.push(st.pointer_win, Event::PointerMoved(st.pointer_pos));
            }
            wl_pointer::Event::Button { serial, button, state: WEnum::Value(state), .. } => {
                st.serial = serial;
                let button = match button {
                    0x110 => egui::PointerButton::Primary,
                    0x111 => egui::PointerButton::Secondary,
                    0x112 => egui::PointerButton::Middle,
                    // Atrás y adelante; según el ratón, llegan con un código u otro.
                    0x113 | 0x116 => egui::PointerButton::Extra1,
                    0x114 | 0x115 => egui::PointerButton::Extra2,
                    _ => return,
                };
                let pressed = state == wl_pointer::ButtonState::Pressed;
                if button == egui::PointerButton::Primary {
                    st.press = pressed.then_some(serial);
                }
                let event = Event::PointerButton {
                    pos: st.pointer_pos,
                    button,
                    pressed,
                    modifiers: st.modifiers(),
                };
                st.push(st.pointer_win, event);
            }
            wl_pointer::Event::Axis { axis: WEnum::Value(axis), value, .. } => {
                let v = -value as f32 * 3.0;
                let delta = if axis == wl_pointer::Axis::VerticalScroll { vec2(0.0, v) } else { vec2(v, 0.0) };
                let event = Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta,
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: st.modifiers(),
                };
                st.push(st.pointer_win, event);
            }
            _ => {}
        }
    }
}

delegate_noop!(State: WlCompositor);
delegate_noop!(State: WlShmPool);
delegate_noop!(State: WpCursorShapeManagerV1);
delegate_noop!(State: WpCursorShapeDeviceV1);
delegate_noop!(State: WpFractionalScaleManagerV1);
delegate_noop!(State: WpViewporter);
delegate_noop!(State: WpViewport);
delegate_noop!(State: ZwlrLayerShellV1);
delegate_noop!(State: ZxdgDecorationManagerV1);
delegate_noop!(State: ignore ZxdgToplevelDecorationV1);
delegate_noop!(State: ZxdgImporterV2);
delegate_noop!(State: ignore ZxdgImportedV2);

delegate_noop!(State: InhibitManager);
delegate_noop!(State: ignore Inhibitor);
