//! Ventana principal: cuentas atrás y alarmas.

use crate::{
    alerts::{self, Alert, Kind, Store, digits, local, parse_duration, parse_time, spoken},
    schedule::Syncs,
};
use chrono::{Datelike, Timelike};
use std::time::{Duration, Instant};
use ui_kit::palette;
use ui_kit::{
    App,
    egui::{self, Align2, Color32, FontId, Key, Modifiers, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2},
    icons::{self, Icon},
};

pub const SIZE: (u32, u32) = (420, 600);
const ROW: f32 = 74.0;
const BUTTON: f32 = 30.0;
/// Cada cuánto se mira si el aviso ha cambiado algo.
const RELOAD: Duration = Duration::from_millis(900);
const PRESETS: [i64; 6] = [1, 5, 10, 15, 25, 45];
const INITIALS: [&str; 7] = ["L", "M", "X", "J", "V", "S", "D"];
const DAYS: [&str; 7] = ["lunes", "martes", "miércoles", "jueves", "viernes", "sábado", "domingo"];
const MONTHS: [&str; 12] = [
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];

pub struct Clock {
    settings: Option<crate::settings::Settings>,
    store: Store,
    alerts: Vec<Alert>,
    read: Instant,
    alarms: bool,
    time: String,
    name: String,
    days: u8,
    /// Alarma que se está cambiando en el formulario.
    editing: Option<u32>,
    focus: bool,
    error: Option<String>,
    syncs: Syncs,
    done: bool,
    clock: fn() -> i64,
}

impl Clock {
    pub fn new(store: Store) -> Self {
        let (alerts, error) = match store.load() {
            Ok(list) => (list, None),
            Err(e) => (Vec::new(), Some(format!("{e:#}"))),
        };
        Self {
            settings: None,
            store,
            alerts,
            read: Instant::now(),
            alarms: false,
            time: String::new(),
            name: String::new(),
            days: 0,
            editing: None,
            focus: true,
            error,
            syncs: Syncs::default(),
            done: false,
            clock: alerts::now,
        }
    }

    fn update(&mut self, change: impl FnOnce(&mut Vec<Alert>)) {
        match self.store.update(change) {
            Ok(list) => {
                self.alerts = list;
                self.error = None;
                self.syncs.start(&self.store);
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn change(&mut self, id: u32, change: impl FnOnce(&mut Alert)) {
        self.update(|list| {
            if let Some(a) = list.iter_mut().find(|a| a.id == id) {
                change(a);
            }
        });
    }

    fn clear_form(&mut self) {
        self.time.clear();
        self.name.clear();
        self.days = 0;
        self.editing = None;
        self.focus = true;
    }

    fn start_timer(&mut self, total: i64) {
        let (now, name) = ((self.clock)(), self.name.clone());
        self.update(|l| alerts::add(l, &name, Kind::Timer { total, left: total }, now));
        self.clear_form();
    }

    fn save_alarm(&mut self, minute: u16) {
        let (now, name, days, editing) = ((self.clock)(), self.name.clone(), self.days, self.editing);
        self.update(|l| {
            alerts::add(l, &name, Kind::Alarm { minute, days }, now);
            // La cambiada conserva su sitio y su número.
            if let Some(i) = l.iter().position(|a| Some(a.id) == editing)
                && let Some(new) = l.pop()
            {
                l[i] = Alert { id: l[i].id, ..new };
            }
        });
        self.clear_form();
    }

    fn header(&mut self, ui: &mut Ui, now: i64) {
        let t = local(now);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 74.0), Sense::hover());
        let p = ui.painter().clone();
        let time = p.text(
            rect.min,
            Align2::LEFT_TOP,
            t.format("%H:%M").to_string(),
            FontId::proportional(46.0),
            palette().text,
        );
        let seconds = pos2(time.max.x + 6.0, time.max.y - 9.0);
        p.text(
            seconds,
            Align2::LEFT_BOTTOM,
            format!("{:02}", t.second()),
            FontId::proportional(20.0),
            palette().highlight,
        );
        let gear = Rect::from_min_size(rect.right_top() - vec2(48., -6.), vec2(48., 30.));
        if ui_kit::settings::gear(&mut ui.new_child(egui::UiBuilder::new().max_rect(gear))).clicked() {
            match crate::settings::Config::load() {
                Ok(c) => self.settings = Some(crate::settings::Settings::new(c)),
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        let day = DAYS[t.weekday().num_days_from_monday() as usize];
        let date = format!("{day}, {} de {}", t.day(), MONTHS[t.month0() as usize]);
        p.text(
            pos2(rect.min.x + 2.0, rect.max.y),
            Align2::LEFT_BOTTOM,
            date,
            FontId::proportional(13.5),
            palette().muted,
        );
        if let Some(tab) = ui_kit::tabs(ui, &["Cuenta atrás", "Alarmas"], self.alarms as usize) {
            self.alarms = tab == 1;
            self.clear_form();
        }
        ui.add_space(4.0);
    }

    /// Los dos campos y el botón. Devuelve si se ha pulsado Intro o el botón.
    fn fields(&mut self, ui: &mut Ui, hint: &str, name: &str, button: &str, valid: bool) -> bool {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let space = ui.available_width() - 96.0 - 16.0;
            let first = field(ui, &mut self.time, hint, space * 0.42);
            if std::mem::take(&mut self.focus) {
                first.request_focus();
            }
            let second = field(ui, &mut self.name, name, space * 0.58);
            let (rect, resp) = ui.allocate_exact_size(vec2(96.0, first.rect.height()), Sense::click());
            let fill = if valid { palette().accent } else { palette().card };
            ui.painter().rect_filled(rect, 9.0, fill);
            let color = if valid { palette().on_accent } else { palette().muted };
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, button, FontId::proportional(14.0), color);
            let enter = (first.lost_focus() || second.lost_focus()) && ui.input(|i| i.key_pressed(Key::Enter));
            if enter && !valid {
                first.request_focus();
            }
            valid && (enter || resp.clicked())
        })
        .inner
    }

    fn timer_form(&mut self, ui: &mut Ui) {
        let total = parse_duration(&self.time);
        if self.fields(ui, "10 o 1h 30m", "Nombre", "Empezar", total.is_some())
            && let Some(total) = total
        {
            return self.start_timer(total);
        }
        let note = match total {
            Some(t) => (spoken(t), palette().highlight),
            None if self.time.trim().is_empty() => ("Un número solo son minutos".into(), palette().muted),
            None => ("No lo entiendo: prueba 10, 45s o 1h 30m".into(), palette().highlight),
        };
        ui.label(RichText::new(note.0).small().color(note.1));
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
        let width = (bar.width() + 6.0) / PRESETS.len() as f32;
        for (i, minutes) in PRESETS.into_iter().enumerate() {
            let rect = Rect::from_min_size(bar.min + vec2(i as f32 * width, 0.0), vec2(width - 6.0, bar.height()));
            if chip(ui, rect, &format!("{minutes} min"), false) {
                self.start_timer(minutes * 60);
            }
        }
    }

    fn alarm_form(&mut self, ui: &mut Ui) {
        let minute = parse_time(&self.time);
        let button = if self.editing.is_some() { "Guardar" } else { "Añadir" };
        if self.fields(ui, "7:30", "Nombre", button, minute.is_some())
            && let Some(minute) = minute
        {
            return self.save_alarm(minute);
        }
        let note = match minute {
            None if !self.time.trim().is_empty() => ("Escribe la hora así: 7:30".into(), palette().highlight),
            _ => (days_text(self.days), palette().muted),
        };
        ui.label(RichText::new(note.0).small().color(note.1));
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
        let width = (bar.width() + 6.0) / INITIALS.len() as f32;
        for (i, day) in INITIALS.into_iter().enumerate() {
            let rect = Rect::from_min_size(bar.min + vec2(i as f32 * width, 0.0), vec2(width - 6.0, bar.height()));
            if chip(ui, rect, day, self.days & (1 << i) != 0) {
                self.days ^= 1 << i;
            }
        }
    }

    fn list(&mut self, ui: &mut Ui, now: i64) {
        let alarms = self.alarms;
        let mut rows: Vec<Alert> =
            self.alerts.iter().filter(|a| matches!(a.kind, Kind::Alarm { .. }) == alarms).cloned().collect();
        if rows.is_empty() {
            let rect = ui.available_rect_before_wrap();
            let icon = Rect::from_center_size(rect.center() - vec2(0.0, 26.0), vec2(34.0, 34.0));
            icons::paint(ui.painter(), icon, icons::BELL, palette().border);
            let text = if alarms { "No tienes alarmas" } else { "Nada en marcha" };
            let at = rect.center() + vec2(0.0, 14.0);
            ui.painter().text(at, Align2::CENTER_CENTER, text, FontId::proportional(14.0), palette().muted);
            return;
        }
        rows.sort_by_key(|a| match a.kind {
            Kind::Alarm { minute, .. } => (false, minute as i64),
            Kind::Timer { .. } => (a.at.is_none(), a.at.unwrap_or(0)),
        });
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for a in rows {
                self.row(ui, &a, now);
            }
        });
    }

    fn row(&mut self, ui: &mut Ui, a: &Alert, now: i64) {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let on = a.at.is_some();
        let alarm = matches!(a.kind, Kind::Alarm { .. });
        let edited = self.editing == Some(a.id);
        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        p.rect_filled(rect, 11.0, if alarm && (resp.hovered() || edited) { palette().hover } else { palette().card });
        if edited {
            p.rect_stroke(rect, 11.0, Stroke::new(1.5, palette().accent), StrokeKind::Inside);
        }
        let (big, detail) = match a.kind {
            _ if a.due(now) => ("¡Ya!".into(), a.title()),
            Kind::Timer { total, left } => {
                let left = a.at.map_or(left, |at| at - now);
                let bar = Rect::from_min_max(pos2(rect.min.x + 16.0, rect.max.y - 9.0), rect.max - vec2(16.0, 6.0));
                p.rect_filled(bar, 1.5, palette().field);
                let mut full = bar;
                full.max.x = bar.min.x + bar.width() * (left as f32 / total as f32).clamp(0.0, 1.0);
                p.rect_filled(full, 1.5, if on { palette().accent } else { palette().muted });
                let end = match a.at {
                    Some(at) => format!("termina a las {}", local(at).format("%H:%M")),
                    None => "en pausa".into(),
                };
                (digits(left), join(&a.name, &end))
            }
            Kind::Alarm { minute, days } => {
                let wait = a.at.map(|at| format!("en {}", spoken((at - now + 59) / 60 * 60)));
                // Con días, lo que falta se ve al pasar el ratón: juntos no caben.
                let when = if days == 0 { wait.clone().unwrap_or_else(|| "apagada".into()) } else { days_text(days) };
                if let (true, Some(wait)) = (days != 0, wait) {
                    resp.clone().on_hover_text(format!("Suena {wait}"));
                }
                (format!("{:02}:{:02}", minute / 60, minute % 60), join(&a.name, &when))
            }
        };
        let left = rect.min.x + 16.0;
        let color = if on { palette().text } else { palette().muted };
        let baseline = rect.min.y + if alarm { 8.0 } else { 5.0 };
        p.text(pos2(left, baseline), Align2::LEFT_TOP, big, FontId::proportional(28.0), color);
        // El texto se corta antes de los botones.
        let buttons = if alarm { 2.0 } else { 3.0 };
        let room = rect.width() - 32.0 - buttons * BUTTON - if alarm { 14.0 } else { 0.0 };
        let mut job = egui::text::LayoutJob::simple_singleline(detail, FontId::proportional(12.5), palette().muted);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let galley = p.layout_job(job);
        p.galley(pos2(left, baseline + 34.0), galley, palette().muted);

        let mut r = Rect::from_min_size(
            pos2(rect.max.x - 10.0 - BUTTON, rect.min.y + (ROW - BUTTON) / 2.0 - if alarm { 0.0 } else { 3.0 }),
            vec2(BUTTON, BUTTON),
        );
        let id = a.id;
        if icon_button(ui, r, icons::TRASH, "Borrar", palette().muted) {
            if edited {
                self.clear_form();
            }
            return self.update(|l| l.retain(|a| a.id != id));
        }
        r = r.translate(vec2(-BUTTON, 0.0));
        if alarm {
            r.min.x -= 14.0;
            if switch(ui, r, on) {
                return self.change(id, |a| a.toggle(now));
            }
            if resp.clicked()
                && let Kind::Alarm { minute, days } = a.kind
            {
                self.time = format!("{}:{:02}", minute / 60, minute % 60);
                self.name = a.name.clone();
                self.days = days;
                self.editing = Some(id);
                self.focus = true;
            }
            return;
        }
        if a.due(now) {
            return;
        }
        let (icon, tip) = if on { (icons::PAUSE, "Pausar") } else { (icons::PLAY, "Seguir") };
        if icon_button(ui, r, icon, tip, palette().accent) {
            return self.change(id, |a| a.toggle(now));
        }
        r = r.translate(vec2(-BUTTON, 0.0));
        let more = ui.interact(r, ui.scope_id().with((id, "+1")), Sense::click()).on_hover_text("Un minuto más");
        let color = if more.hovered() { palette().text } else { palette().muted };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, "+1", FontId::proportional(14.0), color);
        if more.clicked() {
            self.change(id, Alert::add_minute);
        }
    }
}

impl App for Clock {
    fn ui(&mut self, _win: usize, ui: &mut Ui) {
        ui.painter().rect_filled(ui.max_rect(), 0.0, palette().bg);
        if let Some(s) = &mut self.settings {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect().shrink(16.)));
            if s.show(&mut child) {
                self.settings = None;
            }
            return;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            match self.editing {
                Some(_) => self.clear_form(),
                None => self.done = true,
            }
        }
        if self.read.elapsed() >= RELOAD {
            self.read = Instant::now();
            match self.store.load() {
                Ok(list) => self.alerts = list,
                Err(e) => self.error = Some(format!("{e:#}")),
            }
        }
        if let Some(e) = self.syncs.take_error() {
            self.error = Some(e);
        }
        let now = (self.clock)();
        // Hasta el próximo cambio de segundo (`now` redondea hacia arriba).
        let millis = chrono::Utc::now().timestamp_millis().rem_euclid(1000) as u64;
        ui.ctx().request_repaint_after(Duration::from_millis(1001 - millis));

        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect().shrink2(vec2(18.0, 16.0))));
        let ui = &mut ui;
        ui.spacing_mut().item_spacing.y = 8.0;
        self.header(ui, now);
        if self.alarms {
            self.alarm_form(ui)
        } else {
            self.timer_form(ui)
        }
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).small().color(palette().highlight));
        }
        ui.add_space(4.0);
        self.list(ui, now);
    }

    fn finished(&self) -> bool {
        self.done
    }
}

fn join(name: &str, detail: &str) -> String {
    if name.is_empty() { detail.into() } else { format!("{name} · {detail}") }
}

fn days_text(days: u8) -> String {
    match days {
        0 => "Una sola vez".into(),
        0b001_1111 => "De lunes a viernes".into(),
        0b110_0000 => "Fines de semana".into(),
        0b111_1111 => "Todos los días".into(),
        _ => (0..7).filter(|i| days & (1 << i) != 0).map(|i| INITIALS[i]).collect::<Vec<_>>().join(" "),
    }
}

fn field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> egui::Response {
    let frame = egui::Frame::new()
        .fill(palette().field)
        .stroke(Stroke::new(1.0, palette().border))
        .corner_radius(9.0)
        .inner_margin(egui::Margin::symmetric(11, 9));
    let edit = egui::TextEdit::singleline(text).hint_text(hint).char_limit(60).desired_width(width).frame(frame);
    ui.add(edit)
}

fn chip(ui: &Ui, rect: Rect, text: &str, on: bool) -> bool {
    let resp = ui.interact(rect, ui.scope_id().with(("chip", text)), Sense::click());
    let (fill, color) = match (on, resp.hovered()) {
        (true, _) => (palette().accent, palette().on_accent),
        (_, true) => (palette().hover, palette().text),
        _ => (palette().card, palette().text),
    };
    ui.painter().rect_filled(rect, 8.0, fill);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.0), color);
    resp.clicked()
}

fn icon_button(ui: &Ui, rect: Rect, icon: Icon, tip: &str, color: Color32) -> bool {
    let id = ui.scope_id().with((tip, rect.min.y as i32));
    let resp = ui.interact(rect, id, Sense::click()).on_hover_text(tip);
    icons::paint(ui.painter(), rect.shrink(8.0), icon, if resp.hovered() { palette().text } else { color });
    resp.clicked()
}

fn switch(ui: &Ui, rect: Rect, on: bool) -> bool {
    let resp = ui.interact(rect, ui.scope_id().with(("switch", rect.min.y as i32)), Sense::click());
    let track = Rect::from_center_size(rect.center(), vec2(36.0, 20.0));
    ui.painter().rect_filled(track, 10.0, if on { palette().accent } else { palette().field });
    let x = if on { track.max.x - 10.0 } else { track.min.x + 10.0 };
    ui.painter().circle_filled(pos2(x, track.center().y), 7.0, if on { palette().on_accent } else { palette().muted });
    resp.on_hover_text(if on { "Apagar" } else { "Encender" }).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui_kit::{egui::Event, render_offscreen};

    /// Sábado 26 de diciembre de 2026, 15:42:07 en la hora local del equipo.
    fn fixed() -> i64 {
        use chrono::TimeZone;
        chrono::Local.with_ymd_and_hms(2026, 12, 26, 15, 42, 7).unwrap().timestamp()
    }

    fn clock(name: &str) -> Clock {
        let dir = std::env::temp_dir().join(format!("clock-rs-ui-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut c = Clock { clock: fixed, ..Clock::new(Store { dir }) };
        let add = |l: &mut Vec<Alert>, name: &str, kind| alerts::add(l, name, kind, fixed() - 100);
        c.alerts = c
            .store
            .update(|l| {
                add(l, "Pizza", Kind::Timer { total: 600, left: 600 });
                add(l, "", Kind::Timer { total: 5400, left: 5400 });
                add(l, "Un nombre larguísimo que no debe tapar los botones", Kind::Timer { total: 1500, left: 1500 });
                l[1].toggle(fixed());
                add(l, "Trabajo", Kind::Alarm { minute: 450, days: 0b001_1111 });
                add(l, "", Kind::Alarm { minute: 1200, days: 0 });
                add(l, "Gimnasio", Kind::Alarm { minute: 1110, days: 0b001_0101 });
                l[5].toggle(fixed());
            })
            .unwrap();
        c
    }

    fn draw(name: &str, c: &mut Clock, frames: Vec<Vec<Event>>) -> Vec<Color32> {
        let size = [SIZE.0 as usize, SIZE.1 as usize];
        let px = render_offscreen(c, size, frames);
        if let Some(dir) = std::env::var_os("SNAPSHOT_DIR") {
            let bytes = px.iter().flat_map(|c| c.to_array()).collect();
            let img = image::RgbaImage::from_raw(SIZE.0, SIZE.1, bytes).unwrap();
            img.save(std::path::PathBuf::from(dir).join(format!("clock-{name}.png"))).unwrap();
        }
        std::fs::remove_dir_all(&c.store.dir).unwrap();
        px
    }

    fn click(x: f32, y: f32) -> Vec<Vec<Event>> {
        let button = |pressed| Event::PointerButton {
            pos: pos2(x, y),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![vec![Event::PointerMoved(pos2(x, y))], vec![button(true)], vec![button(false)], vec![]]
    }

    #[test]
    fn vistas() {
        let px = draw("cuentas", &mut clock("a"), vec![vec![], vec![]]);
        // Entre el nombre largo y el «+1» solo hay tarjeta.
        let clean = |x: usize| (340..380).all(|y| px[y * SIZE.0 as usize + x] == palette().card);
        assert!((299..303).all(clean));
        let mut c = clock("b");
        c.alarms = true;
        draw("alarmas", &mut c, vec![vec![], vec![]]);
        let mut c = clock("c");
        c.alerts.clear();
        c.time = "10x".into();
        draw("vacia", &mut c, vec![vec![], vec![]]);
    }

    /// Cada llamada es una interfaz nueva: el foco hay que volver a pedirlo.
    fn run(c: &mut Clock, frames: Vec<Vec<Event>>) {
        c.focus = true;
        render_offscreen(c, [SIZE.0 as usize, SIZE.1 as usize], frames);
    }

    fn intro() -> Vec<Vec<Event>> {
        let key = Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        vec![vec![], vec![], vec![key], vec![]]
    }

    #[test]
    fn empezar_cuentas() {
        let mut c = clock("d");
        run(&mut c, click(82.0, 223.0));
        let new = c.alerts.last().unwrap();
        assert_eq!((&new.kind, new.at), (&Kind::Timer { total: 300, left: 300 }, Some(fixed() + 300)));
        (c.time, c.name) = ("90s".into(), "Té".into());
        run(&mut c, intro());
        assert_eq!((c.alerts.last().unwrap().name.as_str(), c.alerts.last().unwrap().at), ("Té", Some(fixed() + 90)));
        assert!(c.time.is_empty());
        c.time = "nada".into();
        run(&mut c, intro());
        assert_eq!((c.alerts.len(), c.time.as_str()), (8, "nada"));
        std::fs::remove_dir_all(&c.store.dir).unwrap();
    }

    #[test]
    fn cambiar_y_apagar_alarmas() {
        let mut c = clock("e");
        c.alarms = true;
        run(&mut c, click(100.0, 288.0));
        assert_eq!((c.editing, c.time.as_str(), c.name.as_str(), c.days), (Some(4), "7:30", "Trabajo", 0b001_1111));
        c.time = "8:15".into();
        run(&mut c, intro());
        assert_eq!((c.alerts.len(), c.editing), (6, None));
        let a = &c.alerts[3];
        assert_eq!((a.id, a.name.as_str(), &a.kind), (4, "Trabajo", &Kind::Alarm { minute: 495, days: 0b001_1111 }));
        run(&mut c, click(340.0, 288.0));
        assert_eq!((c.alerts[3].at, c.editing), (None, None), "el interruptor no abre la edición");
        std::fs::remove_dir_all(&c.store.dir).unwrap();
    }

    #[test]
    fn temas_en_reloj_y_ajustes() {
        for i in 0..2 {
            ui_kit::Theme::preset(i).activate().unwrap();
            let name = format!("tema-{i}");
            draw(&name, &mut clock(&name), vec![vec![], vec![]]);
            for tab in 0..2 {
                let mut c = clock(&name);
                let mut settings = crate::settings::Settings::new(Default::default());
                settings.panel.tab = tab;
                c.settings = Some(settings);
                draw(&format!("{name}-{tab}"), &mut c, vec![vec![], vec![]]);
            }
        }
    }
}
