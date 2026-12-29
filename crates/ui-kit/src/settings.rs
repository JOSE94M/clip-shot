//! Panel común. Cada aplicación conserva su borrador hasta guardar o cerrar.
use crate::{PRESETS, Theme, current_theme, palette, parse, tabs};
use anyhow::Result;
use egui::{Align2, FontId, Rect, Response, RichText, Sense, Ui, vec2};

pub fn gear(ui: &mut Ui) -> Response {
    ui.add_sized([48., 24.], egui::Button::new(RichText::new("⚙").size(17.))).on_hover_text("Ajustes")
}
pub fn hint(ui: &mut Ui, msg: impl Into<String>) {
    ui.label(RichText::new(msg).size(12.5).color(palette().muted));
}
pub fn error(ui: &mut Ui, msg: impl Into<String>) {
    ui.label(RichText::new(msg).size(13.).color(palette().highlight));
}
pub fn section(ui: &mut Ui, title: &str) {
    ui.add_space(6.);
    ui.label(RichText::new(title).size(16.).color(palette().highlight));
}
pub fn switch(ui: &mut Ui, on: &mut bool, name: &str, detail: &str) {
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 50.), Sense::click());
    if response.clicked() {
        *on = !*on;
    }
    let p = palette();
    let painter = ui.painter();
    painter.rect_filled(r, 9., if response.hovered() { p.hover } else { p.card });
    let track = Rect::from_center_size(r.right_center() - vec2(31., 0.), vec2(38., 20.));
    painter.rect_filled(track, 10., if *on { p.accent } else { p.field });
    painter.circle_filled(
        track.center() + vec2(if *on { 9. } else { -9. }, 0.),
        7.,
        if *on { p.on_accent } else { p.muted },
    );
    let painter = painter.with_clip_rect(Rect::from_min_max(r.min, track.left_bottom() + vec2(-7., 15.)));
    for (label, y, size, c) in [(name, 7., 14., p.text), (detail, 26., 12., p.muted)] {
        painter.text(r.min + vec2(12., y), Align2::LEFT_TOP, label, FontId::proportional(size), c);
    }
}
pub fn number(ui: &mut Ui, label: &str, value: &mut String, max: u64) -> Option<u64> {
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(value).desired_width(80.));
        ui.label(label);
    });
    let n = value.parse().ok().filter(|v| (1..=max).contains(v));
    if n.is_none() {
        error(ui, format!("Escribe un número entre 1 y {max}."));
    }
    n
}
pub enum Action {
    Save,
    Close,
    None,
}
pub struct Panel {
    app: &'static str,
    pub tab: usize,
    original: Theme,
    draft: Theme,
    pub message: String,
}
impl Panel {
    pub fn new(app: &'static str) -> Self {
        let original = current_theme();
        Self { app, tab: 0, draft: original.clone(), original, message: String::new() }
    }
    pub fn saved(&mut self, result: Result<()>) {
        self.message = match result.and_then(|_| {
            if self.draft != self.original {
                self.draft.save(self.app)?;
                self.original = self.draft.clone();
            }
            Ok(())
        }) {
            Ok(()) => "Cambios guardados.".into(),
            Err(e) => format!("{e:#}"),
        };
    }
    pub fn cancel(&self, ctx: &egui::Context) {
        let _ = self.original.activate();
        crate::dark_theme(ctx);
        ctx.request_repaint();
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        title: &str,
        names: &[&str],
        confirm: bool,
        form: impl FnOnce(&mut Ui, usize),
    ) -> Action {
        ui.spacing_mut().item_spacing.y = 6.;
        ui.heading(title);
        if let Some(i) = tabs(ui, names, self.tab) {
            self.tab = i;
            self.message.clear();
        }
        let appearance = names.len() - 1;
        let height = (ui.available_height() - 84.).max(60.);
        egui::ScrollArea::vertical().id_salt((self.app, self.tab)).max_height(height).auto_shrink([false, false]).show(
            ui,
            |ui| {
                ui.set_width((ui.available_width() - 6.).max(100.));
                if self.tab == appearance {
                    self.appearance(ui)
                } else {
                    form(ui, self.tab);
                }
            },
        );
        let mut action = Action::None;
        ui.horizontal(|ui| {
            let p = palette();
            let title = if confirm { "Sustituir" } else { "Guardar" };
            let save = egui::Button::new(RichText::new(title).color(p.on_accent)).fill(p.accent);
            if ui.add_sized([104., 30.], save).clicked() {
                match self.draft.palette() {
                    Ok(_) => action = Action::Save,
                    Err(e) => {
                        self.tab = appearance;
                        self.message = e.to_string();
                    }
                }
            }
            if ui.add_sized([82., 30.], egui::Button::new("Cerrar")).clicked()
                || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                self.cancel(ui.ctx());
                action = Action::Close;
            }
        });
        if !self.message.is_empty() {
            error(ui, &self.message);
        }
        action
    }
    fn appearance(&mut self, ui: &mut Ui) {
        let before = self.draft.clone();
        section(ui, "Temas oscuros");
        ui.horizontal_wrapped(|ui| {
            for (index, (name, colors)) in PRESETS.iter().enumerate() {
                let preset = Theme::preset(index);
                let selected = preset == self.draft;
                let button = egui::Button::new(RichText::new(*name).color(parse(colors[3]).unwrap()))
                    .fill(parse(colors[1]).unwrap());
                let button = if selected { button.stroke(egui::Stroke::new(1.5, palette().highlight)) } else { button };
                if ui.add_sized([78., 32.], button).clicked() {
                    self.draft = preset;
                }
            }
        });
        section(ui, "Personalizar");
        hint(ui, "Pulsa una muestra o escribe un color en formato #RRGGBB.");
        for (label, s) in ["Fondo", "Tarjetas", "Texto", "Acento"].into_iter().zip(&mut self.draft.colors) {
            ui.horizontal(|ui| {
                ui.add_sized([75., 26.], egui::Label::new(label));
                let mut rgb = parse(s).unwrap_or(palette().text).to_array()[..3].try_into().unwrap();
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    *s = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                }
                ui.add(egui::TextEdit::singleline(s).desired_width(85.));
                if parse(s).is_none() {
                    error(ui, "Usa #RRGGBB");
                }
            });
        }
        if self.draft.colors.iter().all(|s| parse(s).is_some())
            && let Err(e) = self.draft.palette()
        {
            error(ui, e.to_string());
        }
        ui.add_space(5.);
        if ui.button("Volver a los colores de fábrica").clicked() {
            self.draft = Theme::default();
        }
        if ui.button("Usar estos colores en las otras apps").clicked() {
            let result = ["clip-rs", "shot-rs", "clock-rs", "files-rs", "term-rs"]
                .into_iter()
                .filter(|app| *app != self.app)
                .try_for_each(|app| self.draft.save(app));
            self.message = match result {
                Ok(()) => "Colores copiados. Se verán al abrir las otras apps.".into(),
                Err(e) => e.to_string(),
            };
        }
        ui.add_space(8.);
        let p = palette();
        egui::Frame::new().fill(p.card).corner_radius(10.).inner_margin(12.).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label("Vista previa");
            hint(ui, "Texto secundario sobre una tarjeta");
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.), Sense::hover());
            ui.painter().rect_filled(r, 2., p.accent);
        });
        if before != self.draft {
            self.message.clear();
            if self.draft.activate().is_ok() {
                crate::dark_theme(ui.ctx());
                ui.ctx().request_repaint();
            }
        }
    }
}
