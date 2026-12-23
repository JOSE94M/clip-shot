use crate::{Kind, P, Shape, text};
use tiny_skia::{
    BlendMode, Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, PixmapMut, PremultipliedColorU8, Rect,
    Stroke, Transform,
};

pub(crate) fn marker_width(w: f32) -> f32 {
    w * 4.0 + 6.0
}

pub(crate) fn arrow_head(w: f32) -> f32 {
    w * 3.0 + 8.0
}

pub(crate) fn paint(color: [u8; 3], alpha: u8) -> Paint<'static> {
    let mut paint = Paint { anti_alias: true, ..Paint::default() };
    paint.set_color(Color::from_rgba8(color[0], color[1], color[2], alpha));
    paint
}

fn stroke(width: f32) -> Stroke {
    Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() }
}

/// Curva suave que pasa por los puntos medios del trazo.
fn smooth(points: &[P]) -> Option<Path> {
    let mut b = PathBuilder::new();
    let first = points.first()?;
    b.move_to(first.x, first.y);
    if let [only] = points {
        // Un punto suelto: un trazo mínimo con extremos redondos.
        b.line_to(only.x + 0.01, only.y);
    }
    for w in points.windows(2).skip(1) {
        b.quad_to(w[0].x, w[0].y, (w[0].x + w[1].x) / 2.0, (w[0].y + w[1].y) / 2.0);
    }
    if points.len() > 1 {
        let last = points[points.len() - 1];
        b.line_to(last.x, last.y);
    }
    b.finish()
}

fn rect(a: P, b: P) -> Option<Rect> {
    Rect::from_ltrb(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
}

/// Dibuja una figura encima de lo que ya hay en el lienzo.
pub fn draw(canvas: &mut PixmapMut, shape: &Shape) {
    let s = &shape.style;
    let ink = paint(s.color, 255);
    let id = Transform::identity();
    let mut outline = |path: Option<Path>, width: f32, paint: &Paint| {
        if let Some(path) = path {
            canvas.stroke_path(&path, paint, &stroke(width), id, None);
        }
    };
    match &shape.kind {
        Kind::Pen(v) => outline(smooth(v), s.width, &ink),
        Kind::Marker(v) => {
            // Multiplicar tiñe el fondo sin tapar el texto que haya debajo.
            let mut paint = paint(s.color, 130);
            paint.blend_mode = BlendMode::Multiply;
            outline(smooth(v), marker_width(s.width), &paint);
        }
        Kind::Line(a, b) => {
            let mut path = PathBuilder::new();
            path.move_to(a.x, a.y);
            path.line_to(b.x, b.y);
            outline(path.finish(), s.width, &ink);
        }
        Kind::Arrow(a, b) => {
            let len = a.dist(*b);
            if len < 1.0 {
                return;
            }
            let head = arrow_head(s.width).min(len);
            let (ux, uy) = ((b.x - a.x) / len, (b.y - a.y) / len);
            let (bx, by) = (b.x - ux * head, b.y - uy * head);
            let half = head * 0.5;
            // El asta acaba dentro de la punta para no asomar por delante.
            let mut shaft = PathBuilder::new();
            shaft.move_to(a.x, a.y);
            shaft.line_to(b.x - ux * head * 0.8, b.y - uy * head * 0.8);
            outline(shaft.finish(), s.width, &ink);
            let mut tip = PathBuilder::new();
            tip.move_to(b.x, b.y);
            tip.line_to(bx - uy * half, by + ux * half);
            tip.line_to(bx + uy * half, by - ux * half);
            tip.close();
            if let Some(tip) = tip.finish() {
                canvas.fill_path(&tip, &ink, FillRule::Winding, id, None);
            }
        }
        Kind::Rect(a, b) | Kind::Ellipse(a, b) => {
            let Some(r) = rect(*a, *b) else { return };
            let path = if matches!(shape.kind, Kind::Rect(..)) {
                Some(PathBuilder::from_rect(r))
            } else {
                PathBuilder::from_oval(r)
            };
            let Some(path) = path else { return };
            if s.filled {
                canvas.fill_path(&path, &ink, FillRule::Winding, id, None);
            } else {
                canvas.stroke_path(&path, &ink, &stroke(s.width), id, None);
            }
        }
        Kind::Text(at, t) => text::draw_text(canvas, *at, t, s),
        Kind::Step(at, n) => text::draw_step(canvas, *at, *n, s),
        Kind::Pixelate(a, b, seed) => pixelate(canvas, *a, *b, *seed),
    }
}

/// Oculta una zona: promedia bloques grandes y los cambia de sitio. Sin la
/// segunda parte, el texto pixelado puede reconstruirse por comparación.
fn pixelate(canvas: &mut PixmapMut, a: P, b: P, seed: u32) {
    let (w, h) = (canvas.width() as i32, canvas.height() as i32);
    let x0 = (a.x.min(b.x).floor() as i32).clamp(0, w);
    let y0 = (a.y.min(b.y).floor() as i32).clamp(0, h);
    let x1 = (a.x.max(b.x).ceil() as i32).clamp(0, w);
    let y1 = (a.y.max(b.y).ceil() as i32).clamp(0, h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let block = ((y1 - y0).min(x1 - x0) / 5).clamp(10, 28);
    let cells: Vec<[i32; 4]> = (y0..y1)
        .step_by(block as usize)
        .flat_map(|y| (x0..x1).step_by(block as usize).map(move |x| (x, y)))
        .map(|(x, y)| [x, y, (x + block).min(x1), (y + block).min(y1)])
        .collect();
    let pixels = canvas.pixels_mut();
    let index = |x: i32, y: i32| (y * w + x) as usize;
    let mut colors: Vec<PremultipliedColorU8> = cells
        .iter()
        .map(|c| {
            let mut sum = [0u32; 3];
            for y in c[1]..c[3] {
                for q in &pixels[index(c[0], y)..index(c[2] - 1, y) + 1] {
                    sum[0] += q.red() as u32;
                    sum[1] += q.green() as u32;
                    sum[2] += q.blue() as u32;
                }
            }
            let n = ((c[2] - c[0]) * (c[3] - c[1])) as u32;
            let [r, g, b] = sum.map(|v| (v / n) as u8);
            PremultipliedColorU8::from_rgba(r, g, b, 255).unwrap_or(PremultipliedColorU8::TRANSPARENT)
        })
        .collect();
    // Fisher-Yates con xorshift: la misma semilla da siempre el mismo dibujo.
    let mut state = seed.wrapping_mul(0x9E37_79B9) | 1;
    for i in (1..colors.len()).rev() {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        colors.swap(i, state as usize % (i + 1));
    }
    for (c, color) in cells.iter().zip(colors) {
        for y in c[1]..c[3] {
            pixels[index(c[0], y)..index(c[2] - 1, y) + 1].fill(color);
        }
    }
}
