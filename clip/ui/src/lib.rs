//! Ventana emergente del historial.

mod settings;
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
use ui_kit::palette;
use ui_kit::{
    App, ShortcutEditor,
    egui::{
        self, Align2, Color32, FontId, Key, Modifiers, Painter, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle,
        epaint::RectShape, pos2, vec2,
    },
    icons::{self, Icon},
};

const SIZE: egui::Vec2 = vec2(460.0, 580.0);
/// Alto de cada fila, con la separación incluida.
const ROW: f32 = 62.0;
const ROW_IMAGE: f32 = 86.0;
const ROW_IMAGE_SELECTED: f32 = 214.0;
const GAP: f32 = 6.0;
/// Lado de los botones de cada fila.
const BUTTON: f32 = 28.0;
/// Miniaturas en memoria a partir de las que se sueltan las que no se ven.
const MAX_THUMBS: usize = 32;
/// Espera máxima a que el compositor diga dónde está el cursor. COSMIC tarda
/// unos 150 ms si el ratón está quieto.
const CURSOR_WAIT: Duration = Duration::from_millis(220);

/// Lo que la ventana pide al demonio.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Activate { id: i64, plain: bool, paste: bool },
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
    (Tab::Text, "Texto"),
    (Tab::Files, "Archivos"),
];

type Thumb<'a> = Box<dyn Fn(&str) -> Option<Vec<u8>> + 'a>;

pub struct Popup<'a> {
    entries: Vec<Entry>,
    /// Índices de `entries` que se ven, ya ordenados.
    visible: Vec<usize>,
    thumb: Thumb<'a>,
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
    saved_config: clip_core::Config,
    prefs: settings::Preferences,
    shortcut: Option<ShortcutEditor>,
    near_cursor: bool,
    /// Esquina del panel, fijada en cuanto se conoce el cursor.
    corner: Option<Pos2>,
    opened: Instant,
    done: bool,
}

impl<'a> Popup<'a> {
    pub fn new(
        store: &'a Store,
        near_cursor: bool,
        paused: bool,
        act: impl FnMut(Action) + 'a,
    ) -> anyhow::Result<Self> {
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
            saved_config: Default::default(),
            prefs: settings::Preferences::new(clip_core::Config::default()),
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
            (self.act)(Action::Activate { id, plain, paste: self.saved_config.auto_paste });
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
            } else {
                self.done = true;
            }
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
            ui.painter().rect_filled(rect, 8.0, palette().hover);
        }
        icons::paint(ui.painter(), rect.shrink(10.0), icons::CLOSE, palette().text);
        self.done |= resp.on_hover_text("Cerrar (Esc)").clicked();
    }

    pub fn configure(&mut self, config: clip_core::Config) {
        self.saved_config = config.clone();
        self.prefs = settings::Preferences::new(config);
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        if let Some(editor) = &mut self.shortcut
            && self.prefs.show(ui, editor, &mut self.saved_config)
        {
            self.shortcut = None;
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let mut query = std::mem::take(&mut self.query);
        let field = egui::TextEdit::singleline(&mut query)
            .hint_text("Buscar en el historial")
            .desired_width(ui.available_width() - 38.0)
            .frame(
                egui::Frame::new()
                    .fill(palette().field)
                    .stroke(Stroke::new(1.0, palette().border))
                    .corner_radius(9.0)
                    .inner_margin(egui::Margin { left: 36, right: 10, top: 9, bottom: 9 }),
            );
        let r = ui
            .horizontal(|ui| {
                let r = ui.add(field);
                let lens = Rect::from_center_size(pos2(r.rect.min.x + 19.0, r.rect.center().y), vec2(14.0, 14.0));
                icons::paint(ui.painter(), lens, icons::SEARCH, palette().muted);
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
        let selected = TABS.iter().position(|(tab, _)| *tab == self.tab).unwrap_or(0);
        if let Some(i) = ui_kit::tabs(ui, &TABS.map(|(_, name)| name), selected) {
            self.set_tab(TABS[i].0);
        }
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
            ui.spacing_mut().item_spacing.x = 5.0;
            hint(ui, "Intro", if self.saved_config.auto_paste { "pega" } else { "copia" });
            hint(ui, "Mayús+Intro", "sin formato");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui_kit::settings::gear(ui).clicked() {
                    if let Ok(c) = clip_core::Config::load() {
                        self.configure(c);
                    }
                    self.shortcut = Some(ShortcutEditor::new("clip-rs toggle", "Historial del portapapeles", "v"));
                }
                if ui.button(small("Vaciar")).clicked() {
                    self.confirm_clear = true;
                }
                let pause = if self.paused {
                    egui::Button::new(small("Reanudar").color(palette().on_accent)).fill(palette().accent)
                } else {
                    egui::Button::new(small("Pausar"))
                };
                if ui.add(pause).clicked() {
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
            let at = ui.max_rect().center();
            let icon = Rect::from_center_size(at - vec2(0.0, 40.0), vec2(38.0, 42.0));
            icons::paint(ui.painter(), icon, icons::CLIPBOARD, palette().accent);
            ui.painter().text(at, Align2::CENTER_TOP, text, FontId::proportional(14.0), palette().muted);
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
                |i: usize| Rect::from_min_max(origin + vec2(0.0, tops[i]), origin + vec2(width, tops[i + 1] - GAP));
            if std::mem::take(&mut self.scroll_to_selected) {
                ui.scroll_to_rect(row_rect(self.selected), None);
            }
            // Solo se maquetan las filas a la vista.
            let first = tops.partition_point(|t| *t <= view.min.y).saturating_sub(1);
            let mut last = first;
            for i in first..self.visible.len() {
                if tops[i] > view.max.y {
                    break;
                }
                last = i;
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
                let active = selected || resp.contains_pointer();
                let fill = if active { palette().hover } else { palette().card };
                ui.painter().rect_filled(rect, 10.0, fill);
                paint_row(ui, rect, e, thumb, shown, selected, now);
                if selected {
                    ui.painter().rect_stroke(rect, 10.0, Stroke::new(1.5, palette().accent), StrokeKind::Inside);
                }
                let pin = (icons::PIN, if e.pinned { "Soltar (Ctrl+P)" } else { "Fijar (Ctrl+P)" }, Key::P);
                let see = (icons::EYE, if shown { "Ocultar" } else { "Ver" }, Key::V);
                let buttons = [
                    active.then_some((icons::TRASH, "Borrar (Supr)", Key::Delete)),
                    (active || e.pinned).then_some(pin),
                    (active && e.secret).then_some(see),
                ];
                let mut r = Rect::from_min_size(rect.right_top() + vec2(-8.0 - BUTTON, 14.0), vec2(BUTTON, BUTTON));
                for (icon, tip, cmd) in buttons.into_iter().flatten() {
                    let b = ui.interact(r, ui.scope_id().with((e.id, cmd)), Sense::click());
                    if b.hovered() {
                        ui.painter().rect_filled(r, 8.0, palette().field);
                    }
                    let on = b.hovered() || cmd == Key::P && e.pinned;
                    icons::paint(
                        ui.painter(),
                        r.shrink(7.5),
                        icon,
                        if on { palette().accent } else { palette().muted },
                    );
                    r = r.translate(vec2(-BUTTON, 0.0));
                    if b.on_hover_text(tip).clicked() {
                        command = Some((i, cmd));
                    }
                }
            }
            if self.thumbs.len() > MAX_THUMBS {
                let seen: HashSet<i64> = self.visible[first..=last].iter().map(|i| self.entries[*i].id).collect();
                self.thumbs.retain(|id, _| seen.contains(id));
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

/// Icono, color y fondo de la ficha de cada tipo de entrada.
fn badge(e: &Entry) -> (Icon, Color32) {
    match e.kind {
        _ if e.secret => (icons::LOCK, Color32::from_rgb(255, 196, 140)),
        Kind::Files => (icons::FILE, Color32::from_rgb(255, 221, 130)),
        Kind::Image => (icons::IMAGE, palette().muted),
        Kind::Text if is_link(&e.preview) => (icons::LINK, Color32::from_rgb(190, 184, 255)),
        Kind::Text => (icons::TEXT, palette().accent),
    }
}

fn is_link(text: &str) -> bool {
    let text = text.trim();
    (text.starts_with("https://") || text.starts_with("http://")) && !text.contains(char::is_whitespace)
}

fn tile(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    p.rect_filled(rect, 9.0, palette().field);
    icons::paint(p, Rect::from_center_size(rect.center(), vec2(15.0, 15.0)), icon, color);
}

/// Miniatura con las esquinas redondeadas; `uv` es la parte que se enseña.
fn picture(p: &Painter, rect: Rect, thumb: &TextureHandle, uv: Rect) {
    p.add(RectShape::filled(rect, 7.0, Color32::WHITE).with_texture(thumb.id(), uv));
}

fn paint_row(
    ui: &egui::Ui,
    rect: Rect,
    e: &Entry,
    thumb: Option<&TextureHandle>,
    shown: bool,
    selected: bool,
    now: i64,
) {
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let mut meta = vec![age(now - e.used)];
    meta.extend(e.source.as_deref().map(short_app));
    if e.secret {
        meta.insert(0, "contraseña".into());
    }
    let mut inner = rect.shrink(10.0);
    // Sitio fijo para los botones, se vean o no: así no tapan el texto ni lo
    // hacen bailar al pasar el ratón.
    inner.max.x -= BUTTON * if e.secret { 3.0 } else { 2.0 } + 4.0;
    let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    let mut left = Rect::from_min_size(inner.min, vec2(36.0, 36.0));
    let title = match e.kind {
        Kind::Image => {
            meta.push(human_size(e.size));
            let size = format!("{} × {} px", e.width, e.height);
            if let (Some(t), true) = (thumb, selected) {
                // Elegida: entera y grande, con los datos debajo.
                let (area, s) = (inner.size() - vec2(0.0, 22.0), t.resolution_vec2());
                let k = (area.x / s.x).min(area.y / s.y).min(1.0);
                picture(&p, Rect::from_min_size(inner.min, (s * k).round()), t, whole);
                meta.insert(0, size);
                p.text(
                    inner.left_bottom(),
                    Align2::LEFT_BOTTOM,
                    meta.join(" · "),
                    FontId::proportional(11.5),
                    palette().muted,
                );
                return;
            }
            left.max = pos2(inner.min.x + 100.0, inner.max.y);
            match thumb {
                Some(t) => {
                    // Recorte centrado que llena el hueco sin deformar.
                    let (s, r) = (t.resolution_vec2(), left.size());
                    let k = (r.x / s.x).max(r.y / s.y);
                    picture(&p, left, t, Rect::from_center_size(pos2(0.5, 0.5), r / (s * k)));
                }
                None => tile(&p, left, icons::IMAGE, palette().muted),
            }
            if thumb.is_some() { size } else { "Imagen no disponible".into() }
        }
        // Siempre igual de larga, para no dar pistas.
        _ if !shown => "•".repeat(12),
        Kind::Files => {
            let paths = clip_core::file_paths(&e.preview);
            if paths.len() > 1 {
                meta.push(format!("{} archivos", paths.len()));
            }
            paths.join(", ")
        }
        Kind::Text => e.preview.split_whitespace().take(60).collect::<Vec<_>>().join(" "),
    };
    if e.kind != Kind::Image {
        let (icon, color) = badge(e);
        tile(&p, left, icon, color);
    }
    let x = left.max.x + 12.0;
    let mut job = egui::text::LayoutJob::simple(title, FontId::proportional(14.5), palette().text, inner.max.x - x);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let y = left.center().y;
    p.galley(pos2(x, y - 19.0), ui.fonts_mut(|f| f.layout_job(job)), palette().text);
    p.text(pos2(x, y + 18.0), Align2::LEFT_BOTTOM, meta.join(" · "), FontId::proportional(11.5), palette().muted);
}

/// Tecla dibujada y lo que hace.
fn hint(ui: &mut egui::Ui, key: &str, what: &str) {
    egui::Frame::new().fill(palette().field).corner_radius(5.0).inner_margin(egui::Margin::symmetric(5, 2)).show(
        ui,
        |ui| {
            ui.label(egui::RichText::new(key).small());
        },
    );
    ui.label(egui::RichText::new(what).small().color(palette().muted));
}

fn load_thumb(ctx: &egui::Context, png: Option<Vec<u8>>) -> Option<TextureHandle> {
    let img = image::load_from_memory(&png?).ok()?.into_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, &img);
    Some(ctx.load_texture("thumb", color, egui::TextureOptions::LINEAR))
}

fn age(secs: i64) -> String {
    match secs.max(0) {
        s @ 0..60 => {
            if s < 5 {
                "ahora".into()
            } else {
                format!("hace {s} s")
            }
        }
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
    fn shortcut_editor(&mut self, _win: usize) -> Option<&mut ShortcutEditor> {
        self.shortcut.as_mut()
    }

    fn ui(&mut self, _win: usize, ui: &mut egui::Ui) {
        if self.shortcut.is_none() {
            self.keys(ui);
        }
        let Some(corner) = self.place(ui) else { return };
        let rect = Rect::from_min_size(corner, SIZE);
        if self.shortcut.is_none()
            && ui.input(|i| i.pointer.any_pressed() && i.pointer.latest_pos().is_some_and(|p| !rect.contains(p)))
        {
            self.done = true;
            return;
        }
        // Sombra en cuatro anillos: la de egui rellena también lo que tapa el panel.
        for (i, alpha) in [34, 22, 12, 5].into_iter().enumerate() {
            let out = i as f32 * 2.5;
            let ring = rect.translate(vec2(0.0, 2.0)).expand(out);
            let stroke = Stroke::new(2.5, Color32::from_black_alpha(alpha));
            ui.painter().rect_stroke(ring, 16.0 + out, stroke, StrokeKind::Outside);
        }
        ui.painter().rect(rect, 16.0, palette().bg, Stroke::new(1.0, palette().border), StrokeKind::Inside);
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
