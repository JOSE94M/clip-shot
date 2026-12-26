//! El panel de COSMIC entrega una conexión Wayland privada al applet.
//! Una superficie pequeña permanente y un xdg_popup solo mientras se usa.
use crate::{H, ID, Pulse, W};
use anyhow::Result;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{MemfdFlags, memfd_create},
};
use std::{
    fs::File,
    os::{fd::AsFd, unix::fs::FileExt},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use ui_kit::{
    Canvas, Painter,
    egui::{self, Color32, Event, Pos2, Rect, pos2, vec2},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_keyboard::{self, WlKeyboard},
        wl_pointer::{self, WlPointer},
        wl_registry::WlRegistry,
        wl_seat::{self, WlSeat},
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::{self, WlSurface},
    },
};
use wayland_protocols::xdg::shell::client::{
    xdg_popup::{self, XdgPopup},
    xdg_positioner::{Anchor, ConstraintAdjustment, Gravity, XdgPositioner},
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};

type Q = QueueHandle<Panel>;

struct Buffer {
    file: File,
    proxy: WlBuffer,
    busy: Arc<AtomicBool>,
    size: (i32, i32),
}
impl Buffer {
    fn new(shm: &WlShm, q: &Q, w: i32, h: i32) -> Result<Self> {
        let file = File::from(memfd_create(c"pulso", MemfdFlags::CLOEXEC)?);
        file.set_len((w * h * 4) as u64)?;
        let pool = shm.create_pool(file.as_fd(), w * h * 4, q, ());
        let busy = Arc::new(AtomicBool::new(false));
        let proxy = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, q, busy.clone());
        pool.destroy();
        Ok(Self {
            file,
            proxy,
            busy,
            size: (w, h),
        })
    }
}
impl Drop for Buffer {
    fn drop(&mut self) {
        self.proxy.destroy();
    }
}

struct Renderer {
    ctx: egui::Context,
    painter: Painter,
    pixels: Vec<Color32>,
    events: Vec<Event>,
}
impl Renderer {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ui_kit::dark_theme(&ctx);
        Self {
            ctx,
            painter: Painter::default(),
            pixels: vec![],
            events: vec![],
        }
    }

    fn paint(
        &mut self,
        pulse: &mut Pulse,
        size: (i32, i32),
        scale: i32,
        popup: bool,
        now: f64,
        file: &File,
    ) -> Result<bool> {
        let (w, h) = (size.0 * scale, size.1 * scale);
        let r = Rect::from_min_size(Pos2::ZERO, vec2(size.0 as f32, size.1 as f32));
        // Algunos controles se dibujan antes de procesar el clic.
        let repaint = self
            .events
            .iter()
            .any(|e| matches!(e, Event::PointerButton { pressed: false, .. }));
        let mut input = egui::RawInput {
            screen_rect: Some(r),
            time: Some(now),
            events: std::mem::take(&mut self.events),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(scale as f32);
        let out = self.ctx.run_ui(input, |ui| {
            if popup {
                pulse.screen(ui);
            } else {
                pulse.strip(ui.painter(), r, &pulse.config);
            }
        });
        let prims = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        self.pixels.resize((w * h) as usize, Color32::TRANSPARENT);
        self.pixels.fill(Color32::TRANSPARENT);
        let mut canvas = Canvas {
            width: w as usize,
            height: h as usize,
            pixels: &mut self.pixels,
        };
        self.painter.paint(
            &mut canvas,
            &prims,
            out.textures_delta,
            out.pixels_per_point,
        );
        let bytes = canvas.bytes_mut();
        for rgba in bytes.as_chunks_mut::<4>().0 {
            rgba.swap(0, 2);
        }
        file.write_all_at(bytes, 0)?;
        Ok(repaint)
    }
}

struct Surface {
    wl: WlSurface,
    xdg: XdgSurface,
    configured: bool,
    dirty: bool,
    scale: i32,
    renderer: Renderer,
    buffers: Vec<Buffer>,
}
impl Surface {
    fn new(comp: &WlCompositor, base: &XdgWmBase, q: &Q, popup: bool) -> Self {
        let wl = comp.create_surface(q, popup);
        let xdg = base.get_xdg_surface(&wl, q, popup);
        Self {
            wl,
            xdg,
            configured: false,
            dirty: true,
            scale: 1,
            renderer: Renderer::new(),
            buffers: vec![],
        }
    }

    fn draw(
        &mut self,
        q: &Q,
        shm: &WlShm,
        pulse: &mut Pulse,
        size: (i32, i32),
        popup: bool,
        now: f64,
    ) -> Result<()> {
        if !self.configured || !self.dirty {
            return Ok(());
        }
        let (w, h) = (size.0 * self.scale, size.1 * self.scale);
        self.buffers.retain(|b| b.size == (w, h));
        let buffer = match self
            .buffers
            .iter()
            .position(|b| !b.busy.load(Ordering::Relaxed))
        {
            Some(i) => i,
            None if self.buffers.len() < 2 => {
                self.buffers.push(Buffer::new(shm, q, w, h)?);
                self.buffers.len() - 1
            }
            None => return Ok(()),
        };
        let b = &self.buffers[buffer];
        let repaint = self
            .renderer
            .paint(pulse, size, self.scale, popup, now, &b.file)?;
        b.busy.store(true, Ordering::Relaxed);
        self.wl.set_buffer_scale(self.scale);
        self.xdg.set_window_geometry(0, 0, size.0, size.1);
        self.wl.attach(Some(&b.proxy), 0, 0);
        self.wl.damage_buffer(0, 0, w, h);
        self.wl.commit();
        self.dirty = repaint;
        Ok(())
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        self.xdg.destroy();
        self.wl.destroy();
    }
}

struct Popup {
    role: XdgPopup,
    surface: Surface,
}
impl Drop for Popup {
    fn drop(&mut self) {
        self.role.destroy();
    }
}

struct Panel {
    pulse: Pulse,
    comp: WlCompositor,
    base: XdgWmBase,
    seat: WlSeat,
    bar: Surface,
    popup: Option<Popup>,
    size: (i32, i32),
    in_popup: bool,
    cursor: Pos2,
    done: bool,
    next_frame: Instant,
}

impl Panel {
    fn dismiss(&mut self) {
        self.popup = None;
        self.in_popup = false;
        self.pulse.cancel_settings();
        self.pulse.close = false;
    }

    fn toggle(&mut self, q: &Q, serial: u32, settings: bool) {
        if self.popup.is_some() {
            self.dismiss();
            return;
        }
        let position = self.base.create_positioner(q, ());
        position.set_size(W as i32, H as i32);
        position.set_anchor_rect(0, 0, self.size.0, self.size.1);
        let below = std::env::var("COSMIC_PANEL_ANCHOR").as_deref() != Ok("Bottom");
        position.set_anchor(if below { Anchor::Bottom } else { Anchor::Top });
        position.set_gravity(if below { Gravity::Bottom } else { Gravity::Top });
        position.set_offset(0, if below { 5 } else { -5 });
        position.set_constraint_adjustment(
            ConstraintAdjustment::SlideX
                | ConstraintAdjustment::FlipY
                | ConstraintAdjustment::SlideY,
        );
        // Recoger el tema compartido al abrir, sin sondear archivos en cada muestra.
        if self.pulse.config.tema.is_none() {
            crate::theme::activate(None);
        }
        let surface = Surface::new(&self.comp, &self.base, q, true);
        let role = surface.xdg.get_popup(Some(&self.bar.xdg), &position, q, ());
        position.destroy();
        role.grab(&self.seat, serial);
        surface.wl.commit();
        if settings {
            self.pulse.settings = Some(0);
            self.pulse.draft = self.pulse.config.clone();
        }
        self.popup = Some(Popup { role, surface });
        self.next_frame = Instant::now();
    }

    fn input(&mut self, event: Event) {
        if let Some(popup) = &mut self.popup {
            let surface = &mut popup.surface;
            if matches!(event, Event::PointerMoved(_))
                && matches!(surface.renderer.events.last(), Some(Event::PointerMoved(_)))
            {
                surface.renderer.events.pop();
            }
            surface.renderer.events.push(event);
            surface.dirty = true;
        }
    }

    fn surface(&mut self, popup: bool) -> Option<&mut Surface> {
        if popup {
            self.popup.as_mut().map(|p| &mut p.surface)
        } else {
            Some(&mut self.bar)
        }
    }
}

pub fn run(pulse: Pulse) -> Result<()> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Panel>(&conn)?;
    let q = queue.handle();
    let comp = globals.bind(&q, 4..=6, ())?;
    let shm = globals.bind(&q, 1..=1, ())?;
    let base = globals.bind(&q, 1..=6, ())?;
    let seat = globals.bind(&q, 1..=8, ())?;
    let bar = Surface::new(&comp, &base, &q, false);
    let role = bar.xdg.get_toplevel(&q, ());
    role.set_app_id(ID.into());
    role.set_title("Pulso".into());
    let height = match std::env::var("COSMIC_PANEL_SIZE").as_deref() {
        Ok("XS") => 24,
        Ok("M") => 32,
        Ok("L") => 36,
        Ok("XL") => 40,
        _ => 28,
    };
    let size = (pulse.config.panel_width() as i32, height);
    bar.wl.commit();
    let start = Instant::now();
    let mut st = Panel {
        pulse,
        comp,
        base,
        seat,
        bar,
        popup: None,
        size,
        in_popup: false,
        cursor: Pos2::ZERO,
        done: false,
        next_frame: start,
    };
    while !st.done {
        queue.dispatch_pending(&mut st)?;
        let now = Instant::now();
        if st.pulse.tick(now) {
            st.bar.dirty = true;
            if let Some(popup) = &mut st.popup {
                popup.surface.dirty = true;
            }
        }
        let mut deadline = (!st.pulse.paused).then_some(st.pulse.due);
        if let Some(popup) = &mut st.popup
            && popup.surface.dirty
            && popup.surface.configured
        {
            if now >= st.next_frame {
                let old = st.pulse.config.clone();
                popup.surface.draw(
                    &q,
                    &shm,
                    &mut st.pulse,
                    (W as i32, H as i32),
                    true,
                    start.elapsed().as_secs_f64(),
                )?;
                st.next_frame = now + Duration::from_millis(16);
                if old != st.pulse.config {
                    st.size.0 = st.pulse.config.panel_width() as i32;
                    st.bar.dirty = true;
                }
                deadline = (!st.pulse.paused).then_some(st.pulse.due);
                if st.pulse.close {
                    st.dismiss();
                }
            }
            if st.popup.as_ref().is_some_and(|p| {
                p.surface.dirty
                    && p.surface
                        .buffers
                        .iter()
                        .any(|b| !b.busy.load(Ordering::Relaxed))
            }) {
                deadline = Some(deadline.map_or(st.next_frame, |d| d.min(st.next_frame)));
            }
        }
        st.bar.draw(
            &q,
            &shm,
            &mut st.pulse,
            st.size,
            false,
            start.elapsed().as_secs_f64(),
        )?;
        if st.done {
            break;
        }
        queue.flush()?;
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let timeout = deadline.map(|t| {
            let d = t.saturating_duration_since(Instant::now());
            Timespec {
                tv_sec: d.as_secs() as _,
                tv_nsec: d.subsec_nanos() as _,
            }
        });
        let fd = guard.connection_fd();
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        match poll(&mut fds, timeout.as_ref()) {
            Ok(0) | Err(rustix::io::Errno::INTR) => continue,
            Ok(_) => {
                if let Err(e) = guard.read() {
                    if matches!(&e, wayland_client::backend::WaylandError::Io(err) if err.kind() == std::io::ErrorKind::WouldBlock)
                    {
                        continue;
                    }
                    return Err(e.into());
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    st.dismiss();
    role.destroy();
    Ok(())
}

impl Dispatch<WlRegistry, GlobalListContents> for Panel {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &Q,
    ) {
    }
}
impl Dispatch<WlBuffer, Arc<AtomicBool>> for Panel {
    fn event(
        _: &mut Self,
        _: &WlBuffer,
        _: wayland_client::protocol::wl_buffer::Event,
        busy: &Arc<AtomicBool>,
        _: &Connection,
        _: &Q,
    ) {
        busy.store(false, Ordering::Relaxed);
    }
}
impl Dispatch<XdgWmBase, ()> for Panel {
    fn event(_: &mut Self, b: &XdgWmBase, e: xdg_wm_base::Event, _: &(), _: &Connection, _: &Q) {
        if let xdg_wm_base::Event::Ping { serial } = e {
            b.pong(serial);
        }
    }
}
impl Dispatch<XdgSurface, bool> for Panel {
    fn event(
        st: &mut Self,
        x: &XdgSurface,
        e: xdg_surface::Event,
        popup: &bool,
        _: &Connection,
        _: &Q,
    ) {
        if let xdg_surface::Event::Configure { serial } = e
            && let Some(s) = st.surface(*popup)
            && *x == s.xdg
        {
            x.ack_configure(serial);
            s.configured = true;
            s.dirty = true;
        }
    }
}
impl Dispatch<WlSurface, bool> for Panel {
    fn event(
        st: &mut Self,
        x: &WlSurface,
        e: wl_surface::Event,
        popup: &bool,
        _: &Connection,
        _: &Q,
    ) {
        if let wl_surface::Event::PreferredBufferScale { factor } = e
            && let Some(s) = st.surface(*popup)
            && *x == s.wl
        {
            s.scale = factor.clamp(1, 4);
            s.dirty = true;
        }
    }
}
impl Dispatch<XdgToplevel, ()> for Panel {
    fn event(
        st: &mut Self,
        _: &XdgToplevel,
        e: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &Q,
    ) {
        match e {
            xdg_toplevel::Event::Close => st.done = true,
            xdg_toplevel::Event::Configure { height, .. } if (16..=80).contains(&height) => {
                st.size.1 = height;
                st.bar.dirty = true;
            }
            _ => (),
        }
    }
}
impl Dispatch<XdgPopup, ()> for Panel {
    fn event(st: &mut Self, x: &XdgPopup, e: xdg_popup::Event, _: &(), _: &Connection, _: &Q) {
        if matches!(e, xdg_popup::Event::PopupDone)
            && st.popup.as_ref().is_some_and(|p| p.role == *x)
        {
            st.dismiss();
        }
    }
}
impl Dispatch<WlSeat, ()> for Panel {
    fn event(_: &mut Self, seat: &WlSeat, e: wl_seat::Event, _: &(), _: &Connection, q: &Q) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(c),
        } = e
        {
            if c.contains(wl_seat::Capability::Pointer) {
                seat.get_pointer(q, ());
            }
            if c.contains(wl_seat::Capability::Keyboard) {
                seat.get_keyboard(q, ());
            }
        }
    }
}
impl Dispatch<WlKeyboard, ()> for Panel {
    fn event(st: &mut Self, _: &WlKeyboard, e: wl_keyboard::Event, _: &(), _: &Connection, _: &Q) {
        if let wl_keyboard::Event::Key {
            key: 1,
            state: WEnum::Value(wl_keyboard::KeyState::Pressed),
            ..
        } = e
        {
            if st.pulse.settings.is_some() {
                st.pulse.cancel_settings();
                st.input(Event::PointerGone);
            } else {
                st.dismiss();
            }
        }
    }
}
impl Dispatch<WlPointer, ()> for Panel {
    fn event(st: &mut Self, _: &WlPointer, e: wl_pointer::Event, _: &(), _: &Connection, q: &Q) {
        use wl_pointer::Event as P;
        match e {
            P::Enter {
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                st.in_popup = st.popup.as_ref().is_some_and(|p| p.surface.wl == surface);
                st.cursor = pos2(surface_x as _, surface_y as _);
                if st.in_popup {
                    st.input(Event::PointerMoved(st.cursor));
                }
            }
            P::Leave { .. } => {
                if st.in_popup {
                    st.input(Event::PointerGone);
                }
                st.in_popup = false;
            }
            P::Motion {
                surface_x,
                surface_y,
                ..
            } if st.in_popup => {
                st.cursor = pos2(surface_x as _, surface_y as _);
                st.input(Event::PointerMoved(st.cursor));
            }
            P::Button {
                button,
                serial,
                state: WEnum::Value(v),
                ..
            } => {
                let pressed = v == wl_pointer::ButtonState::Pressed;
                if st.in_popup && button == 0x110 {
                    st.input(Event::PointerButton {
                        pos: st.cursor,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                } else if !st.in_popup && pressed && matches!(button, 0x110 | 0x111) {
                    st.toggle(q, serial, button == 0x111);
                }
            }
            _ => (),
        }
    }
}
delegate_noop!(Panel:WlCompositor);
delegate_noop!(Panel:WlShmPool);
delegate_noop!(Panel:ignore WlShm);
delegate_noop!(Panel:XdgPositioner);

/// El mismo dibujo y volcado de la barra sin depender de un compositor.
pub fn measure(mut pulse: Pulse) -> Result<()> {
    fn cpu() -> Result<u64> {
        let stats = std::fs::read_to_string("/proc/self/schedstat")?;
        Ok(stats.split_whitespace().next().unwrap_or("").parse()?)
    }
    let file = File::from(memfd_create(c"pulso-bench", MemfdFlags::CLOEXEC)?);
    let size = (pulse.config.panel_width() as i32, 24);
    file.set_len((size.0 * size.1 * 4) as u64)?;
    let mut renderer = Renderer::new();
    let start = Instant::now();
    renderer.paint(&mut pulse, size, 1, false, 0., &file)?;
    std::thread::sleep(pulse.due.saturating_duration_since(Instant::now()));
    pulse.tick(Instant::now());
    renderer.paint(
        &mut pulse,
        size,
        1,
        false,
        start.elapsed().as_secs_f64(),
        &file,
    )?;
    let begin = Instant::now();
    let baseline = cpu()?;
    for _ in 0..10 {
        std::thread::sleep(pulse.due.saturating_duration_since(Instant::now()));
        pulse.tick(Instant::now());
        renderer.paint(
            &mut pulse,
            size,
            1,
            false,
            start.elapsed().as_secs_f64(),
            &file,
        )?;
    }
    let consumed = cpu()? - baseline;
    let elapsed = begin.elapsed().as_secs_f64();
    let status = std::fs::read_to_string("/proc/self/status")?;
    println!(
        "10 actualizaciones en {elapsed:.2} s, {:.4} % de un núcleo, {:.0} µs de CPU por actualización",
        consumed as f64 / 1e7 / elapsed,
        consumed as f64 / 1e4
    );
    for line in status
        .lines()
        .filter(|l| l.starts_with("VmRSS:") || l.starts_with("RssAnon:"))
    {
        println!("{line}");
    }
    Ok(())
}
