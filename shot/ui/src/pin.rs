use ui_kit::palette;
use crate::Shot;
use ui_kit::{
    App, Canvas,
    egui::{self, Color32, CursorIcon, Event, Key, PointerButton, Pos2, Stroke, StrokeKind},
};

/// Captura flotante: se arrastra, y se cierra con Esc, doble clic o clic derecho.
pub struct Pin {
    pixels: Vec<Color32>,
    width: usize,
    height: usize,
    pos: (i32, i32),
    grab: Option<Pos2>,
    done: bool,
}

impl Pin {
    pub fn new(shot: Shot) -> Self {
        Self {
            pixels: shot.rgba.as_chunks::<4>().0.iter().map(|c| Color32::from_rgb(c[0], c[1], c[2])).collect(),
            width: shot.width as usize,
            height: shot.height as usize,
            pos: (shot.x, shot.y),
            grab: None,
            done: false,
        }
    }
}

impl App for Pin {
    fn background(&mut self, _win: usize, canvas: &mut Canvas, _scale: f32) -> bool {
        let (w, h) = (self.width, self.height);
        for (y, row) in canvas.pixels.chunks_exact_mut(canvas.width).enumerate() {
            let line = &self.pixels[(y * h / canvas.height) * w..][..w];
            let n = row.len();
            row.iter_mut().enumerate().for_each(|(x, d)| *d = line[x * w / n]);
        }
        true
    }

    fn ui(&mut self, _win: usize, ui: &mut egui::Ui) {
        let mut moved = None;
        for e in ui.input(|i| i.events.clone()) {
            match e {
                Event::PointerButton { pos, button: PointerButton::Primary, pressed, .. } => {
                    self.grab = pressed.then_some(pos);
                }
                Event::PointerMoved(q) => moved = Some(q),
                Event::PointerButton { button: PointerButton::Secondary, pressed: true, .. }
                | Event::Key { key: Key::Escape, pressed: true, .. } => self.done = true,
                _ => {}
            }
        }
        // Las coordenadas son relativas a la ventana, que no se mueve hasta el
        // siguiente fotograma: sumar cada movimiento la haría adelantarse.
        if let (Some(g), Some(q)) = (self.grab, moved) {
            let d = q - g;
            self.pos = (self.pos.0 + d.x.round() as i32, self.pos.1 + d.y.round() as i32);
        }
        self.done |= ui.input(|i| i.pointer.button_double_clicked(PointerButton::Primary));
        let icon = if self.grab.is_some() { CursorIcon::Grabbing } else { CursorIcon::Grab };
        ui.ctx().set_cursor_icon(icon);
        ui.painter().rect_stroke(ui.ctx().content_rect(), 0.0, Stroke::new(1.0, palette().accent), StrokeKind::Inside);
    }

    fn finished(&self) -> bool {
        self.done
    }

    fn position(&self) -> (i32, i32) {
        self.pos
    }
}
