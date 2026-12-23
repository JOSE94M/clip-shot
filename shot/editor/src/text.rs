//! Texto dibujado como trazados, con las fuentes incluidas en el binario.

use crate::{P, Style, draw::paint};
use epaint_default_fonts::{HACK_REGULAR, NOTO_EMOJI_REGULAR, UBUNTU_LIGHT};
use std::sync::OnceLock;
use tiny_skia::{FillRule, LineJoin, PathBuilder, PixmapMut, Rect, Stroke, Transform};
use ttf_parser::{Face, OutlineBuilder};

const LINE: f32 = 1.25;

pub(crate) fn pill_margin(size: f32) -> f32 {
    size * 0.35
}

pub fn step_radius(width: f32) -> f32 {
    10.0 + width * 1.8
}

fn faces() -> &'static [Face<'static>] {
    static FACES: OnceLock<Vec<Face<'static>>> = OnceLock::new();
    FACES.get_or_init(|| {
        [UBUNTU_LIGHT, HACK_REGULAR, NOTO_EMOJI_REGULAR].into_iter().filter_map(|f| Face::parse(f, 0).ok()).collect()
    })
}

struct Outline<'a> {
    path: &'a mut PathBuilder,
    x: f32,
    y: f32,
    k: f32,
}

impl Outline<'_> {
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.k, self.y - y * self.k)
    }
}

impl OutlineBuilder for Outline<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.path.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.path.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let ((x1, y1), (x, y)) = (self.at(x1, y1), self.at(x, y));
        self.path.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let ((x1, y1), (x2, y2), (x, y)) = (self.at(x1, y1), self.at(x2, y2), self.at(x, y));
        self.path.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.path.close();
    }
}

/// Recorre las letras de una línea y devuelve su ancho.
fn layout(line: &str, size: f32, mut glyph: impl FnMut(&Face, ttf_parser::GlyphId, f32, f32)) -> f32 {
    let mut x = 0.0;
    for c in line.chars() {
        let found = faces().iter().find_map(|f| Some((f, f.glyph_index(c)?)));
        let Some((face, id)) = found.or_else(|| faces().first().map(|f| (f, ttf_parser::GlyphId(0)))) else { continue };
        let k = size / face.units_per_em() as f32;
        glyph(face, id, x, k);
        x += face.glyph_hor_advance(id).unwrap_or(0) as f32 * k;
    }
    x
}

/// Ancho y alto de un texto, que puede tener varias líneas.
pub fn measure(text: &str, style: &Style) -> (f32, f32) {
    let size = style.text_size;
    let width = text.split('\n').map(|l| layout(l, size, |_, _, _, _| {})).fold(0.0, f32::max);
    (width.max(size * 0.5), text.split('\n').count() as f32 * size * LINE)
}

fn glyphs(canvas: &mut PixmapMut, at: P, text: &str, size: f32, color: [u8; 3], bold: bool) {
    let mut path = PathBuilder::new();
    for (i, line) in text.split('\n').enumerate() {
        let y = at.y + size * (0.95 + i as f32 * LINE);
        layout(line, size, |face, id, x, k| {
            face.outline_glyph(id, &mut Outline { path: &mut path, x: at.x + x, y, k });
        });
    }
    let Some(path) = path.finish() else { return };
    let ink = paint(color, 255);
    canvas.fill_path(&path, &ink, FillRule::Winding, Transform::identity(), None);
    // La fuente incluida es fina: un contorno le da cuerpo.
    let width = size * if bold { 0.085 } else { 0.025 };
    let stroke = Stroke { width, line_join: LineJoin::Round, ..Stroke::default() };
    canvas.stroke_path(&path, &ink, &stroke, Transform::identity(), None);
}

/// Blanco o negro, lo que se lea mejor encima del color.
fn contrast(c: [u8; 3]) -> [u8; 3] {
    let luma = 0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32;
    if luma > 150.0 { [20, 20, 24] } else { [255, 255, 255] }
}

fn round_rect(r: Rect, radius: f32) -> Option<tiny_skia::Path> {
    let (l, t, rt, b) = (r.left(), r.top(), r.right(), r.bottom());
    let q = radius.min(r.width() / 2.0).min(r.height() / 2.0);
    let mut path = PathBuilder::new();
    path.move_to(l + q, t);
    path.line_to(rt - q, t);
    path.quad_to(rt, t, rt, t + q);
    path.line_to(rt, b - q);
    path.quad_to(rt, b, rt - q, b);
    path.line_to(l + q, b);
    path.quad_to(l, b, l, b - q);
    path.line_to(l, t + q);
    path.quad_to(l, t, l + q, t);
    path.close();
    path.finish()
}

pub(crate) fn draw_text(canvas: &mut PixmapMut, at: P, text: &str, style: &Style) {
    let size = style.text_size;
    let mut color = style.color;
    if style.pill {
        let (w, h) = measure(text, style);
        let m = pill_margin(size);
        let back = Rect::from_ltrb(at.x - m, at.y - m * 0.5, at.x + w + m, at.y + h + m * 0.5);
        if let Some(path) = back.and_then(|r| round_rect(r, m)) {
            canvas.fill_path(&path, &paint(style.color, 255), FillRule::Winding, Transform::identity(), None);
        }
        color = contrast(style.color);
    }
    glyphs(canvas, at, text, size, color, style.bold);
}

pub(crate) fn draw_step(canvas: &mut PixmapMut, at: P, n: u32, style: &Style) {
    let r = step_radius(style.width);
    if let Some(circle) = PathBuilder::from_circle(at.x, at.y, r) {
        canvas.fill_path(&circle, &paint(style.color, 255), FillRule::Winding, Transform::identity(), None);
        let ring = Stroke { width: 1.5, ..Stroke::default() };
        canvas.stroke_path(&circle, &paint([255, 255, 255], 255), &ring, Transform::identity(), None);
    }
    let label = n.to_string();
    let size = r * if label.len() > 1 { 1.05 } else { 1.3 };
    let width = layout(&label, size, |_, _, _, _| {});
    let origin = P { x: at.x - width / 2.0, y: at.y - size * 0.61 };
    glyphs(canvas, origin, &label, size, contrast(style.color), true);
}
