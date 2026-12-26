//! Rasterizador por software de las mallas de egui.

use egui::{
    ClippedPrimitive, Color32, Rect, TextureId,
    epaint::{ImageData, Mesh, Primitive, Vertex, textures::TexturesDelta},
};
use std::collections::HashMap;

/// Mapa de píxeles RGBA premultiplicado (mismo orden de bytes que `Color32`).
pub struct Canvas<'a> {
    pub width: usize,
    pub height: usize,
    pub pixels: &'a mut [Color32],
}

impl Canvas<'_> {
    /// Los mismos píxeles, como bytes RGBA.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: `Color32` es `#[repr(C)]` sobre `[u8; 4]`, sin relleno.
        unsafe { std::slice::from_raw_parts_mut(self.pixels.as_mut_ptr().cast(), self.pixels.len() * 4) }
    }
}

struct Texture {
    width: usize,
    height: usize,
    pixels: Vec<Color32>,
}

/// Guarda las texturas de un contexto de egui y pinta sus mallas.
#[derive(Default)]
pub struct Painter {
    textures: HashMap<TextureId, Texture>,
}

impl Painter {
    pub fn paint(&mut self, canvas: &mut Canvas, prims: &[ClippedPrimitive], mut delta: TexturesDelta, scale: f32) {
        for (id, images) in &delta.set {
            for d in images {
                let ImageData::Color(img) = &d.image;
                let [w, h] = img.resolution();
                match d.pos {
                    None => {
                        let tex = Texture { width: w, height: h, pixels: img.pixels().to_vec() };
                        self.textures.insert(*id, tex);
                    }
                    Some([x, y]) => {
                        let Some(tex) = self.textures.get_mut(id) else { continue };
                        for row in 0..h {
                            let at = (y + row) * tex.width + x;
                            tex.pixels[at..at + w].copy_from_slice(&img.pixels()[row * w..(row + 1) * w]);
                        }
                    }
                }
            }
        }
        for prim in prims {
            if let Primitive::Mesh(mesh) = &prim.primitive
                && let Some(tex) = self.textures.get(&mesh.texture_id)
            {
                draw_mesh(canvas, mesh, prim.clip_rect, tex, scale);
            }
        }
        for id in &delta.free {
            self.textures.remove(id);
        }
        // epaint exige marcarlo como aplicado antes de soltarlo.
        delta.clear();
    }
}

/// Límites de recorte en píxeles: `[x0, y0, x1, y1)`.
type Clip = [i32; 4];

fn draw_mesh(canvas: &mut Canvas, mesh: &Mesh, clip: Rect, tex: &Texture, scale: f32) {
    let px = |v: f32, max: usize| ((v * scale).round() as i32).clamp(0, max as i32);
    let clip = [
        px(clip.min.x, canvas.width),
        px(clip.min.y, canvas.height),
        px(clip.max.x, canvas.width),
        px(clip.max.y, canvas.height),
    ];
    if clip[0] >= clip[2] || clip[1] >= clip[3] {
        return;
    }
    // La fuente se pinta a escala 1:1; el resto de texturas se interpolan.
    let smooth = mesh.texture_id != TextureId::default();
    for tri in mesh.indices.chunks_exact(3) {
        let v = [0, 1, 2].map(|i| {
            let mut v = mesh.vertices[tri[i] as usize];
            v.pos.x *= scale;
            v.pos.y *= scale;
            v
        });
        draw_triangle(canvas, &v, clip, tex, smooth);
    }
}

#[inline]
fn blend(dst: &mut Color32, src: Color32) {
    match src.a() {
        255 => *dst = src,
        0 if src == Color32::TRANSPARENT => {}
        a => {
            let k = 255 - a as u32;
            let mix = |s: u8, d: u8| (s as u32 + (d as u32 * k + 127) / 255).min(255) as u8;
            *dst = Color32::from_rgba_premultiplied(
                mix(src.r(), dst.r()),
                mix(src.g(), dst.g()),
                mix(src.b(), dst.b()),
                mix(a, dst.a()),
            );
        }
    }
}

fn draw_triangle(canvas: &mut Canvas, v: &[Vertex; 3], clip: Clip, tex: &Texture, smooth: bool) {
    let [a, b, c] = [v[0].pos, v[1].pos, v[2].pos];
    let area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
    if area == 0.0 || !area.is_finite() {
        return;
    }
    let ymin = a.y.min(b.y).min(c.y);
    let ymax = a.y.max(b.y).max(c.y);
    // Un píxel pertenece al triángulo si su centro cae en [inicio, fin).
    let y0 = ((ymin - 0.5).ceil() as i32).max(clip[1]);
    let y1 = ((ymax - 0.5).ceil() as i32).min(clip[3]);
    if y0 >= y1 {
        return;
    }

    let uniform = v[0].color == v[1].color && v[1].color == v[2].color;
    // Los rellenos y los bordes suavizados apuntan siempre al mismo punto.
    let texel = (v[0].uv == v[1].uv && v[1].uv == v[2].uv).then(|| sample(tex, v[0].uv.x, v[0].uv.y, false));
    let flat_color = texel.filter(|_| uniform).map(|t| tint(t, v[0].color));

    // Atributos como planos f(x, y) = base + dx·x + dy·y.
    let plane = |f: [f32; 3]| {
        let (d1, d2) = (f[1] - f[0], f[2] - f[0]);
        let dx = (d1 * (c.y - a.y) - d2 * (b.y - a.y)) / area;
        let dy = (d2 * (b.x - a.x) - d1 * (c.x - a.x)) / area;
        (f[0] - dx * a.x - dy * a.y, dx, dy)
    };
    let ch = |i: usize| plane([0, 1, 2].map(|k| v[k].color.to_array()[i] as f32));
    let attrs = [
        plane([v[0].uv.x, v[1].uv.x, v[2].uv.x]),
        plane([v[0].uv.y, v[1].uv.y, v[2].uv.y]),
        ch(0),
        ch(1),
        ch(2),
        ch(3),
    ];

    for y in y0..y1 {
        let cy = y as f32 + 0.5;
        let (mut xl, mut xr) = (f32::INFINITY, f32::NEG_INFINITY);
        for (p, q) in [(a, b), (b, c), (c, a)] {
            // Orden fijo de los extremos: dos triángulos que comparten arista
            // obtienen exactamente el mismo corte y no dejan huecos.
            let (p, q) = if (p.y, p.x) <= (q.y, q.x) { (p, q) } else { (q, p) };
            if p.y <= cy && cy < q.y {
                let x = p.x + (cy - p.y) * (q.x - p.x) / (q.y - p.y);
                xl = xl.min(x);
                xr = xr.max(x);
            }
        }
        if xl >= xr {
            continue;
        }
        let x0 = ((xl - 0.5).ceil() as i32).max(clip[0]);
        let x1 = ((xr - 0.5).ceil() as i32).min(clip[2]);
        if x0 >= x1 {
            continue;
        }
        let row = y as usize * canvas.width;
        let span = &mut canvas.pixels[row + x0 as usize..row + x1 as usize];
        if let Some(color) = flat_color {
            if color.a() == 255 {
                span.fill(color);
            } else if color != Color32::TRANSPARENT {
                span.iter_mut().for_each(|d| blend(d, color));
            }
            continue;
        }
        let cx = x0 as f32 + 0.5;
        let mut val = attrs.map(|(base, dx, dy)| base + dx * cx + dy * cy);
        for d in span {
            let color = if uniform {
                v[0].color
            } else {
                Color32::from_rgba_premultiplied(val[2] as u8, val[3] as u8, val[4] as u8, val[5] as u8)
            };
            blend(d, tint(texel.unwrap_or_else(|| sample(tex, val[0], val[1], smooth)), color));
            for (value, (_, dx, _)) in val.iter_mut().zip(&attrs) {
                *value += dx;
            }
        }
    }
}

#[inline]
fn tint(t: Color32, c: Color32) -> Color32 {
    if t == Color32::WHITE {
        return c;
    }
    let m = |a: u8, b: u8| ((a as u32 * b as u32 + 127) / 255) as u8;
    Color32::from_rgba_premultiplied(m(t.r(), c.r()), m(t.g(), c.g()), m(t.b(), c.b()), m(t.a(), c.a()))
}

#[inline]
fn sample(tex: &Texture, u: f32, v: f32, smooth: bool) -> Color32 {
    let at = |x: i32, y: i32| {
        let x = x.clamp(0, tex.width as i32 - 1) as usize;
        let y = y.clamp(0, tex.height as i32 - 1) as usize;
        tex.pixels[y * tex.width + x]
    };
    let (x, y) = (u * tex.width as f32, v * tex.height as f32);
    if !smooth {
        return at(x as i32, y as i32);
    }
    // Coma fija con 8 bits de fracción: por debajo no se aprecia.
    let (x, y) = (((x - 0.5) * 256.0).floor() as i32, ((y - 0.5) * 256.0).floor() as i32);
    let (fx, fy) = ((x & 255) as u32, (y & 255) as u32);
    let (x, y) = (x >> 8, y >> 8);
    let top = lerp(at(x, y), at(x + 1, y), fx);
    let bottom = lerp(at(x, y + 1), at(x + 1, y + 1), fx);
    lerp(top, bottom, fy)
}

/// Mezcla los cuatro canales, de dos en dos. `t` va de 0 a 255 (sobre 256).
#[inline]
fn lerp(a: Color32, b: Color32, t: u32) -> Color32 {
    const MASK: u32 = 0x00ff_00ff;
    const HALF: u32 = 0x0080_0080;
    let (a, b) = (u32::from_le_bytes(a.to_array()), u32::from_le_bytes(b.to_array()));
    let even = ((a & MASK) * (256 - t) + (b & MASK) * t + HALF) >> 8 & MASK;
    let odd = (a >> 8 & MASK) * (256 - t) + (b >> 8 & MASK) * t + HALF & !MASK;
    let [r, g, b, a] = (even | odd).to_le_bytes();
    Color32::from_rgba_premultiplied(r, g, b, a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{epaint::ColorImage, epaint::ImageDelta, pos2};

    fn paint_mesh(mesh: Mesh, size: usize) -> Vec<Color32> {
        let mut pixels = vec![Color32::BLACK; size * size];
        let mut painter = Painter::default();
        let mut delta = TexturesDelta::default();
        delta.push(
            TextureId::default(),
            ImageDelta::full(ColorImage::filled([1, 1], Color32::WHITE), Default::default()),
        );
        let prim = ClippedPrimitive { clip_rect: Rect::EVERYTHING, primitive: Primitive::Mesh(mesh) };
        painter.paint(&mut Canvas { width: size, height: size, pixels: &mut pixels }, &[prim], delta, 1.0);
        pixels
    }

    #[test]
    fn la_mezcla_no_desborda_ni_cruza_canales() {
        let (a, b) = (Color32::from_rgba_premultiplied(255, 0, 255, 255), Color32::from_rgba_premultiplied(255, 200, 0, 255));
        assert_eq!((lerp(a, b, 0), lerp(a, a, 255)), (a, a));
        assert_eq!(lerp(a, b, 128).to_array(), [255, 100, 128, 255]);
    }

    #[test]
    fn un_rectangulo_translucido_no_pinta_dos_veces_la_diagonal() {
        let mut mesh = Mesh::default();
        let color = Color32::from_rgba_premultiplied(100, 0, 0, 128);
        mesh.add_colored_rect(Rect::from_min_max(pos2(2.0, 2.0), pos2(14.0, 11.0)), color);
        let px = paint_mesh(mesh, 16);
        for y in 0..16 {
            for x in 0..16 {
                let inside = (2..14).contains(&x) && (2..11).contains(&y);
                let expected = if inside { 100 } else { 0 };
                assert_eq!(px[y * 16 + x].r(), expected, "({x},{y})");
            }
        }
    }
}
