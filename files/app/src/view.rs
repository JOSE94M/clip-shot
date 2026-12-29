//! Dibuja una carpeta: cabecera con la ruta, mosaico de fotos y lista.

use crate::{
    folder::{By, Entry, Kind},
    look,
    pane::{Order, Pane},
    places,
    thumbs::Thumbs,
    window::{Action, Item, is_pulled},
};
use chrono::{Datelike, Local, TimeZone};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use ui_kit::{
    Palette,
    egui::{
        self, Align, Align2, Color32, FontId, Id, Mesh, PointerButton, Pos2, Rect, Response, ScrollArea, Sense, Shape, Stroke,
        StrokeKind, TextureId, Ui, UiBuilder, epaint::Vertex, pos2, style::ScrollAnimation, text::LayoutJob, vec2,
    },
};

pub const HEAD: f32 = 48.0;
pub const ROW: f32 = 45.0;
pub const TITLES: f32 = 36.0;
pub const PAD: f32 = 16.0;
const GAP: f32 = 8.0;
/// Lo cerca del borde que hay que arrastrar algo para que la lista avance.
const EDGE: f32 = 48.0;
/// Fotos y vídeos, todos iguales. El ancho se ajusta un poco para llenar la fila.
const TILE: egui::Vec2 = vec2(140.0, 92.0);
/// Lo que mide cada cosa con el tamaño elegido. Las fotos crecen del todo; las
/// filas, algo menos, y el texto, lo justo.
#[derive(Clone, Copy)]
pub struct Sizes {
    zoom: u32,
    tile: egui::Vec2,
    row: f32,
    /// El icono de una fila.
    icon: f32,
    /// Por cuánto se multiplican las letras y las columnas.
    text: f32,
}

impl Sizes {
    pub fn new(zoom: u32) -> Self {
        let more = zoom as f32 / 100.0 - 1.0;
        let row = (ROW * (1.0 + more * 0.6)).round();
        let tile = (TILE * (1.0 + more)).round();
        Self { zoom, tile, row, icon: row - 22.0, text: 1.0 + more * 0.25 }
    }
}

/// Dónde ha quedado cada cosa en una carpeta.
#[derive(Clone, Copy)]
pub struct Layout {
    zoom: u32,
    across: usize,
    shown: usize,
    /// Lo que ocupa a lo ancho una fila de fotos.
    room: f32,
    /// Alto de una fila de fotos, de todas ellas y de los títulos.
    step: f32,
    photos: f32,
    titles: f32,
    row: f32,
    /// Lo que se ha bajado.
    pub top: f32,
}

impl Layout {
    /// Cuánto hay que bajar para que siga a la misma altura lo que había en `at`.
    fn follow(&self, old: &Self, Pos2 { x, y }: Pos2) -> f32 {
        // Desde arriba del todo se sigue viendo el principio.
        if old.top < 1.0 {
            return 0.0;
        }
        let at = old.top + y;
        let new = if at < old.photos && old.shown > 0 {
            let line = (at / old.step).floor();
            let column = ((x - PAD) / old.room * old.across as f32).clamp(0.0, old.across as f32 - 1.0);
            let photo = (line as usize * old.across + column as usize).min(self.shown.saturating_sub(1));
            ((photo / self.across) as f32 + (at / old.step - line)) * self.step
        } else {
            self.photos + self.titles + ((at - old.photos - old.titles) / old.row).max(0.0) * self.row
        };
        new - y
    }
}

/// Lo que tarda en avisar de que está leyendo: antes solo parpadearía.
const PATIENCE: Duration = Duration::from_millis(250);
/// Con esto sin noticias de la red, algo pasa.
const SILENCE: Duration = Duration::from_secs(5);
/// Una foto de red se trae entera para hacer su miniatura.
const HEAVY: u64 = 20 << 20;

pub struct View<'a> {
    pub pal: Palette,
    pub order: Order,
    pub sizes: Sizes,
    pub year: i32,
    pub has_side: bool,
    /// Esta es la de al lado.
    pub side: bool,
    /// Es la que recibe el teclado.
    pub active: bool,
    pub thumbs: &'a mut Thumbs,
    /// Lo que se ve es de red.
    pub remote: bool,
    pub actions: &'a mut Vec<Action>,
    /// Dónde está lo que se arrastra por encima, si hay algo.
    pub over: Option<Pos2>,
    /// Las carpetas a la vista en las que se puede soltar.
    pub targets: &'a mut Vec<(Rect, PathBuf)>,
}

impl View<'_> {
    pub fn body(&mut self, ui: &mut Ui, area: Rect, pane: &mut Pane) {
        let pal = self.pal;
        self.remote = pane.remote;
        // Debajo de todo: recoge las pulsaciones en lo vacío.
        let blank = ui.interact(area, Id::unique(("vacío", self.side)), Sense::CLICK);
        if let (true, Some(at)) = (blank.clicked(), blank.interact_pointer_pos()) {
            self.actions.push(Action::Blank { side: self.side, at });
        }
        self.menu_here(&blank);
        if !pane.found && pane.error.is_none() {
            self.targets.push((area, pane.dir.clone()));
        }
        let wait = PATIENCE.saturating_sub(pane.opened.elapsed());
        let message = match &pane.error {
            Some(e) => Some(e.as_str()),
            None if pane.len() > 0 => None,
            None if pane.listed => Some(pane.empty),
            None if wait.is_zero() && pane.remote => {
                let left = SILENCE.saturating_sub(pane.opened.elapsed());
                if left.is_zero() {
                    Some("Esta carpeta de red no contesta. Se sigue esperando.")
                } else {
                    ui.ctx().request_repaint_after(left);
                    Some("Conectando…")
                }
            }
            None if wait.is_zero() => Some("Leyendo…"),
            None => {
                ui.ctx().request_repaint_after(wait);
                Some("")
            }
        };
        if let Some(text) = message {
            let line = Rect::from_min_size(area.min + vec2(PAD, 12.0), vec2(area.width() - 2.0 * PAD, 24.0));
            pane.shown = 0;
            return label(ui.painter(), line, text, 14.0, pal.muted, Align::Min);
        }

        let room = area.width() - 2.0 * PAD + GAP;
        let Sizes { zoom, tile, row: high, .. } = self.sizes;
        let across = ((room / (tile.x + GAP)).round() as usize).max(1);
        let cell = vec2(room / across as f32 - GAP, tile.y);
        // Con ficheros debajo, las fotos no pueden mandarlos a miles de puntos.
        let limit = across * if across < 5 && zoom < 150 { 3 } else { 2 };
        let folded = !pane.expanded && !pane.rows.is_empty() && pane.media.len() > limit;
        let shown = if folded { limit } else { pane.media.len() };
        (pane.across, pane.shown) = (across, shown);
        let step = cell.y + GAP;
        let photos = if shown == 0 { 0.0 } else { shown.div_ceil(across) as f32 * step + 10.0 };
        let titles = if pane.rows.is_empty() { 0.0 } else { TITLES };
        let height = photos + titles + pane.rows.len() as f32 * high + 8.0;
        let mut reveal = std::mem::take(&mut pane.reveal);
        let mut layout = Layout { zoom, across, shown, room, step, photos, titles, row: high, top: 0.0 };
        // Al cambiar el tamaño, lo que hay bajo el puntero no se mueve de ahí.
        let moved = pane.layout.filter(|old| old.zoom != zoom).map(|old| {
            let at = ui.input(|i| i.pointer.latest_pos()).filter(|p| area.contains(*p)).unwrap_or(area.min);
            layout.follow(&old, (at - area.min).to_pos2()).min(height - area.height()).max(0.0)
        });
        reveal &= moved.is_none();

        let salt = (self.side, &pane.dir);
        let mut child = ui.new_child(UiBuilder::new().max_rect(area).id_salt(salt));
        child.shrink_clip_rect(area);
        let mut scroll = ScrollArea::vertical().id_salt(salt).auto_shrink(false);
        if let Some(top) = moved {
            scroll = scroll.vertical_scroll_offset(top);
        }
        scroll.show_viewport(&mut child, |ui, seen| {
            ui.set_height(height);
            layout.top = seen.top();
            let origin = pos2(area.left(), area.top() - seen.top());
            let place = |n: usize| {
                let min = origin + vec2(PAD + (n % across) as f32 * (cell.x + GAP), (n / across) as f32 * step);
                Rect::from_min_size(min, cell)
            };
            let first = origin.y + photos + titles;
            let line = |n: usize| Rect::from_min_size(pos2(area.left(), first + n as f32 * high), vec2(area.width(), high));
            if reveal && let Some(picked) = &pane.picked {
                let is = |i: &u32| &pane.entries[*i as usize].path == picked;
                let tile = pane.media[..shown].iter().position(is).map(|n| place(n).expand(GAP));
                // Los títulos tapan lo que queda justo debajo.
                let row = || pane.rows.iter().position(is).map(|n| line(n).with_min_y(line(n).top() - titles));
                if let Some(rect) = tile.or_else(row) {
                    ui.scroll_to_rect_animation(rect, None, ScrollAnimation::none());
                }
            }

            // Arrastrando no hay rueda: cerca de los bordes se desplaza sola.
            if let Some(at) = self.over.filter(|at| area.contains(*at)) {
                let up = if seen.top() > 0.5 { (area.top() + EDGE - at.y).max(0.0) } else { 0.0 };
                let down = if height - seen.bottom() > 0.5 { (at.y - area.bottom() + EDGE).max(0.0) } else { 0.0 };
                if up > 0.0 || down > 0.0 {
                    // Cuanto más cerca del borde, más deprisa.
                    let speed = 14.0 * ui.input(|i| i.stable_dt).min(0.05);
                    ui.scroll_with_delta_animation(vec2(0.0, (up - down) * speed), ScrollAnimation::none());
                    ui.ctx().request_repaint();
                }
            }

            let from = (seen.top() / step).max(0.0) as usize;
            let to = (seen.bottom() / step).ceil().max(0.0) as usize;
            for n in (from * across).min(shown)..(to * across).min(shown) {
                // En píxeles enteros la foto se copia tal cual, sin interpolar.
                let rect = snap(ui, place(n));
                let entry = &pane.entries[pane.media[n] as usize];
                let more = (folded && n + 1 == shown).then(|| pane.media.len() - shown + 1);
                self.tile(ui, rect, entry, pane.chosen.contains(&entry.path), more);
            }
            let from = ((area.top() - first) / high).max(0.0) as usize;
            let to = (((area.bottom() - first) / high).ceil().max(0.0) as usize).min(pane.rows.len());
            let columns = Columns::new(area, self.sizes, self.side, !self.has_side, pane.found.then(|| pane.dir.clone()));
            for n in from.min(to)..to {
                let entry = &pane.entries[pane.rows[n] as usize];
                self.row(ui, line(n), entry, &columns, pane.chosen.contains(&entry.path));
                if entry.kind == Kind::Folder {
                    // Los títulos tapan las filas que pasan por debajo.
                    let free = area.with_min_y((origin.y + photos).max(area.top()) + titles);
                    self.targets.push((line(n).intersect(free), entry.path.clone()));
                }
            }
            // Los títulos se quedan arriba al desplazarse.
            if titles > 0.0 {
                let y = (origin.y + photos).max(area.top());
                let rect = Rect::from_min_size(pos2(area.left(), y), vec2(area.width(), TITLES));
                self.titles(ui, rect, &columns);
            }
        });
        pane.layout = Some(layout);
    }

    /// Cabecera: subir, ruta y número de elementos.
    pub fn head(&mut self, ui: &Ui, head: Rect, pane: &Pane) {
        let (p, pal, side) = (ui.painter(), self.pal, self.side);
        self.menu_here(&ui.interact(head, Id::unique(("cabecera", side)), Sense::CLICK));
        let mut x = head.left() + PAD;
        let mut right = head.right() - PAD;
        if side {
            let r = icon_button(ui, pos2(head.right() - 26.0, head.center().y), look::CLOSE, "cerrar al lado", &pal, true);
            if r.on_hover_text("Cerrar (Esc)").clicked() {
                self.actions.push(Action::CloseSide);
            }
            right -= 36.0;
        } else {
            let up = pane.dir.parent().is_some();
            let r = icon_button(ui, pos2(x + 9.0, head.center().y), look::BACK, "subir", &pal, up);
            if up && r.on_hover_text("Subir un nivel (←)").clicked() {
                self.actions.push(Action::Up);
            }
            x += 34.0;
        }
        let count = match pane.len() {
            _ if !pane.listed || pane.error.is_some() => String::new(),
            1 => "1 elemento".to_string(),
            n => format!("{n} elementos"),
        };
        let width = p.layout_no_wrap(count.clone(), FontId::proportional(13.0), pal.muted).size().x;
        label(p, head.with_min_x(right - width - 1.0).with_max_x(right), &count, 13.0, pal.muted, Align::Max);
        right -= width + 10.0;
        // Con la carpeta llena no queda dónde pulsar para crear otra.
        let r = icon_button(ui, pos2(right - 16.0, head.center().y), look::NEW_FOLDER, if side { "crear al lado" } else { "crear" }, &pal, true);
        if r.on_hover_text("Carpeta nueva (Ctrl+Mayús+N)").clicked() {
            self.actions.push(Action::NewFolderIn { side });
        }
        right -= 42.0;

        let mut trail = trail(&pane.dir, side);
        // Si no cabe entera, sobran las de más arriba: la actual se ve siempre.
        let width = |t: &[(String, &Path)]| t.iter().map(|(n, _)| (n.chars().count() as f32 * 8.2).min(260.0) + 24.0).sum::<f32>();
        while trail.len() > 1 && width(&trail) > right - x {
            trail.pop();
        }
        for (i, (name, dir)) in trail.iter().enumerate().rev() {
            let color = if i == 0 { pal.text } else { pal.muted };
            let galley = p.layout_job(elided(name, FontId::monospace(13.5), color, (right - x - 10.0).clamp(0.0, 260.0)));
            let rect = Rect::from_min_size(pos2(x, head.center().y - 16.0), vec2(galley.size().x + 10.0, 32.0));
            if rect.right() > right {
                break;
            }
            let r = ui.interact(rect, Id::unique(("ruta", side, i)), Sense::CLICK);
            self.targets.push((rect, dir.to_path_buf()));
            if r.hovered() {
                p.rect_filled(rect, 7.0, pal.hover);
            }
            p.galley(pos2(x + 5.0, head.center().y - galley.size().y / 2.0), galley, color);
            x = rect.right();
            if i > 0 && name != "/" {
                x += p.text(pos2(x + 2.0, head.center().y), Align2::LEFT_CENTER, "/", FontId::monospace(13.5), pal.muted).width() + 4.0;
            }
            if r.clicked() {
                self.actions.push(match (side, i) {
                    (true, _) => Action::Go(dir.to_path_buf()),
                    (false, 0) => Action::EditPath,
                    _ => Action::BackTo(dir.to_path_buf()),
                });
            }
        }
        // El resto de la cabecera, para escribir la ruta.
        let rest = Rect::from_min_max(pos2(x, head.top() + 4.0), pos2(right, head.bottom() - 4.0));
        if !side && rest.width() > 8.0 {
            let r = ui.interact(rest, Id::unique("escribir ruta"), Sense::CLICK).on_hover_cursor(egui::CursorIcon::Text);
            self.menu_here(&r);
            if r.on_hover_text("Escribir la ruta (Ctrl+L)").clicked() {
                self.actions.push(Action::EditPath);
            }
        }
    }

    /// El botón derecho en una zona sin archivos abre el menú de la carpeta.
    fn menu_here(&mut self, r: &Response) {
        if let (true, Some(at)) = (r.clicked_by(PointerButton::Secondary), r.interact_pointer_pos()) {
            self.actions.push(Action::MenuHere { side: self.side, at });
        }
    }

    fn respond(&mut self, r: &Response, entry: &Entry) {
        let item = || Item { path: entry.path.clone(), kind: entry.kind, side: self.side };
        if is_pulled(r) {
            return self.actions.push(Action::Drag { item: item(), copy: r.ctx.input(|i| i.modifiers.ctrl) });
        }
        let Some(at) = r.interact_pointer_pos() else { return };
        let keys = r.ctx.input(|i| i.modifiers);
        if r.clicked() && (keys.ctrl || keys.shift) {
            self.actions.push(Action::Select { item: item(), range: keys.shift });
        } else if r.clicked() {
            self.actions.push(Action::Click(item(), at));
        } else if r.clicked_by(PointerButton::Secondary) {
            self.actions.push(Action::Menu(item(), at));
        } else if r.clicked_by(PointerButton::Middle) && entry.kind == Kind::Folder {
            self.actions.push(Action::NewTab(entry.path.clone()));
        }
    }

    fn tile(&mut self, ui: &Ui, rect: Rect, entry: &Entry, on: bool, more: Option<usize>) {
        let (p, pal) = (ui.painter(), self.pal);
        let r = ui.interact(rect, Id::unique(("pieza", self.side, &entry.path)), Sense::CLICK | Sense::DRAG);
        if !self.picture(p, rect, 12, entry) {
            p.rect_filled(rect, 12.0, pal.card);
            let icon = Rect::from_center_size(rect.center() - vec2(0.0, 8.0), egui::Vec2::splat(self.sizes.icon + 7.0));
            look::paint_kind(p, icon, entry.kind, pal.accent);
        }
        if let Some(more) = more {
            p.rect_filled(rect, 12.0, Color32::from_black_alpha(170));
            p.text(rect.center(), Align2::CENTER_CENTER, format!("+{more}"), FontId::proportional(22.0), Color32::WHITE);
            if r.on_hover_text("Ver todas").clicked() {
                self.actions.push(Action::Expand(self.side));
            }
            return;
        }
        let (fill, ink) = if on && self.active { (pal.accent, pal.on_accent) } else { (pal.bg, pal.text) };
        let galley = p.layout_job(elided(&entry.name, FontId::proportional(12.5 * self.sizes.text), ink, rect.width() - 32.0));
        let size = galley.size() + vec2(16.0, 8.0);
        let tag = Rect::from_min_size(pos2(rect.left() + 8.0, rect.bottom() - 8.0 - size.y), size);
        p.rect_filled(tag, 6.0, fill);
        p.galley(tag.min + vec2(8.0, 4.0), galley, ink);
        if entry.kind == Kind::Video {
            let badge = Rect::from_min_size(pos2(rect.right() - 36.0, rect.top() + 8.0), vec2(28.0, 24.0));
            p.rect_filled(badge, 7.0, pal.bg);
            look::play(p, Rect::from_center_size(badge.center(), vec2(9.0, 11.0)), pal.accent);
        }
        if on || r.hovered() {
            let color = if on && self.active { pal.accent } else { pal.muted };
            p.rect_stroke(rect, 12.0, Stroke::new(if on { 3.0 } else { 1.5 }, color), StrokeKind::Outside);
        }
        self.respond(&r, entry);
    }

    /// Pinta la miniatura y devuelve si había algo que pintar.
    fn picture(&mut self, p: &egui::Painter, rect: Rect, radius: u8, entry: &Entry) -> bool {
        if !entry.kind.is_media() || (self.remote && (entry.kind != Kind::Photo || entry.size > HEAVY)) {
            return false;
        }
        let scale = p.pixels_per_point();
        let size = [rect.width(), rect.height()].map(|v| (v * scale).round().max(1.0) as u32);
        let Some((texture, opaque)) = self.thumbs.get(&entry.path, entry.modified, size, self.remote) else { return false };
        // Mientras llega la del tamaño nuevo, la anterior se recorta sin deformar.
        let [tw, th] = texture.resolution().map(|v| v as f32);
        let k = (tw / rect.width()).min(th / rect.height());
        let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(rect.width() * k / tw, rect.height() * k / th));
        if !opaque {
            p.rect_filled(rect, radius, self.pal.card);
        }
        p.add(Shape::mesh(rounded(texture.id(), rect, uv, radius as f32, scale)));
        true
    }

    fn titles(&mut self, ui: &Ui, rect: Rect, c: &Columns) {
        let (p, pal) = (ui.painter(), self.pal);
        p.rect_filled(rect, 0.0, pal.card);
        self.menu_here(&ui.interact(rect, Id::unique(("columnas", self.side)), Sense::CLICK));
        let Order { by: now, descending, .. } = self.order;
        let mut title = |text: &str, by: By, x: f32, align: Align| {
            // La fuente no trae flechas: se dibujan, con su hueco a la derecha.
            let sorted = (now == by && c.found.is_none()).then_some(if descending { look::FALL } else { look::UP });
            let width = 110.0;
            let left = if align == Align::Max { x - width } else { x };
            let area = Rect::from_min_size(pos2(left, rect.top()), vec2(width, rect.height()));
            let r = ui.interact(area, Id::unique(("columna", text, self.side)), Sense::CLICK);
            let color = if r.hovered() && c.found.is_none() { pal.text } else { pal.muted };
            let room = if sorted.is_some() && align == Align::Max { 18.0 } else { 0.0 };
            let galley = p.layout_no_wrap(text.into(), FontId::proportional(13.5), color);
            let x = if align == Align::Max { area.right() - room - galley.size().x } else { area.left() };
            let end = x + galley.size().x;
            p.galley(pos2(x, area.center().y - galley.size().y / 2.0), galley, color);
            if let Some(icon) = sorted {
                look::paint(p, Rect::from_center_size(pos2(end + 11.0, area.center().y), vec2(14.0, 14.0)), icon, pal.accent);
            }
            self.menu_here(&r);
            // Los resultados van por parecido.
            if r.clicked() && c.found.is_none() {
                self.actions.push(Action::Sort(by));
            }
        };
        title("Nombre", By::Name, c.name, Align::Min);
        if let Some(x) = c.kind {
            title("Tipo", By::Kind, x, Align::Min);
        }
        title("Tamaño", By::Size, c.size, Align::Max);
        if let Some(x) = c.date {
            title("Modificado", By::Date, x, Align::Min);
        }
    }

    fn row(&mut self, ui: &Ui, rect: Rect, entry: &Entry, c: &Columns, on: bool) {
        let (p, pal) = (ui.painter(), self.pal);
        let r = ui.interact(rect, Id::unique(("fila", self.side, &entry.path)), Sense::CLICK | Sense::DRAG);
        if on {
            p.rect_filled(rect, 0.0, if self.active { pal.accent.gamma_multiply(0.22) } else { pal.hover });
        } else if r.hovered() {
            p.rect_filled(rect, 0.0, pal.card);
        }
        p.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, pal.card));
        let Sizes { icon: side, text: big, .. } = self.sizes;
        let icon = snap(ui, Rect::from_center_size(pos2(c.name + side / 2.0 + 0.5, rect.center().y), vec2(side, side)));
        if !self.picture(p, icon, 5, entry) {
            look::paint_kind(p, icon, entry.kind, pal.accent);
        }
        let folder = entry.kind == Kind::Folder;
        let end = c.kind.unwrap_or(c.size - 96.0 * big) - 12.0;
        let left = c.name + side + 14.0;
        let room = end - left - if folder { 22.0 * big } else { 0.0 };
        let galley = p.layout_job(elided(&entry.name, FontId::proportional(14.5 * big), pal.text, room));
        let width = galley.size().x;
        let mut middle = rect.center().y;
        if let Some(root) = &c.found {
            let up = entry.path.parent().unwrap_or(root);
            let whole = root == Path::new("/");
            let place = if whole { up } else { up.strip_prefix(root).unwrap_or(up) }.to_string_lossy();
            let line = Rect::from_min_max(pos2(left, middle + 2.0 * big), pos2(end, middle + 19.5 * big));
            label(p, line, if place.is_empty() { "En esta carpeta" } else { &place }, 12.0 * big, pal.muted, Align::Min);
            middle -= 8.0 * big;
        }
        p.galley(pos2(left, middle - galley.size().y / 2.0), galley, pal.text);
        if folder {
            let at = Rect::from_center_size(pos2(left + width + 14.0 * big, middle), egui::Vec2::splat(15.0 * big));
            look::paint(p, at, look::NEXT, if on { pal.accent } else { pal.muted });
        }
        if let Some(x) = c.kind {
            p.text(pos2(x, rect.center().y), Align2::LEFT_CENTER, entry.kind.name(), FontId::proportional(14.0 * big), pal.muted);
        }
        let mono = FontId::monospace(12.5 * big);
        p.text(pos2(c.size, rect.center().y), Align2::RIGHT_CENTER, amount(entry), mono.clone(), pal.muted);
        if let Some(x) = c.date {
            p.text(pos2(x, rect.center().y), Align2::LEFT_CENTER, date(entry.modified, self.year), mono, pal.muted);
        }
        self.respond(&r, entry);
    }
}

/// La imagen con las esquinas redondeadas. egui suavizaría todo el contorno,
/// que ya cae en píxeles enteros: con muchas fotos a la vista era lo más caro.
fn rounded(texture: TextureId, rect: Rect, uv: Rect, radius: f32, scale: f32) -> Mesh {
    const STEPS: u32 = 8;
    let mut mesh = Mesh::with_texture(texture);
    let r = (radius * scale).round() / scale;
    let at = |p: Pos2| uv.min + (p - rect.min) / rect.size() * uv.size();
    let inside = rect.shrink(r);
    for part in [
        rect.with_min_y(inside.top()).with_max_y(inside.bottom()),
        Rect::from_x_y_ranges(inside.x_range(), rect.top()..=inside.top()),
        Rect::from_x_y_ranges(inside.x_range(), inside.bottom()..=rect.bottom()),
    ] {
        mesh.add_rect_with_uv(part, Rect::from_min_max(at(part.min), at(part.max)), Color32::WHITE);
    }
    let corners = [inside.right_bottom(), inside.left_bottom(), inside.left_top(), inside.right_top()];
    for (quarter, center) in corners.into_iter().enumerate() {
        let first = mesh.vertices.len() as u32;
        let mut add = |pos: Pos2, color| mesh.vertices.push(Vertex { pos, uv: at(pos), color });
        add(center, Color32::WHITE);
        for step in 0..=STEPS {
            let way = egui::Vec2::angled((quarter as f32 + step as f32 / STEPS as f32) * std::f32::consts::FRAC_PI_2);
            // Un píxel de paso entre lo lleno y lo vacío.
            add(center + way * (r - 0.5 / scale), Color32::WHITE);
            add(center + way * (r + 0.5 / scale), Color32::TRANSPARENT);
        }
        for i in (0..STEPS).map(|step| first + 1 + step * 2) {
            mesh.add_triangle(first, i, i + 2);
            mesh.add_triangle(i, i + 1, i + 3);
            mesh.add_triangle(i, i + 3, i + 2);
        }
    }
    mesh
}

/// Dónde cae cada columna.
struct Columns {
    name: f32,
    kind: Option<f32>,
    /// Borde derecho.
    size: f32,
    date: Option<f32>,
    /// La carpeta en la que se ha buscado, si son resultados.
    found: Option<PathBuf>,
}

impl Columns {
    fn new(body: Rect, Sizes { text: big, .. }: Sizes, side: bool, roomy: bool, found: Option<PathBuf>) -> Self {
        let date = (!side && body.width() > 480.0 * big).then(|| body.right() - 126.0 * big);
        let size = date.map_or(body.right() - PAD, |d| d - 18.0);
        let kind = (!side && roomy && body.width() > 760.0 * big).then_some(size - 290.0 * big);
        Self { name: body.left() + PAD, kind, size, date, found }
    }
}

/// Tramos de la ruta, del más hondo al más alto. Con más de cuatro, los de en
/// medio se quedan en «…», que lleva al que esconde.
fn trail(dir: &Path, short: bool) -> Vec<(String, &Path)> {
    let home = places::home();
    let mut trail: Vec<(String, &Path)> = Vec::new();
    for dir in dir.ancestors() {
        if dir == home {
            trail.push(("~".into(), dir));
            break;
        }
        trail.push((dir.file_name().map_or("/".into(), |n| n.to_string_lossy().into_owned()), dir));
    }
    if short {
        trail.truncate(1);
    }
    if trail.len() > 4 {
        let root = trail.pop().unwrap();
        trail[2].0 = "…".into();
        trail.truncate(3);
        trail.push(root);
    }
    trail
}

pub fn icon_button(ui: &Ui, center: Pos2, icon: look::Icon, id: &str, pal: &Palette, enabled: bool) -> Response {
    let rect = Rect::from_center_size(center, vec2(40.0, 40.0));
    let r = ui.interact(rect, Id::unique(("botón", id)), Sense::CLICK);
    if enabled && r.hovered() {
        ui.painter().rect_filled(rect, 8.0, pal.hover);
    }
    look::paint(ui.painter(), Rect::from_center_size(center, vec2(18.0, 18.0)), icon, if enabled { pal.text } else { pal.border });
    r
}

pub fn snap(ui: &Ui, rect: Rect) -> Rect {
    let k = ui.pixels_per_point();
    let round = |p: Pos2| pos2((p.x * k).round() / k, (p.y * k).round() / k);
    Rect::from_min_max(round(rect.min), round(rect.max))
}

pub fn elided(text: &str, font: FontId, color: Color32, width: f32) -> LayoutJob {
    // Un nombre puede llevar saltos de línea: aquí siempre va en una.
    let text = text.replace(char::is_control, "␊");
    let mut job = LayoutJob::single_section(text, egui::TextFormat::simple(font, color));
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    job
}

pub fn label(p: &egui::Painter, rect: Rect, text: &str, size: f32, color: Color32, align: Align) {
    let galley = p.layout_job(elided(text, FontId::proportional(size), color, rect.width()));
    let x = if align == Align::Max { rect.right() - galley.size().x } else { rect.left() };
    p.galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, color);
}

pub fn amount(entry: &Entry) -> String {
    match (entry.kind, entry.count) {
        (Kind::Folder, Some(n)) => format!("{n} elem."),
        (Kind::Folder, None) => String::new(),
        _ => size(entry.size),
    }
}

pub fn size(bytes: u64) -> String {
    let mut value = bytes as f64 / 1024.0;
    if value < 1024.0 {
        return format!("{} KB", value.ceil());
    }
    for unit in ["MB", "GB", "TB"] {
        value /= 1024.0;
        if value < 1024.0 || unit == "TB" {
            return format!("{value:.1} {unit}").replace('.', ",");
        }
    }
    unreachable!()
}

/// Con un punto cada tres cifras.
pub fn thousands(n: usize) -> String {
    let text = n.to_string();
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i > 0 && (text.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

pub fn date(seconds: i64, year: i32) -> String {
    const MONTHS: [&str; 12] = ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic"];
    let Some(t) = Local.timestamp_opt(seconds, 0).single() else { return String::new() };
    let month = MONTHS[t.month0() as usize];
    if t.year() == year { format!("{} {month} {}", t.day(), t.format("%H:%M")) } else { format!("{} {month} {}", t.day(), t.year()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_ruta_larga_se_abrevia_sin_perder_ningun_nivel() {
        let names = |dir: &str| trail(Path::new(dir), false).into_iter().rev().map(|(n, _)| n).collect::<Vec<_>>();
        assert_eq!(names("/a/b/c"), ["/", "a", "b", "c"]);
        assert_eq!(names("/a/b/c/d/e"), ["/", "…", "d", "e"]);
        // «…» lleva a la carpeta que queda justo encima de las que se ven.
        assert_eq!(trail(Path::new("/a/b/c/d/e"), false)[2].1, Path::new("/a/b/c"));
        assert_eq!(size(1), "1 KB");
        assert_eq!(size(3 << 30), "3,0 GB");
        assert_eq!([7, 1234, 223119].map(thousands), ["7", "1.234", "223.119"]);
    }
}
