//! Aviso: ventana siempre visible que no roba el teclado, y sonido.

use crate::settings::Config;
use crate::{
    alerts::{self, Alert, Kind, Store, dismiss, local, now},
    schedule::Syncs,
};
use anyhow::Result;
use std::{
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, RecvTimeoutError, channel},
    time::Duration,
};
use ui_kit::palette;
use ui_kit::{
    App, Placement,
    egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2},
    icons,
};

const WIDTH: u32 = 380;
const ROW: f32 = 104.0;
const MARGIN: f32 = 10.0;
pub fn preview(file: &str) -> Result<()> {
    for player in ["pw-play", "paplay"] {
        if Command::new(player).arg(file).stdin(Stdio::null()).status().is_ok_and(|s| s.success()) {
            return Ok(());
        }
    }
    anyhow::bail!("No se pudo reproducir. Comprueba el sonido y el reproductor.")
}

pub fn run(store: Store) -> Result<()> {
    let due = pending(&store)?.len();
    if due == 0 {
        return Ok(());
    }
    let (stop, stopped) = channel::<()>();
    let config = Config::load().unwrap_or_default();
    let sound = config.enabled.then(|| {
        let config = config.clone();
        let store = store.clone();
        std::thread::spawn(move || play(&store, &stopped, &config))
    });
    let height = (due.min(4) as f32 * ROW + 2.0 * MARGIN) as u32;
    let mut ring = Ring { config, store, due: Vec::new(), syncs: Syncs::default(), done: false };
    let shown = ui_kit::run(&mut ring, Placement::Floating { output: None, width: WIDTH, height }, None);
    if shown.is_err() {
        // Sin ventana no se podría parar.
        eprintln!("no se puede mostrar el aviso");
    }
    drop(stop);
    if let Some(sound) = sound {
        let _ = sound.join();
    }
    shown
}

fn pending(store: &Store) -> Result<Vec<Alert>> {
    let now = now();
    Ok(store.load()?.into_iter().filter(|a| a.due(now)).collect())
}

/// Repite el sonido mientras haya avisos recientes. Va aparte de la ventana,
/// que no se refresca con la pantalla apagada.
fn play(store: &Store, stopped: &Receiver<()>, config: &Config) {
    let mut child: Option<Child> = None;
    let mut player = ["pw-play", "paplay"].into_iter();
    let mut current = player.next();
    loop {
        let limit = now() - config.seconds;
        let loud = pending(store).is_ok_and(|l| l.iter().any(|a| a.at.is_some_and(|at| at > limit)));
        match child.as_mut().map(Child::try_wait) {
            Some(Ok(None)) if !loud => silence(&mut child),
            Some(Ok(None)) => {}
            // No sabe o no puede: se prueba el siguiente.
            Some(Ok(Some(status))) if !status.success() => {
                current = player.next();
                child = None;
            }
            _ => child = None,
        }
        if let (true, None, Some(cmd)) = (loud, &child, current) {
            let null = Stdio::null;
            match Command::new(cmd).arg(config.file()).stdin(null()).stdout(null()).stderr(null()).spawn() {
                Ok(c) => child = Some(c),
                Err(_) => current = player.next(),
            }
        }
        if !matches!(stopped.recv_timeout(Duration::from_millis(200)), Err(RecvTimeoutError::Timeout)) {
            return silence(&mut child);
        }
    }
}

fn silence(child: &mut Option<Child>) {
    if let Some(mut c) = child.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

struct Ring {
    config: Config,
    store: Store,
    due: Vec<Alert>,
    syncs: Syncs,
    done: bool,
}

impl Ring {
    fn update(&mut self, change: impl FnOnce(&mut Vec<Alert>)) {
        match self.store.update(change) {
            Ok(_) => self.syncs.start(&self.store),
            Err(e) => eprintln!("{e:#}"),
        }
    }

    /// `more`: avisos que no caben en la ventana.
    fn row(&mut self, ui: &mut Ui, a: &Alert, more: usize) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW - 8.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 12.0, palette().bg);
        p.rect_stroke(rect, 12.0, Stroke::new(1.5, palette().accent), StrokeKind::Inside);
        let tile = Rect::from_min_size(rect.min + vec2(12.0, 12.0), vec2(36.0, 36.0));
        p.rect_filled(tile, 9.0, palette().card);
        icons::paint(p, tile.shrink(9.0), icons::BELL, palette().accent);
        let at = a.at.unwrap_or_default();
        let time = local(at).format("%H:%M");
        let mut detail = match (now() - at > self.config.seconds, &a.kind) {
            (true, _) => format!("Era a las {time}"),
            (_, Kind::Timer { .. }) => "Ha terminado".into(),
            _ => time.to_string(),
        };
        if more > 0 {
            detail += &format!(" · y {more} más");
        }
        let x = tile.max.x + 12.0;
        let mut job = egui::text::LayoutJob::simple_singleline(a.title(), FontId::proportional(16.0), palette().text);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.max.x - x - 14.0);
        let galley = p.layout_job(job);
        p.galley(pos2(x, tile.min.y - 1.0), galley, palette().text);
        p.text(pos2(x, tile.max.y + 1.0), Align2::LEFT_BOTTOM, detail, FontId::proportional(12.5), palette().muted);

        let width = (rect.width() - 32.0) / 2.0;
        let r = Rect::from_min_size(pos2(rect.min.x + 12.0, rect.max.y - 40.0), vec2(width, 30.0));
        let id = a.id;
        if button(ui, r, (id, "Parar"), palette().accent, palette().on_accent) {
            self.update(|l| dismiss(l, id, now()));
        }
        if button(
            ui,
            r.translate(vec2(width + 8.0, 0.0)),
            (id, &format!("{} min más", self.config.minutes)),
            palette().card,
            palette().text,
        ) {
            let delay = self.config.minutes * 60;
            self.update(|l| {
                if let Some(a) = l.iter_mut().find(|a| a.id == id) {
                    a.at = Some(alerts::now() + delay);
                }
            });
        }
    }
}

fn button(ui: &Ui, rect: Rect, id: (u32, &str), fill: Color32, color: Color32) -> bool {
    let resp = ui.interact(rect, ui.scope_id().with(id), Sense::click());
    let hover = if fill == palette().card { palette().hover } else { fill };
    ui.painter().rect_filled(rect, 8.0, if resp.hovered() { hover } else { fill });
    ui.painter().rect_stroke(rect, 8.0, Stroke::new(1.0, palette().border), StrokeKind::Inside);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, id.1, FontId::proportional(14.0), color);
    resp.clicked()
}

impl App for Ring {
    fn ui(&mut self, _win: usize, ui: &mut Ui) {
        // Puede vencer otro mientras la ventana está abierta.
        match pending(&self.store) {
            Ok(due) => self.due = due,
            Err(e) => eprintln!("{e:#}"),
        }
        self.done = self.due.is_empty();
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect().shrink(MARGIN)));
        ui.spacing_mut().item_spacing.y = 8.0;
        let more = self.due.len().saturating_sub((ui.max_rect().height() / ROW) as usize);
        egui::ScrollArea::vertical().auto_shrink(false).show(&mut ui, |ui| {
            for a in self.due.clone() {
                self.row(ui, &a, more);
            }
        });
    }

    fn finished(&self) -> bool {
        self.done
    }

    /// Arriba a la izquierda, por debajo del panel.
    fn position(&self) -> (i32, i32) {
        (16, 48)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui_kit::{
        egui::{Event, Modifiers, PointerButton},
        render_offscreen,
    };

    #[test]
    fn parar_y_posponer() {
        let store = Store { dir: std::env::temp_dir().join(format!("clock-rs-ring-{}", std::process::id())) };
        let _ = std::fs::remove_dir_all(&store.dir);
        store
            .update(|l| {
                alerts::add(l, "Pizza", Kind::Timer { total: 60, left: 60 }, now() - 60);
                alerts::add(l, "", Kind::Alarm { minute: 450, days: 0 }, now());
                l[1].at = Some(now() - 4000);
            })
            .unwrap();
        let mut ring = Ring {
            config: Config { minutes: 7, ..Config::default() },
            store: store.clone(),
            due: Vec::new(),
            syncs: Syncs::default(),
            done: false,
        };
        let size = [WIDTH as usize, (2.0 * (ROW + MARGIN)) as usize];
        for i in 0..2 {
            ui_kit::Theme::preset(i).activate().unwrap();
            let px = render_offscreen(&mut ring, size, vec![vec![], vec![]]);
            if let Some(dir) = std::env::var_os("SNAPSHOT_DIR") {
                let bytes = px.iter().flat_map(|c| c.to_array()).collect();
                let img = image::RgbaImage::from_raw(size[0] as u32, size[1] as u32, bytes).unwrap();
                let dir = std::path::PathBuf::from(dir);
                if i == 0 {
                    img.save(dir.join("clock-aviso.png")).unwrap();
                }
                img.save(dir.join(format!("clock-aviso-{i}.png"))).unwrap();
            }
        }
        let press = |x: f32, y: f32| {
            let pos = pos2(x, y);
            let b = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            vec![vec![], vec![Event::PointerMoved(pos)], vec![b(true)], vec![b(false)], vec![]]
        };
        // «7 min más» de la segunda y «Parar» de la primera.
        render_offscreen(&mut ring, size, press(280.0, MARGIN + ROW + 70.0));
        let list = store.load().unwrap();
        assert!((now() + 7 * 60 - list[1].at.unwrap()).abs() <= 2, "pospuesta");
        assert!(!ring.done);
        render_offscreen(&mut ring, size, press(100.0, MARGIN + 70.0));
        assert_eq!(store.load().unwrap().len(), 1, "la cuenta atrás se borra");
        assert!(ring.done);
        std::fs::remove_dir_all(&store.dir).unwrap();
    }
}
