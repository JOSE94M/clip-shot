//! Capa de ventana común a clip-rs y shot-rs: superficies Wayland en memoria
//! compartida y egui pintado por software. Sin GPU, sin toolkit y sin bucle
//! oculto: el proceso vive lo que vive la ventana.

mod keyboard;
mod raster;
mod shortcut;
mod window;

pub use egui;
pub use raster::{Canvas, Painter};
pub use shortcut::ShortcutEditor;
pub use window::{App, OutputInfo, Placement, run};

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
        app.background(0, &mut canvas, 1.0);
        painter.paint(&mut canvas, &prims, out.textures_delta, 1.0);
    }
    pixels
}

/// Tema oscuro común a las dos aplicaciones.
pub fn dark_theme(ctx: &egui::Context) {
    use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle};
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.panel_fill = BG;
        v.window_fill = BG;
        v.extreme_bg_color = Color32::from_rgb(20, 21, 25);
        v.selection.bg_fill = ACCENT.gamma_multiply(0.45);
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        v.hyperlink_color = ACCENT;
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = CornerRadius::same(6);
        }
        v.widgets.noninteractive.fg_stroke.color = TEXT;
        v.widgets.inactive.fg_stroke.color = TEXT;
        v.widgets.inactive.weak_bg_fill = Color32::from_rgb(45, 47, 55);
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(58, 61, 71);
        s.animation_time = 0.0;
        s.text_styles = [
            (TextStyle::Heading, 18.0),
            (TextStyle::Body, 14.0),
            (TextStyle::Button, 14.0),
            (TextStyle::Small, 11.5),
        ]
        .into_iter()
        .map(|(k, size)| (k, FontId::new(size, FontFamily::Proportional)))
        .chain([(TextStyle::Monospace, FontId::monospace(13.0))])
        .collect();
    });
}

pub const BG: egui::Color32 = egui::Color32::from_rgb(30, 31, 37);
pub const TEXT: egui::Color32 = egui::Color32::from_rgb(222, 224, 230);
pub const MUTED: egui::Color32 = egui::Color32::from_rgb(146, 150, 163);
pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(82, 153, 245);
