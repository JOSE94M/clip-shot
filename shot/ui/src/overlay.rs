use ui_kit::palette;
use crate::{Settings, Shot, toolbar};
use shot_capture::Frame;
use shot_config::Config;
use shot_editor::{Kind, P, Scene, Shape, Style, Tool, draw, p, tiny_skia::PixmapMut};
use ui_kit::{
    App, Canvas, OutputInfo,
    egui::{
        self, Align2, Color32, CursorIcon, Event, FontId, Key, Modifiers, Pos2, Rect, Stroke, StrokeKind, Vec2, pos2,
        vec2,
    },
};

/// Qué hacer con la captura al cerrar.
pub enum Outcome {
    Cancel,
    Copy(Shot),
    Save(Shot),
    Pin(Shot),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Request {
    Copy,
    Save,
    Pin,
    Cancel,
}

/// Lo que se está haciendo con el botón pulsado.
#[derive(Clone, Copy, PartialEq)]
enum Drag {
    /// Selección nueva desde un punto.
    New(Pos2),
    /// Mover la selección: punto agarrado respecto a su esquina.
    Move(Vec2),
    /// Cambiar de tamaño: qué lados se mueven (-1, 0 o 1 por eje).
    Resize(i8, i8),
    /// Figura en curso (`draft`).
    Shape,
    /// Mover la figura elegida; último punto.
    MoveShape(P),
}

struct Screen {
    name: String,
    width: usize,
    height: usize,
    /// Captura limpia.
    base: Vec<Color32>,
    /// La misma, oscurecida.
    dim: Vec<Color32>,
}

/// Capa a pantalla completa con la imagen congelada de cada monitor.
pub struct Overlay {
    screens: Vec<Screen>,
    /// Ventana → pantalla.
    windows: Vec<usize>,
    /// Píxeles por punto de cada ventana.
    scale: Vec<f32>,
    size: Vec<Vec2>,
    /// Ventana donde está la selección.
    active: usize,
    pub(crate) selection: Option<Rect>,
    drag: Option<Drag>,
    pub(crate) tool: Tool,
    pub(crate) style: Style,
    pub(crate) scene: Scene,
    draft: Option<Shape>,
    /// Figura elegida con la herramienta de mover.
    pub(crate) picked: Option<usize>,
    /// Captura con las figuras confirmadas, y a qué versión corresponde.
    cache: Vec<Color32>,
    cached: Option<(u64, usize, Option<usize>)>,
    magnifier: bool,
    pointer: Option<(usize, Pos2)>,
    pub(crate) hex: String,
    /// Tamaño tal como se está escribiendo en la barra.
    pub(crate) number: String,
    pub(crate) settings: Option<Settings>,
    result: Option<Request>,
}

const HANDLE: f32 = 9.0;
const MIN_SIZE: f32 = 4.0;

fn colors(rgba: Vec<u8>) -> Vec<Color32> {
    rgba.as_chunks::<4>().0.iter().map(|c| Color32::from_rgb(c[0], c[1], c[2])).collect()
}

fn darken(px: &[Color32]) -> Vec<Color32> {
    let k = |v: u8| ((v as u32 * 115) >> 8) as u8;
    px.iter().map(|c| Color32::from_rgb(k(c.r()), k(c.g()), k(c.b()))).collect()
}

impl Overlay {
    pub fn new(frames: Vec<Frame>, config: &Config) -> Self {
        let color = config.rgb();
        // Oscurecer varios monitores grandes se nota: uno por hilo.
        let screens = std::thread::scope(|s| {
            let jobs: Vec<_> = frames
                .into_iter()
                .map(|f| {
                    s.spawn(move || {
                        let base = colors(f.pixels);
                        let dim = darken(&base);
                        Screen { name: f.name, width: f.width as usize, height: f.height as usize, base, dim }
                    })
                })
                .collect();
            jobs.into_iter().filter_map(|j| j.join().ok()).collect()
        });
        Self {
            screens,
            windows: Vec::new(),
            scale: Vec::new(),
            size: Vec::new(),
            active: 0,
            selection: None,
            drag: None,
            tool: Tool::Move,
            style: Style {
                color,
                width: config.stroke_width.clamp(1.0, 24.0),
                text_size: 24.0,
                filled: false,
                bold: false,
                pill: false,
            },
            number: String::new(),
            scene: Scene::default(),
            draft: None,
            picked: None,
            cache: Vec::new(),
            cached: None,
            magnifier: config.magnifier,
            pointer: None,
            hex: toolbar::to_hex(color),
            settings: None,
            result: None,
        }
    }

    /// Resultado, una vez cerrada la ventana.
    pub fn outcome(mut self) -> Outcome {
        self.commit_draft();
        let shot = self.render();
        match (self.result, shot) {
            (Some(Request::Copy), Some(s)) => Outcome::Copy(s),
            (Some(Request::Save), Some(s)) => Outcome::Save(s),
            (Some(Request::Pin), Some(s)) => Outcome::Pin(s),
            _ => Outcome::Cancel,
        }
    }

    pub(crate) fn finish(&mut self, r: Request) {
        if r == Request::Cancel || self.selection.is_some() {
            self.result = Some(r);
        }
    }

    pub(crate) fn typing(&self) -> bool {
        matches!(&self.draft, Some(Shape { kind: Kind::Text(..), .. })) && self.drag.is_none()
    }

    pub(crate) fn set_tool(&mut self, tool: Tool) {
        self.commit_draft();
        self.tool = tool;
        self.picked = None;
    }

    /// Aplica el estilo actual a lo que se esté editando.
    pub(crate) fn restyle(&mut self) {
        if let Some(d) = &mut self.draft {
            d.style = self.style;
        } else if let Some((i, shape)) = self.picked.and_then(|i| Some((i, self.scene.get(i)?.clone()))) {
            self.scene.replace(i, Shape { style: self.style, ..shape });
        }
    }

    /// Si el tamaño que se ajusta ahora es el de la letra y no el grosor.
    pub(crate) fn sizing_text(&self) -> bool {
        let picked = self.picked.and_then(|i| self.scene.get(i));
        self.tool == Tool::Text || picked.is_some_and(|s| matches!(s.kind, Kind::Text(..)))
    }

    /// Tamaño que se ajusta ahora y sus límites.
    pub(crate) fn sizing(&mut self) -> (&mut f32, std::ops::RangeInclusive<f32>) {
        if self.sizing_text() { (&mut self.style.text_size, 8.0..=200.0) } else { (&mut self.style.width, 1.0..=24.0) }
    }

    pub(crate) fn resize_stroke(&mut self, steps: f32) {
        let (value, range) = self.sizing();
        *value = (*value + steps).clamp(*range.start(), *range.end());
        self.restyle();
    }

    pub(crate) fn delete_picked(&mut self) {
        if let Some(i) = self.picked.take() {
            self.scene.remove(i);
        }
    }

    pub(crate) fn undo(&mut self) {
        if self.draft.take().is_none() {
            self.scene.undo();
        }
        self.picked = None;
    }

    pub(crate) fn redo(&mut self) {
        self.scene.redo();
        self.picked = None;
    }

    fn commit_draft(&mut self) {
        let Some(d) = self.draft.take() else { return };
        match self.picked.take() {
            Some(i) => self.scene.replace(i, d),
            None => self.scene.add(d),
        }
    }

    fn screen(&self, win: usize) -> &Screen {
        &self.screens[self.windows[win]]
    }

    /// Píxeles de la captura por punto de la ventana.
    fn ratio(&self, win: usize) -> Vec2 {
        let s = self.screen(win);
        vec2(s.width as f32, s.height as f32) / self.size[win].max(vec2(1.0, 1.0))
    }

    fn to_image(&self, q: Pos2) -> P {
        let r = self.ratio(self.active);
        p(q.x * r.x, q.y * r.y)
    }

    /// Selección en píxeles de la captura: `[x0, y0, x1, y1)`.
    fn crop(&self) -> Option<[usize; 4]> {
        let (sel, r, s) = (self.selection?, self.ratio(self.active), self.screen(self.active));
        let x = |v: f32| ((v * r.x).round().max(0.0) as usize).min(s.width);
        let y = |v: f32| ((v * r.y).round().max(0.0) as usize).min(s.height);
        let c = [x(sel.min.x), y(sel.min.y), x(sel.max.x), y(sel.max.y)];
        (c[0] < c[2] && c[1] < c[3]).then_some(c)
    }

    fn refresh_cache(&mut self) {
        // Mientras se mueve una figura confirmada, se dibuja como borrador.
        let hidden = self.picked.filter(|_| self.draft.is_some());
        let key = (self.scene.version, self.active, hidden);
        if self.cached == Some(key) {
            return;
        }
        let screen = &self.screens[self.windows[self.active]];
        self.cache.clear();
        self.cache.extend_from_slice(&screen.base);
        let (w, h) = (screen.width, screen.height);
        let mut canvas = Canvas { width: w, height: h, pixels: &mut self.cache };
        if let Some(mut pm) = PixmapMut::from_bytes(canvas.bytes_mut(), w as u32, h as u32) {
            for (_, shape) in self.scene.shapes().enumerate().filter(|(i, _)| Some(*i) != hidden) {
                draw(&mut pm, shape);
            }
        }
        self.cached = Some(key);
    }

    /// Recorte con las figuras ya aplanadas.
    fn flatten(&mut self) -> Option<(Vec<Color32>, usize, usize)> {
        let c = self.crop()?;
        self.refresh_cache();
        let stride = self.screen(self.active).width;
        let (w, h) = (c[2] - c[0], c[3] - c[1]);
        let mut out = Vec::with_capacity(w * h);
        for y in c[1]..c[3] {
            out.extend_from_slice(&self.cache[y * stride + c[0]..y * stride + c[2]]);
        }
        if let Some(d) = &self.draft {
            let mut d = d.clone();
            d.translate(-(c[0] as f32), -(c[1] as f32));
            let mut canvas = Canvas { width: w, height: h, pixels: &mut out };
            if let Some(mut pm) = PixmapMut::from_bytes(canvas.bytes_mut(), w as u32, h as u32) {
                draw(&mut pm, &d);
            }
        }
        Some((out, w, h))
    }

    /// Selección y alrededores a tamaño real, copiando cada píxel una vez: en
    /// 4K, cada copia de la pantalla cuesta unos 3 ms.
    fn paint_direct(&mut self, canvas: &mut Canvas, [x0, y0, x1, y1]: [usize; 4]) {
        self.refresh_cache();
        let w = canvas.width;
        for y in y0..y1 {
            canvas.pixels[y * w + x0..y * w + x1].copy_from_slice(&self.cache[y * w + x0..y * w + x1]);
        }
        let h = canvas.height as u32;
        if let Some(d) = &self.draft
            && let Some(mut pm) = PixmapMut::from_bytes(canvas.bytes_mut(), w as u32, h)
        {
            draw(&mut pm, d);
        }
        // Lo oscurecido va después: recorta lo que la figura saque fuera.
        let dim = &self.screen(self.active).dim;
        let mut copy = |from: usize, to: usize| canvas.pixels[from..to].copy_from_slice(&dim[from..to]);
        copy(0, y0 * w);
        for y in y0..y1 {
            copy(y * w, y * w + x0);
            copy(y * w + x1, (y + 1) * w);
        }
        copy(y1 * w, dim.len());
    }

    fn render(&mut self) -> Option<Shot> {
        let sel = self.selection?;
        let (px, w, h) = self.flatten()?;
        Some(Shot {
            width: w as u32,
            height: h as u32,
            rgba: px.iter().flat_map(|c| [c.r(), c.g(), c.b(), 255]).collect(),
            output: self.screen(self.active).name.clone(),
            x: sel.min.x.round() as i32,
            y: sel.min.y.round() as i32,
            logical: ((sel.width().round() as u32).max(1), (sel.height().round() as u32).max(1)),
        })
    }

    fn keys(&mut self, ui: &egui::Ui) {
        // Escribiendo en la barra, las letras no son atajos ni van a la captura.
        if ui.ctx().text_edit_focused() {
            return;
        }
        let hit = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));
        const SHIFT_CTRL: Modifiers = Modifiers { shift: true, ..Modifiers::CTRL };
        if hit(Modifiers::NONE, Key::Escape) {
            if self.draft.take().is_some() || self.picked.take().is_some() {
                return;
            }
            self.finish(Request::Cancel);
        }
        if hit(Modifiers::CTRL, Key::C) {
            self.finish(Request::Copy);
        }
        if hit(Modifiers::CTRL, Key::S) {
            self.finish(Request::Save);
        }
        if hit(SHIFT_CTRL, Key::Z) || hit(Modifiers::CTRL, Key::Y) {
            self.redo();
        }
        if hit(Modifiers::CTRL, Key::Z) {
            self.undo();
        }
        if hit(Modifiers::CTRL, Key::A) {
            self.selection = Some(Rect::from_min_size(Pos2::ZERO, self.size[self.active]));
        }
        if self.tool == Tool::Text {
            for (key, step) in [(Key::ArrowUp, 1.0), (Key::ArrowDown, -1.0)] {
                if hit(Modifiers::NONE, key) {
                    self.resize_stroke(step);
                }
            }
        }
        if self.typing() {
            self.type_text(ui);
            return;
        }
        if hit(Modifiers::NONE, Key::Enter) {
            self.finish(Request::Copy);
        }
        if hit(Modifiers::NONE, Key::Delete) || hit(Modifiers::NONE, Key::Backspace) {
            self.delete_picked();
        }
        for (tool, _, key) in toolbar::TOOLS {
            if self.selection.is_some() && hit(Modifiers::NONE, key) {
                self.set_tool(tool);
            }
        }
        // Flechas: mueven la selección (o su tamaño, con Mayús) píxel a píxel.
        if let Some(sel) = self.selection {
            let step = 1.0 / self.ratio(self.active).x;
            let arrows = [
                (Key::ArrowLeft, vec2(-step, 0.0)),
                (Key::ArrowRight, vec2(step, 0.0)),
                (Key::ArrowUp, vec2(0.0, -step)),
                (Key::ArrowDown, vec2(0.0, step)),
            ];
            for (key, d) in arrows {
                if hit(Modifiers::SHIFT, key) {
                    self.selection = Some(self.fit(Rect::from_min_max(sel.min, sel.max + d)));
                } else if hit(Modifiers::NONE, key) {
                    self.selection = Some(self.slide(sel, sel.min + d));
                }
            }
        }
    }

    fn type_text(&mut self, ui: &egui::Ui) {
        let Some(Shape { kind: Kind::Text(_, text), .. }) = &mut self.draft else { return };
        let events = ui.input(|i| i.events.clone());
        let mut commit = false;
        for e in events {
            match e {
                Event::Text(t) => text.push_str(&t),
                Event::Key { key: Key::Backspace, pressed: true, .. } => drop(text.pop()),
                Event::Key { key: Key::Enter, pressed: true, modifiers, .. } => {
                    if modifiers.ctrl { commit = true } else { text.push('\n') }
                }
                _ => {}
            }
        }
        if commit {
            self.commit_draft();
        }
    }

    fn area(&self) -> Rect {
        Rect::from_min_size(Pos2::ZERO, self.size[self.active])
    }

    fn fit(&self, r: Rect) -> Rect {
        let a = self.area();
        Rect::from_min_max(r.min.clamp(a.min, a.max), r.max.clamp(a.min, a.max))
    }

    /// Mueve la selección sin sacarla del monitor ni cambiar su tamaño.
    fn slide(&self, r: Rect, to: Pos2) -> Rect {
        let max = (self.area().max - r.size()).max(Pos2::ZERO);
        Rect::from_min_size(to.clamp(Pos2::ZERO, max), r.size())
    }

    /// Tirador bajo el puntero.
    fn handle_at(&self, q: Pos2) -> Option<(i8, i8)> {
        let r = self.selection?;
        if !r.expand(HANDLE).contains(q) {
            return None;
        }
        let side = |v: f32, lo: f32, hi: f32| match ((v - lo).abs() <= HANDLE, (v - hi).abs() <= HANDLE) {
            (true, true) if v < (lo + hi) / 2.0 => -1,
            (_, true) => 1,
            (true, _) => -1,
            _ => 0,
        };
        let h = (side(q.x, r.min.x, r.max.x), side(q.y, r.min.y, r.max.y));
        (h != (0, 0)).then_some(h)
    }

    fn cursor(&self, q: Pos2) -> CursorIcon {
        let by_handle = |h: (i8, i8)| match h {
            (0, _) => CursorIcon::ResizeVertical,
            (_, 0) => CursorIcon::ResizeHorizontal,
            (a, b) if a == b => CursorIcon::ResizeNwSe,
            _ => CursorIcon::ResizeNeSw,
        };
        match self.drag {
            Some(Drag::Resize(a, b)) => by_handle((a, b)),
            Some(Drag::Move(_)) => CursorIcon::Grabbing,
            _ => match (self.handle_at(q), self.selection) {
                (Some(h), _) => by_handle(h),
                (None, Some(r)) if r.contains(q) => match self.tool {
                    Tool::Move if self.scene.at(self.to_image(q)).is_none() => CursorIcon::Grab,
                    Tool::Move => CursorIcon::Move,
                    Tool::Text => CursorIcon::Text,
                    _ => CursorIcon::Crosshair,
                },
                _ => CursorIcon::Crosshair,
            },
        }
    }

    pub(crate) fn press(&mut self, win: usize, q: Pos2) {
        self.commit_draft();
        // Las figuras pertenecen a la captura de un monitor: no perderlas por
        // pulsar en otro.
        if win != self.active && !self.scene.is_empty() {
            return;
        }
        if win != self.active || self.selection.is_none() {
            if win != self.active {
                self.scene = Scene::default();
                self.active = win;
            }
            self.selection = None;
            self.drag = Some(Drag::New(q));
            return;
        }
        if let Some((a, b)) = self.handle_at(q) {
            self.drag = Some(Drag::Resize(a, b));
            return;
        }
        let Some(sel) = self.selection.filter(|r| r.contains(q)) else {
            // Fuera: selección nueva, salvo que se pierda trabajo.
            if self.scene.is_empty() {
                self.selection = None;
                self.drag = Some(Drag::New(q));
            }
            return;
        };
        let at = self.to_image(q);
        if self.tool == Tool::Move {
            self.picked = self.scene.at(at);
            self.drag = Some(match self.picked {
                Some(i) => {
                    if let Some(s) = self.scene.get(i) {
                        self.style = s.style;
                        self.hex = toolbar::to_hex(s.style.color);
                    }
                    Drag::MoveShape(at)
                }
                None => Drag::Move(q - sel.min),
            });
            return;
        }
        let seed = match self.tool {
            Tool::Step => self.scene.next_step(),
            _ => std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |d| d.subsec_nanos() ^ d.as_secs() as u32),
        };
        self.draft = Shape::start(self.tool, at, self.style, seed);
        self.drag = Some(Drag::Shape);
    }

    fn drag_to(&mut self, q: Pos2, shift: bool) {
        let at = self.to_image(q);
        match self.drag {
            Some(Drag::New(from)) => {
                let r = self.fit(Rect::from_two_pos(from, q));
                self.selection = (r.width() >= MIN_SIZE && r.height() >= MIN_SIZE).then_some(r);
            }
            Some(Drag::Move(grab)) => {
                if let Some(r) = self.selection {
                    self.selection = Some(self.slide(r, q - grab));
                }
            }
            Some(Drag::Resize(a, b)) => {
                let Some(mut r) = self.selection else { return };
                let (mut a, mut b) = (a, b);
                let axis = |side: &mut i8, v: f32, lo: &mut f32, hi: &mut f32| {
                    match side {
                        -1 => *lo = v,
                        1 => *hi = v,
                        _ => {}
                    }
                    // Al cruzar el lado contrario se intercambian.
                    if *lo > *hi {
                        std::mem::swap(lo, hi);
                        *side = -*side;
                    }
                };
                axis(&mut a, q.x, &mut r.min.x, &mut r.max.x);
                axis(&mut b, q.y, &mut r.min.y, &mut r.max.y);
                r.max = r.max.max(r.min + Vec2::splat(MIN_SIZE));
                self.drag = Some(Drag::Resize(a, b));
                self.selection = Some(self.fit(r));
            }
            Some(Drag::Shape) => {
                if let Some(d) = &mut self.draft {
                    d.drag(at, shift);
                }
            }
            Some(Drag::MoveShape(last)) => {
                if self.draft.is_none() {
                    self.draft = self.picked.and_then(|i| self.scene.get(i).cloned());
                }
                if let Some(d) = &mut self.draft {
                    d.translate(at.x - last.x, at.y - last.y);
                }
                self.drag = Some(Drag::MoveShape(at));
            }
            None => {}
        }
    }

    fn release(&mut self) {
        match self.drag.take() {
            Some(Drag::Shape) if self.typing() => {}
            Some(Drag::Shape) => self.commit_draft(),
            Some(Drag::MoveShape(_)) => {
                let picked = self.picked;
                self.commit_draft();
                self.picked = picked;
            }
            _ => {}
        }
    }

    fn pointer_events(&mut self, win: usize, ui: &egui::Ui, blocked: bool) {
        for e in ui.input(|i| i.events.clone()) {
            match e {
                Event::PointerMoved(q) => {
                    self.pointer = Some((win, q));
                    if self.drag.is_some() && win == self.active {
                        self.drag_to(q, ui.input(|i| i.modifiers.shift));
                    }
                }
                Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, .. } => {
                    if !pressed {
                        self.release();
                    } else if !blocked {
                        self.press(win, pos);
                    }
                }
                Event::PointerButton { button: egui::PointerButton::Secondary, pressed: true, .. } if !blocked => {
                    self.finish(Request::Cancel);
                }
                Event::MouseWheel { delta, .. } if !blocked && self.tool != Tool::Move => {
                    self.resize_stroke(delta.y.signum());
                }
                Event::PointerGone if self.drag.is_none() => self.pointer = None,
                _ => {}
            }
        }
        // Doble clic dentro de la selección: copiar.
        let double = ui.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary));
        if double && !blocked && self.tool == Tool::Move && self.picked.is_none() {
            self.finish(Request::Copy);
        }
    }

    fn decorations(&self, ui: &egui::Ui, sel: Rect) {
        let painter = ui.painter();
        painter.rect_stroke(sel, 0.0, Stroke::new(1.0, palette().accent), StrokeKind::Outside);
        for x in [sel.min.x, sel.center().x, sel.max.x] {
            for y in [sel.min.y, sel.center().y, sel.max.y] {
                if pos2(x, y) != sel.center() {
                    painter.circle(pos2(x, y), 4.0, Color32::WHITE, Stroke::new(1.5, palette().accent));
                }
            }
        }
        if let Some(c) = self.crop() {
            let text = format!("{} × {} px", c[2] - c[0], c[3] - c[1]);
            let y = if sel.min.y > 30.0 { sel.min.y - 28.0 } else { sel.min.y + 8.0 };
            badge(ui, pos2(sel.min.x, y), &text);
        }
        if let Some(i) = self.picked
            && let Some(s) = self.draft.as_ref().or(self.scene.get(i))
        {
            let (b, r) = (s.bounds(), self.ratio(self.active));
            let rect = Rect::from_min_max(pos2(b[0] / r.x, b[1] / r.y), pos2(b[2] / r.x, b[3] / r.y)).expand(3.0);
            painter.rect_stroke(rect, 3.0, Stroke::new(1.0, Color32::WHITE), StrokeKind::Outside);
        }
        if self.typing()
            && let Some(Shape { kind: Kind::Text(at, text), style }) = &self.draft
        {
            let r = self.ratio(self.active);
            let last = text.rsplit('\n').next().unwrap_or("");
            let (w, line) = shot_editor::measure(last, style);
            let h = shot_editor::measure(text, style).1;
            let x = (at.x + if last.is_empty() { 0.0 } else { w + 1.0 }) / r.x;
            let y = at.y + h - line;
            let caret = [pos2(x, y / r.y), pos2(x, (y + line) / r.y)];
            painter.line_segment(caret, Stroke::new(3.0, Color32::BLACK));
            painter.line_segment(caret, Stroke::new(1.5, Color32::WHITE));
        }
    }

    /// Lupa con los píxeles alrededor del puntero.
    fn loupe(&self, win: usize, canvas: &mut Canvas, scale: f32) {
        let Some((_, q)) = self.pointer.filter(|(w, _)| *w == win) else { return };
        let choosing = self.selection.is_none() || matches!(self.drag, Some(Drag::New(_) | Drag::Resize(..)));
        if !self.magnifier || !choosing {
            return;
        }
        const CELLS: i32 = 15;
        let cell = (8.0 * scale).round() as i32;
        let side = CELLS * cell;
        let s = self.screen(win);
        let r = self.ratio(win);
        let (cx, cy) = ((q.x * r.x) as i32, (q.y * r.y) as i32);
        let gap = (22.0 * scale) as i32;
        let place = |v: f32, max: usize| {
            let v = (v * scale) as i32;
            if v + gap + side + 2 < max as i32 { v + gap } else { v - gap - side }
        };
        let (x0, y0) = (place(q.x, canvas.width), place(q.y, canvas.height));
        for y in -2..side + 2 {
            for x in -2..side + 2 {
                let (px, py) = (x0 + x, y0 + y);
                if px < 0 || py < 0 || px >= canvas.width as i32 || py >= canvas.height as i32 {
                    continue;
                }
                let border = x < 0 || y < 0 || x >= side || y >= side;
                let (i, j) = (x / cell - CELLS / 2, y / cell - CELLS / 2);
                let edge = x % cell == 0 || y % cell == 0 || x % cell == cell - 1 || y % cell == cell - 1;
                let (sx, sy) = (cx + i, cy + j);
                let color = if border {
                    palette().accent
                } else if i == 0 && j == 0 && edge {
                    // Rojo: se ve sobre fondos claros y oscuros.
                    Color32::from_rgb(255, 60, 60)
                } else if sx < 0 || sy < 0 || sx >= s.width as i32 || sy >= s.height as i32 {
                    Color32::BLACK
                } else {
                    s.base[sy as usize * s.width + sx as usize]
                };
                canvas.pixels[py as usize * canvas.width + px as usize] = color;
            }
        }
    }
}

pub(crate) fn badge(ui: &egui::Ui, at: Pos2, text: &str) {
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(text.into(), FontId::proportional(13.0), palette().text);
    let rect = Rect::from_min_size(at, galley.size() + vec2(14.0, 6.0));
    painter.rect_filled(rect, 5.0, palette().bg);
    painter.galley(rect.min + vec2(7.0, 3.0), galley, palette().text);
}

/// Copia una captura al lienzo; si los tamaños no coinciden, la adapta.
fn blit(canvas: &mut Canvas, src: &[Color32], w: usize, h: usize) {
    if (canvas.width, canvas.height) == (w, h) {
        canvas.pixels.copy_from_slice(src);
        return;
    }
    let cols: Vec<usize> = (0..canvas.width).map(|x| x * w / canvas.width).collect();
    for (y, row) in canvas.pixels.chunks_exact_mut(canvas.width).enumerate() {
        let line = &src[(y * h / canvas.height) * w..][..w];
        row.iter_mut().zip(&cols).for_each(|(d, x)| *d = line[*x]);
    }
}

impl App for Overlay {
    fn opened(&mut self, win: usize, output: &OutputInfo) {
        let screen = self.screens.iter().position(|s| s.name == output.name).unwrap_or(win.min(self.screens.len() - 1));
        self.windows.push(screen);
        self.scale.push(1.0);
        self.size.push(vec2(1.0, 1.0));
    }

    fn background(&mut self, win: usize, canvas: &mut Canvas, scale: f32) -> bool {
        self.scale[win] = scale;
        let (w, h) = (self.screen(win).width, self.screen(win).height);
        // «Ocultar datos» lee lo que tapa, y fuera del recorte aún no hay nada.
        let reads = matches!(&self.draft, Some(Shape { kind: Kind::Pixelate(..), .. }));
        if win == self.active
            && !reads
            && (canvas.width, canvas.height) == (w, h)
            && let Some(c) = self.crop()
        {
            self.paint_direct(canvas, c);
            self.loupe(win, canvas, scale);
            return true;
        }
        blit(canvas, &self.screen(win).dim, w, h);
        if win == self.active
            && let Some(c) = self.crop()
            && let Some((px, sw, sh)) = self.flatten()
        {
            // Mismas esquinas que el recorte, en píxeles de la ventana.
            let fx = |v: usize| v * canvas.width / w;
            let fy = |v: usize| v * canvas.height / h;
            let (x0, x1, y0, y1) = (fx(c[0]), fx(c[2]), fy(c[1]), fy(c[3]));
            for y in y0..y1 {
                let line = &px[((y - y0) * sh / (y1 - y0)) * sw..][..sw];
                let row = &mut canvas.pixels[y * canvas.width + x0..y * canvas.width + x1];
                if row.len() == sw {
                    row.copy_from_slice(line);
                } else {
                    let n = row.len();
                    row.iter_mut().enumerate().for_each(|(x, d)| *d = line[x * sw / n]);
                }
            }
        }
        self.loupe(win, canvas, scale);
        true
    }

    fn shortcut_editor(&mut self, win: usize) -> Option<&mut ui_kit::ShortcutEditor> {
        if win != self.active {
            return None;
        }
        self.settings.as_mut()?.shortcut_editor(win)
    }

    fn ui(&mut self, win: usize, ui: &mut egui::Ui) {
        self.size[win] = ui.ctx().content_rect().size();
        if let Some(settings) = &mut self.settings {
            if win == self.active {
                ui.painter().rect_filled(ui.max_rect(), 0.0, Color32::from_black_alpha(120));
                settings.panel(ui);
                if let Some(value)=settings.saved_magnifier{self.magnifier=value;}
                if settings.finished() {
                    self.settings = None;
                    ui.ctx().request_repaint();
                }
            }
            return;
        }
        self.keys(ui);
        // La barra se maqueta antes: decide si el clic era suyo.
        let mut blocked = false;
        if win == self.active
            && let Some(sel) = self.selection
            && !matches!(self.drag, Some(Drag::New(_)))
        {
            blocked = toolbar::show(self, ui, sel);
        }
        self.pointer_events(win, ui, blocked);

        if win == self.active
            && let Some(sel) = self.selection
        {
            self.decorations(ui, sel);
        } else if self.selection.is_none() && win == self.pointer.map_or(0, |(w, _)| w) {
            let at = pos2(self.size[win].x / 2.0, 28.0);
            let text = "Arrastra para elegir una zona · Ctrl+A todo el monitor · Esc salir";
            let galley = ui.painter().layout_no_wrap(text.into(), FontId::proportional(14.0), palette().text);
            let rect = Align2::CENTER_CENTER.anchor_size(at, galley.size() + vec2(24.0, 12.0));
            ui.painter().rect_filled(rect, 8.0, palette().bg);
            ui.painter().galley(rect.min + vec2(12.0, 6.0), galley, palette().text);
        }
        if let Some((w, q)) = self.pointer
            && w == win
            && !blocked
        {
            ui.ctx().set_cursor_icon(self.cursor(q));
        }
    }

    fn finished(&self) -> bool {
        self.result.is_some()
    }
}
