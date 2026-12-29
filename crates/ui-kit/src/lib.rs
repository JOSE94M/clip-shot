//! Capa de ventana común a todas las aplicaciones: superficies Wayland en memoria
//! compartida y egui pintado por software. Sin GPU, sin toolkit y sin bucle
//! oculto: el proceso vive lo que vive la ventana.

// Solo donde hay que hablar con C o compartir memoria con el compositor.
#![deny(unsafe_code)]

mod clipboard;
pub mod icons;
#[allow(unsafe_code)]
mod keyboard;
#[allow(unsafe_code)]
mod memory;
mod raster;
#[allow(unsafe_code)]
mod shortcut;
#[allow(unsafe_code)]
mod window;

pub use clipboard::{Act, Answer, Clipboard, Drag, Format, Over};
pub use egui;
pub use memory::save_memory;
pub use raster::{Canvas, Painter};
pub use shortcut::ShortcutEditor;
pub use window::{App, Frames, OutputInfo, Placement, PxRect, Waker, run};

/// Dibuja una aplicación en memoria, sin compositor: un fotograma por cada
/// lote de eventos. Sirve para probar interfaces y ver cómo quedan.
pub fn render_offscreen(app: &mut dyn App, size: [usize; 2], frames: Vec<Vec<egui::Event>>) -> Vec<egui::Color32> {
    let ctx = egui::Context::default();
    dark_theme(&ctx);
    let mut painter = Painter::default();
    let mut pixels = vec![egui::Color32::TRANSPARENT; size[0] * size[1]];
    app.opened(0, &OutputInfo::default());
    for (i, events) in frames.into_iter().enumerate() {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0] as f32, size[1] as f32));
        let input = egui::RawInput {
            screen_rect: Some(rect),
            time: Some(i as f64 * 0.1),
            events,
            max_texture_side: Some(8192),
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| app.ui(0, ui));
        let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
        pixels.fill(egui::Color32::TRANSPARENT);
        let mut canvas = Canvas { width: size[0], height: size[1], pixels: &mut pixels };
        if app.repaint(0, &mut canvas, 1.0, Frames { kept: 0, shown: 0, now: i as u64 + 1 }).is_none() {
            app.background(0, &mut canvas, 1.0);
        }
        painter.paint(&mut canvas, &prims, out.textures_delta, 1.0);
    }
    pixels
}

/// Pestañas segmentadas. Devuelve la que se acaba de pulsar.
pub fn tabs(ui: &mut egui::Ui, names: &[&str], selected: usize) -> Option<usize> {
    use egui::{Align2, Color32, FontId, Rect, Sense, vec2};
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    ui.painter().rect_filled(bar, 9.0, palette().field);
    let width = (bar.width() - 6.0) / names.len() as f32;
    let mut clicked = None;
    for (i, name) in names.iter().enumerate() {
        let min = bar.min + vec2(3.0 + i as f32 * width, 3.0);
        let rect = Rect::from_min_size(min, vec2(width, bar.height() - 6.0));
        let resp = ui.interact(rect, ui.scope_id().with(name), Sense::click());
        let (fill, color) = match (selected == i, resp.hovered()) {
            (true, _) => (palette().accent, palette().on_accent),
            (_, true) => (palette().card, palette().text),
            _ => (Color32::TRANSPARENT, palette().muted),
        };
        ui.painter().rect_filled(rect, 7.0, fill);
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, name, FontId::proportional(13.0), color);
        if resp.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

/// Tema oscuro común a las aplicaciones.
pub fn dark_theme(ctx: &egui::Context) {
    use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle};
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.panel_fill = palette().bg;
        v.window_fill = palette().bg;
        v.extreme_bg_color = palette().field;
        v.selection.bg_fill = palette().hover;
        v.faint_bg_color = palette().card;
        v.weak_text_color = Some(palette().muted);
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        v.hyperlink_color = palette().highlight;
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.fg_stroke.color = palette().text;
            w.bg_fill = palette().card;
            w.weak_bg_fill = palette().hover;
            w.bg_stroke.color = palette().border;
            w.corner_radius = CornerRadius::same(6);
        }
        v.widgets.noninteractive.fg_stroke.color = palette().text;
        v.widgets.inactive.fg_stroke.color = palette().text;
        v.widgets.inactive.weak_bg_fill = palette().card;
        // Casillas y guías de los deslizadores.
        v.widgets.inactive.bg_fill = palette().card;
        v.widgets.hovered.weak_bg_fill = palette().hover;
        s.animation_time = 0.0;
        s.text_styles =
            [(TextStyle::Heading, 18.0), (TextStyle::Body, 14.0), (TextStyle::Button, 14.0), (TextStyle::Small, 11.5)]
                .into_iter()
                .map(|(k, size)| (k, FontId::new(size, FontFamily::Proportional)))
                .chain([(TextStyle::Monospace, FontId::monospace(13.0))])
                .collect();
    });
}

mod theme;
pub use theme::*;
pub mod settings;
