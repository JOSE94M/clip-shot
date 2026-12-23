//! Ventana emergente del historial.

use clip_core::Kind;
use clip_storage::{Entry, Store};
use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{CaseMatching, Normalization, Pattern},
};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use ui_kit::{
    ACCENT, App, BG, MUTED, ShortcutEditor, TEXT,
    egui::{self, Align2, Color32, FontId, Key, Modifiers, Pos2, Rect, Sense, Stroke, TextureHandle, pos2, vec2},
};

const SIZE: egui::Vec2 = vec2(460.0, 580.0);
const ROW: f32 = 58.0;
const ROW_IMAGE: f32 = 84.0;
const ROW_IMAGE_SELECTED: f32 = 210.0;
/// Espera máxima a que el compositor diga dónde está el cursor. COSMIC tarda
/// unos 150 ms si el ratón está quieto.
const CURSOR_WAIT: Duration = Duration::from_millis(220);

/// Lo que la ventana pide al demonio.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Activate { id: i64, plain: bool },
    Pin { id: i64, pinned: bool },
    Delete { id: i64 },
    Clear,
    Pause,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    All,
    Pinned,
    Images,
    Text,
    Files,
}

const TABS: [(Tab, &str); 5] = [
    (Tab::All, "Todo"),
    (Tab::Pinned, "Fijadas"),
    (Tab::Images, "Imágenes"),
    (Tab::Text, "Texto y código"),
    (Tab::Files, "Archivos"),
];

pub struct Popup<'a> {
    entries: Vec<Entry>,
    /// Índices de `entries` que se ven, ya ordenados.
    visible: Vec<usize>,
    thumb: Box<dyn Fn(&str) -> Option<Vec<u8>> + 'a>,
    thumbs: HashMap<i64, Option<TextureHandle>>,
    act: Box<dyn FnMut(Action) + 'a>,
    matcher: Matcher,
    query: String,
    tab: Tab,
    selected: usize,
    scroll_to_selected: bool,
    confirm_clear: bool,
    paused: bool,
    /// Contraseñas que se han pedido ver.
    revealed: HashSet<i64>,
    /// Ajuste del atajo, si está abierto.
    shortcut: Option<ShortcutEditor>,
    near_cursor: bool,
    /// Esquina del panel, fijada en cuanto se conoce el cursor.
    corner: Option<Pos2>,
    opened: Instant,
    done: bool,
}

impl<'a> Popup<'a> {
    pub fn new(store: &'a Store, near_cursor: bool, paused: bool, act: impl FnMut(Action) + 'a) -> anyhow::Result<Self> {
        let mut popup = Self {
            entries: store.list()?,
            visible: Vec::new(),
            thumb: Box::new(|hash| store.thumb(hash).ok()),
            thumbs: HashMap::new(),
            act: Box::new(act),
            matcher: Matcher::new(Config::DEFAULT),
            query: String::new(),
            tab: Tab::All,
            selected: 0,
            scroll_to_selected: false,
            confirm_clear: false,
            paused,
            revealed: HashSet::new(),
            shortcut: None,
            near_cursor,
            corner: None,
            opened: Instant::now(),
            done: false,
        };
        popup.filter();
        Ok(popup)
    }

    fn filter(&mut self) {
        let tab = self.tab;
        let in_tab = |e: &Entry| match tab {
            Tab::All => true,
            Tab::Pinned => e.pinned,
            Tab::Images => e.kind == Kind::Image,
            Tab::Text => e.kind == Kind::Text,
            Tab::Files => e.kind == Kind::Files,
        };
        let candidates = (0..self.entries.len()).filter(|i| in_tab(&self.entries[*i]));
        let query = self.query.trim();
        self.visible = if query.is_empty() {
            candidates.collect()
        } else {
            let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
            let mut buf = Vec::new();
            let mut scored: Vec<(u32, usize)> = candidates
                .filter_map(|i| {
                    let e = &self.entries[i];
                    let text = match e.kind {
                        // Que buscar no sirva para adivinar una contraseña.
                        _ if e.secret => format!("contraseña {}", e.source.as_deref().unwrap_or("")),
                        Kind::Image => format!("imagen {}x{} {}", e.width, e.height, e.source.as_deref().unwrap_or("")),
                        Kind::Files => clip_core::file_paths(&e.preview).join(" "),
                        Kind::Text => e.preview.clone(),
                    };
                    buf.clear();
                    Some((pattern.score(Utf32Str::new(&text, &mut buf), &mut self.matcher)?, i))
                })
                .collect();
            // Orden estable: a igual puntuación, lo más reciente primero.
            scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
            scored.into_iter().map(|(_, i)| i).collect()
        };
        self.selected = self.selected.min(self.visible.len().saturating_sub(1));
    }

    fn current(&self) -> Option<&Entry> {
        self.visible.get(self.selected).map(|i| &self.entries[*i])
    }

    fn activate(&mut self, plain: bool) {
        if let Some(id) = self.current().map(|e| e.id) {
            (self.act)(Action::Activate { id, plain });
            self.done = true;
        }
    }

    fn toggle_pin(&mut self) {
        let Some(&i) = self.visible.get(self.selected) else { return };
        let e = &mut self.entries[i];
        e.pinned = !e.pinned;
        let (id, pinned) = (e.id, e.pinned);
        (self.act)(Action::Pin { id, pinned });
        self.entries.sort_by_key(|e| (std::cmp::Reverse(e.pinned), std::cmp::Reverse(e.used)));
        self.filter();
        self.selected = self.visible.iter().position(|i| self.entries[*i].id == id).unwrap_or(self.selected);
        self.selected = self.selected.min(self.visible.len().saturating_sub(1));
        self.scroll_to_selected = true;
    }

    fn delete(&mut self) {
        let Some(&i) = self.visible.get(self.selected) else { return };
        let id = self.entries.remove(i).id;
        self.thumbs.remove(&id);
        (self.act)(Action::Delete { id });
        self.filter();
    }

    fn keys(&mut self, ui: &egui::Ui) {
        let hit = |m, k| ui.input_mut(|i| i.consume_key(m, k));
        if hit(Modifiers::NONE, Key::Escape) {
            if self.confirm_clear {
                self.confirm_clear = false;
            } else if self.shortcut.take().is_none() {
                self.done = true;
            }
        }
        if self.shortcut.is_some() {
            return;
        }
        let last = self.visible.len().saturating_sub(1);
        let before = self.selected;
        if hit(Modifiers::NONE, Key::ArrowDown) {
            self.selected = if self.selected >= last { 0 } else { self.selected + 1 };
        }
        if hit(Modifiers::NONE, Key::ArrowUp) {
            self.selected = if self.selected == 0 { last } else { self.selected - 1 };
        }
        if hit(Modifiers::NONE, Key::PageDown) {
            self.selected = (self.selected + 7).min(last);
        }
        if hit(Modifiers::NONE, Key::PageUp) {
            self.selected = self.selected.saturating_sub(7);
        }
        self.scroll_to_selected |= before != self.selected;

        let tab = TABS.iter().position(|t| t.0 == self.tab).unwrap_or(0);
        if hit(Modifiers::SHIFT, Key::Tab) {
            self.set_tab(TABS[(tab + TABS.len() - 1) % TABS.len()].0);
        } else if hit(Modifiers::NONE, Key::Tab) {
            self.set_tab(TABS[(tab + 1) % TABS.len()].0);
        }
        if hit(Modifiers::NONE, Key::Delete) {
            self.delete();
        }
        if hit(Modifiers::CTRL, Key::P) {
            self.toggle_pin();
        }
        if hit(Modifiers::SHIFT, Key::Enter) {
            self.activate(true);
        } else if hit(Modifiers::NONE, Key::Enter) {
            self.activate(false);
        }
    }

    fn set_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.selected = 0;
        self.scroll_to_selected = true;
        self.filter();
    }

    /// Esquina del panel, o `None` si aún conviene esperar al cursor.
    fn place(&mut self, ui: &egui::Ui) -> Option<Pos2> {
        if self.corner.is_none() {
            let screen = ui.ctx().content_rect();
            let cursor = self.near_cursor.then(|| ui.input(|i| i.pointer.latest_pos())).flatten();
            let elapsed = self.opened.elapsed();
            let corner = match cursor {
                Some(p) => p + vec2(8.0, 8.0),
                None if self.near_cursor && elapsed < CURSOR_WAIT => {
                    ui.ctx().request_repaint_after(CURSOR_WAIT - elapsed);
                    return None;
                }
                None => screen.center() - SIZE / 2.0,
            };
            let max = (screen.max - SIZE - vec2(12.0, 12.0)).max(pos2(0.0, 0.0));
            self.corner = Some(corner.clamp(pos2(12.0, 12.0).min(max), max).round());
        }
        self.corner
    }

    fn close_button(&mut self, ui: &mut egui::Ui) {
        let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(rect, 6.0, Color32::from_rgb(58, 61, 71));
        }
        let r = rect.shrink(10.0);
        let stroke = Stroke::new(1.8, TEXT);
        ui.painter().line_segment([r.left_top(), r.right_bottom()], stroke);
        ui.painter().line_segment([r.right_top(), r.left_bottom()], stroke);
        self.done |= resp.on_hover_text("Cerrar (Esc)").clicked();
    }

    /// Ajuste del atajo, en lugar de la lista.
    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Atajo para abrir el historial");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.close_button(ui));
        });
        ui.add_space(12.0);
        if !ShortcutEditor::available() {
            ui.label("En los ajustes de teclado de tu escritorio, asigna una tecla a la orden «clip-rs toggle».");
        } else if let Some(editor) = &mut self.shortcut {
            editor.ui(ui);
        }
        ui.add_space(16.0);
        if ui.button("Volver").clicked() {
            self.shortcut = None;
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let mut query = std::mem::take(&mut self.query);
        let field = egui::TextEdit::singleline(&mut query)
            .hint_text("Buscar en el historial")
            .desired_width(ui.available_width() - 38.0)
            .margin(vec2(10.0, 8.0));
        let r = ui
            .horizontal(|ui| {
                let r = ui.add(field);
                self.close_button(ui);
                r
            })
            .inner;
        self.query = query;
        r.request_focus();
        if r.changed() {
            self.selected = 0;
            self.scroll_to_selected = true;
            self.filter();
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (tab, name) in TABS {
                if ui.selectable_label(self.tab == tab, name).clicked() {
                    self.set_tab(tab);
                }
            }
        });
        ui.add_space(4.0);
    }

    fn footer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let small = |t: &str| egui::RichText::new(t).small();
            if self.confirm_clear {
                ui.label(small("¿Borrar todo lo que no esté fijado?"));
                if ui.button(small("Borrar")).clicked() {
                    (self.act)(Action::Clear);
                    self.entries.retain(|e| e.pinned);
                    self.confirm_clear = false;
                    self.filter();
                }
                if ui.button(small("Cancelar")).clicked() {
                    self.confirm_clear = false;
                }
                return;
            }
            ui.label(small("Intro pega · Mayús+Intro sin formato").color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(small("Atajo")).on_hover_text("Elegir con qué teclas se abre").clicked() {
                    self.shortcut = Some(ShortcutEditor::new("clip-rs toggle", "Historial del portapapeles", "v"));
                }
                if ui.button(small("Vaciar")).clicked() {
                    self.confirm_clear = true;
                }
                if ui.button(small(if self.paused { "Reanudar" } else { "Pausar" })).clicked() {
                    self.paused = !self.paused;
                    (self.act)(Action::Pause);
                }
            });
        });
    }

    fn list(&mut self, ui: &mut egui::Ui) {
        if self.visible.is_empty() {
            let text = if self.entries.is_empty() {
                "Aún no hay nada.\nCopia algo y aparecerá aquí."
            } else {
                "Sin resultados."
            };
            ui.centered_and_justified(|ui| ui.label(egui::RichText::new(text).color(MUTED)));
            return;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let height = |i: usize, e: &Entry, selected: usize| match e.kind {
            Kind::Image if i == selected => ROW_IMAGE_SELECTED,
            Kind::Image => ROW_IMAGE,
            _ => ROW,
        };
        let mut clicked = None;
        let mut command = None;
        egui::ScrollArea::vertical().auto_shrink(false).show_viewport(ui, |ui, view| {
            let mut tops = Vec::with_capacity(self.visible.len() + 1);
            let mut y = 0.0;
            for (i, e) in self.visible.iter().enumerate() {
                tops.push(y);
                y += height(i, &self.entries[*e], self.selected);
            }
            tops.push(y);
            ui.set_height(y);
            let origin = ui.min_rect().min;
            let width = ui.available_width();
            let row_rect =
                |i: usize| Rect::from_min_max(origin + vec2(0.0, tops[i]), origin + vec2(width, tops[i + 1] - 4.0));
            if std::mem::take(&mut self.scroll_to_selected) {
                ui.scroll_to_rect(row_rect(self.selected), None);
            }
            // Solo se maquetan las filas a la vista.
            let first = tops.partition_point(|t| *t <= view.min.y).saturating_sub(1);
            for i in first..self.visible.len() {
                if tops[i] > view.max.y {
                    break;
                }
                let e = &self.entries[self.visible[i]];
                let rect = row_rect(i);
                let resp = ui.interact(rect, ui.scope_id().with(e.id), Sense::click());
                if resp.clicked() {
                    clicked = Some((i, ui.input(|s| s.modifiers.shift)));
                }
                let selected = i == self.selected;
                if e.kind == Kind::Image && !self.thumbs.contains_key(&e.id) {
                    let tex = load_thumb(ui.ctx(), (self.thumb)(&e.hash));
                    self.thumbs.insert(e.id, tex);
                }
                let thumb = self.thumbs.get(&e.id).and_then(Option::as_ref);
                let shown = !e.secret || self.revealed.contains(&e.id);
                paint_row(ui, rect, e, thumb, shown, selected, resp.hovered(), now);
                if selected || resp.contains_pointer() {
                    let mut x = rect.max.x - 10.0;
                    let pin = if e.pinned { "Soltar" } else { "Fijar" };
                    let see = e.secret.then_some((if shown { "Ocultar" } else { "Ver" }, Key::V));
                    for (name, cmd) in [("Borrar", Key::Delete), (pin, Key::P)].into_iter().chain(see) {
                        let r = Rect::from_min_max(pos2(x - 44.0, rect.max.y - 22.0), pos2(x, rect.max.y - 4.0));
                        x -= 48.0;
                        let b = ui.interact(r, ui.scope_id().with((e.id, cmd)), Sense::click());
                        let color = if b.hovered() { ACCENT } else { MUTED };
                        ui.painter().text(r.right_center(), Align2::RIGHT_CENTER, name, FontId::proportional(11.5), color);
                        if b.clicked() {
                            command = Some((i, cmd));
                        }
                    }
                }
            }
        });
        if let Some((i, cmd)) = command {
            self.selected = i;
            match cmd {
                Key::P => self.toggle_pin(),
                Key::V => {
                    let id = self.entries[self.visible[i]].id;
                    if !self.revealed.remove(&id) {
                        self.revealed.insert(id);
                    }
                }
                _ => self.delete(),
            }
        } else if let Some((i, plain)) = clicked {
            self.selected = i;
            self.activate(plain);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_row(
    ui: &egui::Ui,
    rect: Rect,
    e: &Entry,
    thumb: Option<&TextureHandle>,
    shown: bool,
    selected: bool,
    hovered: bool,
    now: i64,
) {
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let fill = match (selected, hovered) {
        (true, _) => Color32::from_rgb(48, 56, 74),
        (_, true) => Color32::from_rgb(42, 44, 52),
        _ => Color32::from_rgb(36, 37, 44),
    };
    p.rect_filled(rect, 8.0, fill);
    if e.pinned {
        let bar = Rect::from_min_size(rect.min + vec2(0.0, 8.0), vec2(3.0, rect.height() - 16.0));
        p.rect_filled(bar, 2.0, ACCENT);
    }
    let inner = rect.shrink2(vec2(12.0, 7.0));
    let mut meta = vec![age(now - e.used)];
    meta.extend(e.source.as_deref().map(short_app));
    if e.secret {
        meta.insert(0, "contraseña".into());
    }
    match e.kind {
        Kind::Image => {
            meta.push(format!("{} × {} px", e.width, e.height));
            meta.push(human_size(e.size));
            let area = Rect::from_min_max(inner.min, inner.max - vec2(0.0, 18.0));
            match thumb {
                Some(t) => {
                    let s = t.resolution_vec2();
                    let k = (area.width() / s.x).min(area.height() / s.y).min(1.0);
                    let r = Rect::from_min_size(area.min, (s * k).round());
                    p.image(t.id(), r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
                }
                None => {
                    p.text(area.min, Align2::LEFT_TOP, "Imagen no disponible", FontId::proportional(14.0), MUTED);
                }
            }
        }
        Kind::Files | Kind::Text => {
            let text = if !shown {
                // Siempre igual de larga, para no dar pistas.
                "•".repeat(12)
            } else if e.kind == Kind::Files {
                let paths = clip_core::file_paths(&e.preview);
                if paths.len() > 1 {
                    meta.push(format!("{} archivos", paths.len()));
                }
                paths.join(", ")
            } else {
                e.preview.split_whitespace().take(60).collect::<Vec<_>>().join(" ")
            };
            let mut job = egui::text::LayoutJob::simple(text, FontId::proportional(14.0), TEXT, inner.width());
            job.wrap.max_rows = 1;
            job.wrap.break_anywhere = true;
            p.galley(inner.min, ui.fonts_mut(|f| f.layout_job(job)), TEXT);
        }
    }
    p.text(inner.left_bottom(), Align2::LEFT_BOTTOM, meta.join(" · "), FontId::proportional(11.5), MUTED);
}

fn load_thumb(ctx: &egui::Context, png: Option<Vec<u8>>) -> Option<TextureHandle> {
    let img = image::load_from_memory(&png?).ok()?.into_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, &img);
    Some(ctx.load_texture("thumb", color, egui::TextureOptions::LINEAR))
}

fn age(secs: i64) -> String {
    match secs.max(0) {
        s @ 0..60 => if s < 5 { "ahora".into() } else { format!("hace {s} s") },
        s @ 60..3600 => format!("hace {} min", s / 60),
        s @ 3600..86400 => format!("hace {} h", s / 3600),
        s => format!("hace {} d", s / 86400),
    }
}

/// `org.mozilla.firefox` → `firefox`.
fn short_app(app: &str) -> String {
    app.rsplit('.').next().unwrap_or(app).to_owned()
}

fn human_size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", bytes / 1024),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

impl App for Popup<'_> {
    fn ui(&mut self, _win: usize, ui: &mut egui::Ui) {
        self.keys(ui);
        let Some(corner) = self.place(ui) else { return };
        let rect = Rect::from_min_size(corner, SIZE);
        if ui.input(|i| i.pointer.any_pressed() && i.pointer.latest_pos().is_some_and(|p| !rect.contains(p))) {
            self.done = true;
            return;
        }
        ui.painter().rect(rect, 12.0, BG, Stroke::new(1.0, Color32::from_rgb(62, 65, 76)), egui::StrokeKind::Inside);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(12.0)));
        if self.shortcut.is_some() {
            self.settings(&mut child);
            return;
        }
        self.header(&mut child);
        let body = child.available_rect_before_wrap();
        let split = body.max.y - 28.0;
        let list = Rect::from_min_max(body.min, pos2(body.max.x, split - 4.0));
        let foot = Rect::from_min_max(pos2(body.min.x, split), body.max);
        self.list(&mut child.new_child(egui::UiBuilder::new().max_rect(list)));
        self.footer(&mut child.new_child(egui::UiBuilder::new().max_rect(foot)));
    }

    fn finished(&self) -> bool {
        self.done
    }
}

#[cfg(test)]
mod tests;
