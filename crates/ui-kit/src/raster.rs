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
        bytemuck::cast_slice_mut(self.pixels)
    }
}

struct Texture {
    width: usize,
    height: usize,
    pixels: Vec<Color32>,
    opaque: bool,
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
                        let pixels = img.pixels().to_vec();
                        let opaque = pixels.iter().all(|p| p.a() == 255);
                        let tex = Texture { width: w, height: h, pixels, opaque };
                        self.textures.insert(*id, tex);
                    }
                    Some([x, y]) => {
                        let Some(tex) = self.textures.get_mut(id) else { continue };
                        tex.opaque = false;
                        for row in 0..h {
                            let at = (y + row) * tex.width + x;
                            tex.pixels[at..at + w].copy_from_slice(&img.pixels()[row * w..(row + 1) * w]);
                        }
                    }
                }
            }
        }
        // Una ventana grande se pinta por franjas, cada una en su hilo.
        let bands = if canvas.pixels.len() >= BIG { BANDS } else { 1 };
        let rows = canvas.height.div_ceil(bands).max(1);
        let textures = &self.textures;
        std::thread::scope(|s| {
            let size = (canvas.width, canvas.height);
            let mut parts = canvas.pixels.chunks_mut((rows * canvas.width).max(1)).enumerate().map(|(i, pixels)| {
                let mut band = Band { size, top: i * rows, bottom: (i * rows + rows).min(size.1), pixels };
                move || {
                    for prim in prims {
                        if let Primitive::Mesh(mesh) = &prim.primitive
                            && let Some(tex) = textures.get(&mesh.texture_id)
                        {
                            draw_mesh(&mut band, mesh, prim.clip_rect, tex, scale);
                        }
                    }
                }
            });
            let first = parts.next();
            parts.for_each(|paint| drop(s.spawn(paint)));
            if let Some(mut paint) = first {
                paint();
            }
        });
        for id in &delta.free {
            self.textures.remove(id);
        }
        // epaint exige marcarlo como aplicado antes de soltarlo.
        delta.clear();
    }
}

/// Píxeles a partir de los que compensa repartir (algo menos que 1280×880).
const BIG: usize = 1_000_000;
const BANDS: usize = 4;

/// Filas `top..bottom` de un lienzo de `size`.
struct Band<'a> {
    size: (usize, usize),
    top: usize,
    bottom: usize,
    pixels: &'a mut [Color32],
}

/// Límites de recorte en píxeles: `[x0, y0, x1, y1)`.
type Clip = [i32; 4];

fn draw_mesh(band: &mut Band, mesh: &Mesh, clip: Rect, tex: &Texture, scale: f32) {
    let px = |v: f32, max: usize| ((v * scale).round() as i32).clamp(0, max as i32);
    let clip = [
        px(clip.min.x, band.size.0),
        px(clip.min.y, band.size.1).max(band.top as i32),
        px(clip.max.x, band.size.0),
        px(clip.max.y, band.size.1).min(band.bottom as i32),
    ];
    if clip[0] >= clip[2] || clip[1] >= clip[3] {
        return;
    }
    // La fuente se pinta a escala 1:1; el resto de texturas se interpolan.
    let smooth = mesh.texture_id != TextureId::default();
    let (top, bottom) = (clip[1] as f32, clip[3] as f32);
    let mut tris = mesh.indices.as_chunks::<3>().0;
    while let [tri, rest @ ..] = tris {
        tris = rest;
        // Cada franja recorre todos los triángulos: los de otras se descartan ya.
        let ys = tri.map(|i| mesh.vertices[i as usize].pos.y * scale);
        if ys.iter().all(|y| *y <= top) || ys.iter().all(|y| *y >= bottom) {
            continue;
        }
        let scaled = |i: u32| {
            let mut v = mesh.vertices[i as usize];
            v.pos.x *= scale;
            v.pos.y *= scale;
            v
        };
        let v = tri.map(scaled);
        // Una letra o un fondo son dos triángulos seguidos que hacen un rectángulo.
        if let [[a, b, c], ..] = rest
            && !smooth
            && [*a, *b] == [tri[2], tri[1]]
            && draw_rect(band, &[v[0], v[1], v[2], scaled(*c)], clip, tex)
        {
            tris = &rest[1..];
            continue;
        }
        draw_triangle(band, &v, clip, tex, smooth);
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

/// El menor entero que no baja de `v`. El de la biblioteca es una llamada, y se
/// necesita varias veces por fila.
#[inline]
fn ceil(v: f32) -> i32 {
    let whole = v as i32;
    whole + i32::from((whole as f32) < v)
}

/// De una vez, si es un rectángulo recto, de un solo color y con la imagen, si
/// la hay, a tamaño real. Devuelve si lo ha pintado.
fn draw_rect(band: &mut Band, [a, b, c, d]: &[Vertex; 4], clip: Clip, tex: &Texture) -> bool {
    let straight = |a: egui::Pos2, b: egui::Pos2, c: egui::Pos2, d: egui::Pos2| {
        a.y == b.y && c.y == d.y && a.x == c.x && b.x == d.x && a.x <= b.x && a.y <= c.y
    };
    if !(straight(a.pos, b.pos, c.pos, d.pos) && straight(a.uv, b.uv, c.uv, d.uv))
        || [b.color, c.color, d.color] != [a.color; 3]
    {
        return false;
    }
    let (x0, x1) = (ceil(a.pos.x - 0.5).max(clip[0]), ceil(b.pos.x - 0.5).min(clip[2]));
    let (y0, y1) = (ceil(a.pos.y - 0.5).max(clip[1]), ceil(c.pos.y - 0.5).min(clip[3]));
    if x0 >= x1 || y0 >= y1 {
        return true;
    }
    let len = (x1 - x0) as usize;
    let rows = (y0 as usize - band.top..y1 as usize - band.top).map(|y| y * band.size.0 + x0 as usize);
    if a.uv == d.uv {
        let color = tint(sample(tex, a.uv.x, a.uv.y, false), a.color);
        for at in rows {
            let span = &mut band.pixels[at..at + len];
            match color.a() {
                255 => span.fill(color),
                _ if color == Color32::TRANSPARENT => {}
                _ => span.iter_mut().for_each(|d| blend(d, color)),
            }
        }
        return true;
    }
    // Dónde cae el centro del primer píxel, si a cada uno le toca el siguiente.
    let first = |from: i32, count: usize, (p, q): (f32, f32), (s, t): (f32, f32), size: usize| {
        let at = |i: i32| (s + (i as f32 + 0.5 - p) * (t - s) / (q - p)) * size as f32;
        let (start, end) = (at(from), at(from + count as i32 - 1));
        let fits = start >= 0.0 && end >= 0.0 && end as usize == start as usize + count - 1 && (end as usize) < size;
        fits.then_some(start as usize)
    };
    let col = first(x0, len, (a.pos.x, b.pos.x), (a.uv.x, b.uv.x), tex.width);
    let row = first(y0, (y1 - y0) as usize, (a.pos.y, c.pos.y), (a.uv.y, c.uv.y), tex.height);
    let (Some(col), Some(row)) = (col, row) else { return false };
    for (at, row) in rows.zip(row..) {
        let texels = &tex.pixels[row * tex.width + col..][..len];
        for (d, t) in band.pixels[at..at + len].iter_mut().zip(texels) {
            if *t != Color32::TRANSPARENT {
                blend(d, tint(*t, a.color));
            }
        }
    }
    true
}

fn draw_triangle(band: &mut Band, v: &[Vertex; 3], clip: Clip, tex: &Texture, smooth: bool) {
    let [a, b, c] = [v[0].pos, v[1].pos, v[2].pos];
    let area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
    if area == 0.0 || !area.is_finite() {
        return;
    }
    let ymin = a.y.min(b.y).min(c.y);
    let ymax = a.y.max(b.y).max(c.y);
    // Un píxel pertenece al triángulo si su centro cae en [inicio, fin).
    let y0 = ceil(ymin - 0.5).max(clip[1]);
    let y1 = ceil(ymax - 0.5).min(clip[3]);
    if y0 >= y1 {
        return;
    }

    let uniform = v[0].color == v[1].color && v[1].color == v[2].color;
    // Los rellenos y los bordes suavizados apuntan siempre al mismo punto.
    let texel = (v[0].uv == v[1].uv && v[1].uv == v[2].uv).then(|| sample(tex, v[0].uv.x, v[0].uv.y, false));
    let flat_color = texel.filter(|_| uniform).map(|t| tint(t, v[0].color));

    // Atributos como planos f(x, y) = base + dx·x + dy·y. Casi siempre el color
    // o la textura son iguales en los tres vértices, y no hay nada que calcular.
    let inverse = 1.0 / area;
    let plane = |f: [f32; 3]| {
        let (d1, d2) = (f[1] - f[0], f[2] - f[0]);
        if d1 == 0.0 && d2 == 0.0 {
            return (f[0], 0.0, 0.0);
        }
        let dx = (d1 * (c.y - a.y) - d2 * (b.y - a.y)) * inverse;
        let dy = (d2 * (b.x - a.x) - d1 * (c.x - a.x)) * inverse;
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
        let x0 = ceil(xl - 0.5).max(clip[0]);
        let x1 = ceil(xr - 0.5).min(clip[2]);
        if x0 >= x1 {
            continue;
        }
        let row = (y as usize - band.top) * band.size.0;
        let span = &mut band.pixels[row + x0 as usize..row + x1 as usize];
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
        if smooth && uniform && v[0].color == Color32::WHITE && tex.opaque && texel.is_none() {
            let [(_, du, _), (_, dv, _)] = [attrs[0], attrs[1]];
            if let Some(row) = exact_row(tex, [val[0], val[1]], [du, dv], span.len()) {
                span.copy_from_slice(row);
                continue;
            }
        }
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

/// Los píxeles de la imagen que caen justo en este tramo, si se pinta a tamaño
/// real: copiarlos cuesta mucho menos que interpolarlos uno a uno.
fn exact_row(tex: &Texture, uv: [f32; 2], step: [f32; 2], len: usize) -> Option<&[Color32]> {
    let (w, h) = (tex.width as f32, tex.height as f32);
    let (x, y) = (uv[0] * w - 0.5, uv[1] * h - 0.5);
    let last = (len - 1) as f32;
    let (x_end, y_end) = (x + step[0] * w * last, y + step[1] * h * last);
    let (col, row) = (ceil(x - 0.5) as f32, ceil(y - 0.5) as f32);
    // Una décima de píxel de error no se ve.
    let near = |a: f32, b: f32| (a - b).abs() < 0.1;
    if !(near(x, col) && near(x_end, col + last) && near(y, row) && near(y_end, row)) || col < 0.0 || row < 0.0 {
        return None;
    }
    let (col, row) = (col as usize, row as usize);
    if col + len > tex.width || row >= tex.height {
        return None;
    }
    Some(&tex.pixels[row * tex.width + col..][..len])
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
    let odd = ((a >> 8 & MASK) * (256 - t) + (b >> 8 & MASK) * t + HALF) & !MASK;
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
    fn por_franjas_sale_lo_mismo_que_de_una_vez() {
        let mut mesh = Mesh::default();
        for i in 0..40 {
            let (x, y) = (i as f32 * 37.3, i as f32 * 21.7);
            let color = Color32::from_rgba_premultiplied(90, i as u8 * 3, 40, 160);
            mesh.add_colored_rect(Rect::from_min_max(pos2(x, y), pos2(x + 300.5, y + 260.2)), color);
        }
        let texture = Texture { width: 1, height: 1, pixels: vec![Color32::WHITE], opaque: true };
        let size = 1024;
        let mut whole = vec![Color32::BLACK; size * size];
        let mut band = Band { size: (size, size), top: 0, bottom: size, pixels: &mut whole };
        draw_mesh(&mut band, &mesh, Rect::EVERYTHING, &texture, 1.0);
        assert!(size * size >= BIG);
        assert!(paint_mesh(mesh, size) == whole);
    }

    #[test]
    fn un_rectangulo_sale_igual_que_sus_dos_triangulos() {
        let texel = |i: usize| Color32::from_white_alpha([0, 60, 200, 255][i % 4]);
        let letters = Texture { width: 32, height: 32, pixels: (0..32 * 32).map(|i| texel(i * 7 / 3)).collect(), opaque: false };
        let uv = |x: f32, y: f32| pos2(x / 32.0, y / 32.0);
        let (ink, glass) = (Color32::from_rgb(220, 200, 90), Color32::from_rgba_premultiplied(40, 10, 60, 90));
        // Una letra en su sitio, otra movida medio píxel, un fondo, uno que se
        // sale, una imagen estirada, otra del revés y uno sin ancho.
        let cases = [
            ([4.0, 5.0, 13.0, 19.0], [2.0, 3.0, 11.0, 17.0], ink),
            ([20.4, 5.6, 29.4, 19.6], [2.0, 3.0, 11.0, 17.0], glass),
            ([2.0, 30.0, 50.5, 41.2], [0.0; 4], glass),
            ([-8.0, 50.0, 12.0, 90.0], [4.0, 4.0, 24.0, 44.0], ink),
            ([32.0, 2.0, 60.0, 28.0], [1.0, 1.0, 9.0, 9.0], ink),
            ([32.0, 44.0, 41.0, 58.0], [11.0, 3.0, 2.0, 17.0], ink),
            ([50.0, 44.0, 50.0, 58.0], [2.0, 3.0, 11.0, 17.0], ink),
        ];
        for scale in [1.0, 1.25] {
            let draw = |loose: bool| {
                let mut mesh = Mesh::default();
                for (at, from, color) in cases {
                    let rect = Rect::from_min_max(pos2(at[0], at[1]), pos2(at[2], at[3]));
                    mesh.add_rect_with_uv(rect, Rect::from_min_max(uv(from[0], from[1]), uv(from[2], from[3])), color);
                }
                if loose {
                    // Primero una mitad de todos y luego la otra: van sueltos.
                    let tris = mesh.indices.as_chunks::<3>().0;
                    mesh.indices = [0, 1].iter().flat_map(|half| tris.iter().skip(*half).step_by(2)).flatten().copied().collect();
                }
                let mut pixels = vec![Color32::from_rgb(20, 30, 40); 64 * 64];
                for (i, part) in pixels.chunks_mut(64 * 20).enumerate() {
                    let mut band = Band { size: (64, 64), top: i * 20, bottom: (i * 20 + 20).min(64), pixels: part };
                    draw_mesh(&mut band, &mesh, Rect::from_min_max(pos2(0.0, 0.0), pos2(58.0, 64.0)), &letters, scale);
                }
                pixels
            };
            let (whole, loose) = (draw(false), draw(true));
            let wrong = (0..whole.len()).find(|i| whole[*i] != loose[*i]);
            assert_eq!(wrong.map(|i| (i % 64, i / 64, whole[i], loose[i])), None, "{scale}");
        }
    }

    #[test]
    fn a_tamano_real_la_imagen_sale_identica() {
        let color = |x: usize, y: usize| Color32::from_rgb(x as u8 * 9, y as u8 * 11, 77);
        let image: Vec<_> = (0..20 * 15).map(|i| color(i % 20, i / 20)).collect();
        let id = TextureId::User(1);
        let mut delta = TexturesDelta::default();
        delta.push(id, ImageDelta::full(ColorImage::new([20, 15], image), Default::default()));
        let mut mesh = Mesh::with_texture(id);
        mesh.add_rect_with_uv(
            Rect::from_min_size(pos2(6.0, 4.0), egui::vec2(20.0, 15.0)),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        let mut pixels = vec![Color32::BLACK; 32 * 32];
        let prim = ClippedPrimitive { clip_rect: Rect::EVERYTHING, primitive: Primitive::Mesh(mesh) };
        Painter::default().paint(&mut Canvas { width: 32, height: 32, pixels: &mut pixels }, &[prim], delta, 1.0);
        for (i, got) in pixels.iter().enumerate() {
            let (x, y) = (i % 32, i / 32);
            let inside = (6..26).contains(&x) && (4..19).contains(&y);
            assert_eq!(*got, if inside { color(x - 6, y - 4) } else { Color32::BLACK }, "({x},{y})");
        }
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
