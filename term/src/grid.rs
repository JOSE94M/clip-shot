//! El texto de la terminal, pintado directamente en los píxeles. Solo se
//! repintan las líneas que han cambiado.

use crate::{
    orders::{Orders, label},
    session::Listener,
};
use ab_glyph::{Font, FontRef, FontVec, Glyph, GlyphId, GlyphImageFormat, OutlinedGlyph, PxScale, ScaleFont, point};
use alacritty_terminal::{
    grid::Dimensions,
    index::{Direction, Line, Point},
    term::{
        Term,
        cell::Flags,
        color::Colors,
        search::{RegexIter, RegexSearch},
    },
    vte::ansi::{Color, CursorShape, NamedColor, Rgb},
};
use std::{
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    path::PathBuf,
    process::Command,
};
use ui_kit::{Canvas, PxRect, egui::Color32, palette};

/// Los dieciséis colores que eligen los programas: normales y vivos.
pub type Scheme = [[u8; 3]; 16];
pub const SCHEMES: [(&str, Scheme); 2] = [
    (
        "Suaves",
        [
            [0x3a, 0x39, 0x42], [0xf0, 0x85, 0x7d], [0xa9, 0xc0, 0x8f], [0xf0, 0xc6, 0x74],
            [0xa9, 0x9b, 0xee], [0xf2, 0x9b, 0xb8], [0xb4, 0xba, 0xd8], [0xc9, 0xc8, 0xce],
            [0x85, 0x83, 0x90], [0xff, 0x9d, 0x8f], [0xc2, 0xd6, 0xaa], [0xff, 0xda, 0x96],
            [0xbf, 0xb2, 0xf0], [0xff, 0xb8, 0xce], [0xcd, 0xd2, 0xea], [0xf3, 0xf1, 0xf9],
        ],
    ),
    (
        "Clásicos",
        [
            [0x2e, 0x34, 0x36], [0xe0, 0x4b, 0x4b], [0x6f, 0xb8, 0x3a], [0xd3, 0xb0, 0x1c],
            [0x5c, 0x8f, 0xdd], [0xb0, 0x7c, 0xc4], [0x2f, 0xb0, 0xb4], [0xd3, 0xd7, 0xcf],
            [0x7a, 0x7d, 0x78], [0xff, 0x6b, 0x6b], [0x9a, 0xe8, 0x4a], [0xfc, 0xe9, 0x4f],
            [0x86, 0xb3, 0xf5], [0xd8, 0xa0, 0xe0], [0x5a, 0xe6, 0xe6], [0xf3, 0xf3, 0xf0],
        ],
    ),
];

/// Aire alrededor del texto, en puntos.
pub const PAD: f32 = 10.0;
const SELECTED: Color32 = Color32::from_rgb(0x52, 0x42, 0x7e);
const FOUND: Color32 = Color32::from_rgb(0x5c, 0x47, 0x1c);
pub const WORKING: Color32 = Color32::from_rgb(0xf0, 0xc6, 0x74);
const FAILED: Color32 = Color32::from_rgb(0xff, 0x9d, 0x8f);
/// Letras que se dejan libres junto al tiempo, para los botones.
const BUTTONS: usize = 9;

/// Cuánto tapa la letra cada píxel, y dónde empieza dentro de la celda.
#[derive(Default)]
struct Shape {
    x: i32,
    y: i32,
    width: usize,
    cover: Vec<u8>,
    /// En lugar de lo anterior, si ya trae sus colores.
    image: Vec<Color32>,
}

/// Las letras se buscan miles de veces por imagen, y la tabla normal gasta más en
/// protegerse de claves con mala intención que en buscar.
#[derive(Default)]
struct Mix(u64);

impl Hasher for Mix {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|b| self.write_u8(*b));
    }
    fn write_u8(&mut self, v: u8) {
        self.write_u32(v as u32);
    }
    fn write_u32(&mut self, v: u32) {
        self.0 = (self.0.rotate_left(5) ^ v as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

/// En el estilo de una celda: un emoji en color, que ocupa dos o una.
const WIDE: u8 = 4;
const NARROW: u8 = 8;

pub struct Letters {
    /// Con qué se han hecho: letra, tamaño en puntos y escala.
    pub made: (String, f32, f32),
    pub cell: (usize, usize),
    px: PxScale,
    base: f32,
    /// Normal, negrita, cursiva y las dos, según hacen falta.
    styles: [Option<FontVec>; 4],
    name: String,
    /// Las que se han ido cargando para lo que les falta a esas.
    others: Vec<FontVec>,
    /// Emojis de un trazo, que van incluidos.
    emoji: FontRef<'static>,
    /// Dónde está la de los emojis en color, si la hay, y ella misma mientras
    /// hace falta: ocupa 10 MB.
    pictures: Option<Option<(PathBuf, u32)>>,
    open: Option<FontVec>,
    shapes: HashMap<(char, u8), Shape, BuildHasherDefault<Mix>>,
}

fn locate(pattern: &str) -> Option<(PathBuf, u32)> {
    let out = Command::new("fc-match").args(["-f", "%{file}\n%{index}", "--", pattern]).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let (file, index) = text.split_once('\n')?;
    // Los números altos piden una variante, que aquí no se distingue.
    Some((file.into(), index.parse::<u32>().ok()? & 0xffff))
}

fn read((file, index): &(PathBuf, u32)) -> Option<FontVec> {
    FontVec::try_from_vec_and_index(std::fs::read(file).ok()?, *index).ok()
}

fn load(pattern: &str) -> Option<FontVec> {
    read(&locate(pattern)?)
}

/// Los que se dibujan en color: los anchos y los que lo piden con U+FE0F.
fn pictured(c: char, wide: bool, next: Option<char>) -> u8 {
    match (c, next) {
        (_, Some('\u{fe0e}')) => 0,
        ('\u{2300}'..='\u{2bff}' | '\u{3030}' | '\u{303d}' | '\u{3297}' | '\u{3299}' | '\u{1f000}'..='\u{1faff}', _) if wide => WIDE,
        ('\u{a9}'.., Some('\u{fe0f}')) => NARROW,
        _ => 0,
    }
}

/// La imagen de un emoji, para que quepa en ese sitio.
fn picture(font: &FontVec, c: char, room: (usize, usize)) -> Option<Shape> {
    let image = font.glyph_raster_image2(font.glyph_id(c), u16::MAX)?;
    if !matches!(image.format, GlyphImageFormat::Png) {
        return None;
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(image.data));
    decoder.set_transformations(png::Transformations::ALPHA | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut data = vec![0; reader.output_buffer_size().filter(|size| *size <= 4 << 20)?];
    let info = reader.next_frame(&mut data).ok()?;
    let (w, h) = (info.width as usize, info.height as usize);
    if info.color_type != png::ColorType::Rgba || w == 0 || h == 0 {
        return None;
    }
    let scale = (room.0 as f32 / w as f32).min(room.1 as f32 / h as f32);
    let fit = |v: usize| ((v as f32 * scale).round() as usize).max(1);
    let (width, height) = (fit(w), fit(h));
    // Cada píxel es la media de los que tapa.
    let mut out = Vec::with_capacity(width * height);
    for (x, y) in (0..height).flat_map(|y| (0..width).map(move |x| (x, y))) {
        let (across, down) = (x * w / width..((x + 1) * w).div_ceil(width), y * h / height..((y + 1) * h).div_ceil(height));
        let count = (across.len() * down.len()) as u32;
        let mut sum = [0u32; 4];
        for p in down.flat_map(|y| &data.as_chunks::<4>().0[y * w + across.start..y * w + across.end]) {
            let a = p[3] as u32;
            (0..3).for_each(|i| sum[i] += p[i] as u32 * a);
            sum[3] += a * 255;
        }
        let [r, g, b, a] = sum.map(|v| ((v + count * 127) / (count * 255)) as u8);
        out.push(Color32::from_rgba_premultiplied(r, g, b, a));
    }
    let middle = |room: usize, size: usize| (room.saturating_sub(size) / 2) as i32;
    Some(Shape { x: middle(room.0, width), y: middle(room.1, height), width, cover: vec![], image: out })
}

fn style(name: &str, kind: u8) -> FontVec {
    let style = ["", ":bold", ":italic", ":bold:italic"][kind as usize];
    let included = || FontVec::try_from_vec(epaint_default_fonts::HACK_REGULAR.to_vec()).expect("letra incluida");
    load(&format!("{name}{style}")).unwrap_or_else(included)
}

/// Las letras de ancho fijo que hay instaladas.
pub fn families() -> Vec<String> {
    let out = Command::new("fc-list").args([":spacing=100:lang=es", "family"]).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let mut names: Vec<_> = text.lines().filter_map(|l| l.split(',').next()).map(|n| n.replace('\\', "")).collect();
    names.sort();
    names.dedup();
    names
}

impl Letters {
    pub fn new(family: &str, size: f32, scale: f32) -> Self {
        // Los dos puntos y las comas separan opciones en fontconfig.
        let name: String = family.chars().filter(|c| c.is_alphanumeric() || " _.".contains(*c)).collect();
        let name = if name.is_empty() { "monospace" } else { &name };
        let normal = style(name, 0);
        let px = PxScale::from(size * scale * normal.height_unscaled() / normal.units_per_em().unwrap_or(1000.0));
        let f = normal.as_scaled(px);
        let cell = (f.h_advance(f.glyph_id('M')).round().max(1.0) as usize, (f.height() + f.line_gap()).ceil().max(1.0) as usize);
        let base = (f.ascent() + f.line_gap() / 2.0).round();
        let emoji = FontRef::try_from_slice(epaint_default_fonts::NOTO_EMOJI_REGULAR).expect("letra incluida");
        let (made, name) = ((family.into(), size, scale), name.into());
        let styles = [Some(normal), None, None, None];
        Self { made, name, cell, px, base, styles, others: vec![], emoji, pictures: None, open: None, shapes: Default::default() }
    }

    fn prepare(&mut self, c: char, kind: u8, mark: bool) {
        if c <= ' ' || self.shapes.contains_key(&(c, kind)) {
            return;
        }
        if kind & (WIDE | NARROW) != 0 {
            let place = self.pictures.get_or_insert_with(|| locate("emoji"));
            if self.open.is_none() {
                self.open = place.as_ref().and_then(read);
                // La que no se puede leer no se vuelve a intentar.
                if self.open.is_none() {
                    *place = None;
                }
            }
            let room = (self.cell.0 * if kind & WIDE != 0 { 2 } else { 1 }, self.cell.1);
            if let Some(shape) = self.open.as_ref().and_then(|f| picture(f, c, room)) {
                self.shapes.insert((c, kind), shape);
                return;
            }
        }
        let style_of = kind & 3;
        let has = |f: &FontVec| f.glyph_id(c) != GlyphId(0);
        let font = self.styles[style_of as usize].get_or_insert_with(|| style(&self.name, style_of));
        let mut outline = draw(font, c, self.px, self.base);
        if outline.is_none() && !has(font) {
            if !self.others.iter().any(has)
                && let Some(font) = load(&format!("monospace:charset={:x}", c as u32)).filter(has)
            {
                self.others.push(font);
            }
            let other = self.others.iter().find(|f| has(f));
            // Las de emojis traen dibujos en color, sin contorno: valen las de un trazo.
            outline = other.and_then(|f| draw(f, c, self.px, self.base));
            outline = outline.or_else(|| draw(&self.emoji, c, self.px, self.base));
            // Un cuadro donde falta: en blanco parecería que no hay nada.
            if outline.is_none() && !mark {
                outline = self.styles[0].as_ref().and_then(|f| draw(f, '□', self.px, self.base));
            }
        }
        let shape = outline.map_or_else(Shape::default, |o| {
            let b = o.px_bounds();
            let (width, height) = (b.width() as usize, b.height() as usize);
            let mut cover = vec![0; width * height];
            o.draw(|x, y, v| {
                if let Some(p) = cover.get_mut(y as usize * width + x as usize) {
                    *p = (v.clamp(0.0, 1.0) * 255.0) as u8;
                }
            });
            Shape { x: b.min.x as i32, y: b.min.y as i32, width, cover, image: vec![] }
        });
        self.shapes.insert((c, kind), shape);
    }
}

fn draw(font: &impl Font, c: char, px: PxScale, base: f32) -> Option<OutlinedGlyph> {
    let id = Some(font.glyph_id(c)).filter(|id| *id != GlyphId(0))?;
    let glyph: Glyph = id.with_scale_and_position(px, point(0.0, base));
    font.outline_glyph(glyph)
}

#[derive(Clone, Copy, PartialEq)]
struct Cell {
    c: char,
    /// Un acento suelto que va encima, o `\0`.
    mark: char,
    /// 1 negrita, 2 cursiva, y `WIDE` o `NARROW`.
    style: u8,
    /// 1 subrayado, 2 tachado, 4 cursor en barra, 8 debajo y 16 hueco.
    lines: u8,
    fg: Color32,
    bg: Color32,
}

/// Los píxeles de una fila y lo que hay en ella.
type Row<'a> = (&'a mut [Color32], &'a [Cell]);

/// Una orden a la vista.
#[derive(Clone, PartialEq, Debug)]
pub struct Mark {
    pub number: u32,
    /// Las filas de la orden: más de una si es larga.
    pub rows: std::ops::RangeInclusive<usize>,
    /// La fila con sitio para el tiempo y los botones, y la columna en la que
    /// empieza el tiempo.
    pub room: Option<(usize, usize)>,
}

#[derive(Default)]
pub struct Screen {
    /// Columnas y filas.
    pub size: (usize, usize),
    cells: Vec<Cell>,
    new: Vec<Cell>,
    /// En qué fotograma cambió cada fila, y todas a la vez.
    changed: Vec<u64>,
    reset: u64,
    /// Filas que ocupa la barra de desplazamiento.
    bar: (usize, usize),
    pub marks: Vec<Mark>,
    /// El color de la señal que hay al margen de cada fila.
    side: Vec<Option<Color32>>,
}

/// Cómo se ve: lo que no depende de la terminal.
pub struct Look<'a> {
    pub scheme: &'a Scheme,
    pub focused: bool,
    pub search: Option<&'a mut RegexSearch>,
    pub orders: &'a Orders,
    /// La fila que tiene el puntero.
    pub pointed: Option<usize>,
}

fn color(c: Color, colors: &Colors, scheme: &Scheme) -> Color32 {
    match c {
        Color::Spec(Rgb { r, g, b }) => Color32::from_rgb(r, g, b),
        Color::Named(n) => indexed(n as usize, colors, scheme),
        Color::Indexed(i) => indexed(i as usize, colors, scheme),
    }
}

/// Los programas ponen letra blanca sobre rojo contando con un rojo oscuro: si
/// no se distinguen, la letra pasa a negra o a blanca.
fn readable(fg: Color32, bg: Color32) -> Color32 {
    let light = |c: Color32| (c.r() as i32 * 3 + c.g() as i32 * 6 + c.b() as i32) / 10;
    match light(bg) {
        l if (light(fg) - l).abs() >= 90 => fg,
        l if l > 120 => Color32::from_rgb(0x16, 0x15, 0x1a),
        _ => Color32::WHITE,
    }
}

/// Por su número: los 256 y, detrás, los del fondo, el texto y el cursor.
pub fn indexed(index: usize, colors: &Colors, scheme: &Scheme) -> Color32 {
    let rgb = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
    if let Some(Rgb { r, g, b }) = colors[index] {
        return Color32::from_rgb(r, g, b);
    }
    const DIM: usize = NamedColor::DimBlack as usize;
    const DIM_END: usize = NamedColor::DimWhite as usize;
    match index {
        0..16 => rgb(scheme[index]),
        16..232 => {
            let i = index as u8 - 16;
            rgb([i / 36, i / 6 % 6, i % 6].map(|v| if v == 0 { 0 } else { v * 40 + 55 }))
        }
        232..256 => rgb([(index as u8 - 232) * 10 + 8; 3]),
        DIM..=DIM_END => rgb(scheme[index - DIM].map(|v| v / 3 * 2)),
        _ if index == NamedColor::Background as usize => palette().bg,
        _ if index == NamedColor::Cursor as usize => palette().highlight,
        _ => palette().text,
    }
}

impl Screen {
    /// Coge lo que se ve ahora y apunta en `now` las filas que han cambiado.
    pub fn collect(&mut self, term: &Term<Listener>, look: Look, now: u64) {
        let show = term.renderable_content();
        let p = palette();
        let (columns, rows) = self.size;
        let blank = Cell { c: ' ', mark: '\0', style: 0, lines: 0, fg: p.text, bg: p.bg };
        self.new.clear();
        self.new.resize(columns * rows, blank);
        let offset = show.display_offset;
        let place = |at: Point| {
            let row = usize::try_from(at.line.0 + offset as i32).ok()?;
            (row < rows && at.column.0 < columns).then_some(row * columns + at.column.0)
        };
        self.marks.clear();
        let mut wrapped = vec![false; rows];
        for item in show.display_iter {
            let Some(at) = place(item.point) else { continue };
            if item.point.column.0 + 1 == columns {
                wrapped[at / columns] = item.flags.contains(Flags::WRAPLINE);
            }
            if let Some(number) = item.hyperlink().and_then(|l| look.orders.number(l.uri())) {
                let row = at / columns;
                match self.marks.last_mut() {
                    // Un indicador de varias líneas: vale la última.
                    Some(mark) if mark.number == number => mark.rows = row..=row,
                    _ => self.marks.push(Mark { number, rows: row..=row, room: None }),
                }
            }
            let (mut fg, mut bg) = (color(item.fg, show.colors, look.scheme), color(item.bg, show.colors, look.scheme));
            let plain = matches!(item.bg, Color::Named(_) | Color::Indexed(0..16));
            // Los cuadros, bloques y flechas de adorno son dibujo, no letra.
            let drawing = matches!(item.c, '\u{2500}'..='\u{25ff}' | '\u{e000}'..='\u{f8ff}');
            if plain && bg != p.bg && !drawing {
                fg = readable(fg, bg);
            }
            if item.flags.contains(Flags::DIM) {
                fg = fg.lerp_to_gamma(bg, 0.35);
            }
            if item.flags.contains(Flags::INVERSE) {
                (fg, bg) = (bg, fg);
            }
            if show.selection.is_some_and(|s| s.contains(item.point)) {
                (fg, bg) = (Color32::WHITE, SELECTED);
            }
            let next = item.zerowidth().and_then(|z| z.first()).copied();
            let hidden = item.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::HIDDEN);
            self.new[at] = Cell {
                c: if hidden { ' ' } else { item.c },
                mark: next.filter(|m| !matches!(m, '\u{fe00}'..='\u{fe0f}' | '\u{200d}')).unwrap_or('\0'),
                style: item.flags.contains(Flags::BOLD) as u8
                    + 2 * item.flags.contains(Flags::ITALIC) as u8
                    + pictured(item.c, item.flags.contains(Flags::WIDE_CHAR), next),
                lines: item.flags.intersects(Flags::ALL_UNDERLINES) as u8 + 2 * item.flags.contains(Flags::STRIKEOUT) as u8,
                fg,
                bg,
            };
        }
        if let Some(search) = look.search {
            let (top, end) = (Line(-(offset as i32)), Line(rows as i32 - 1 - offset as i32));
            let (start, end) = (Point::new(top, 0.into()), Point::new(end, (columns - 1).into()));
            for found in RegexIter::new(start, end, Direction::Right, term, search) {
                let (Some(a), Some(b)) = (place(*found.start()), place(*found.end())) else { continue };
                for cell in self.new[a..=b].iter_mut().filter(|c| c.bg != SELECTED) {
                    (cell.fg, cell.bg) = (Color32::WHITE, FOUND);
                }
            }
        }
        if let Some(at) = place(show.cursor.point) {
            let cell = &mut self.new[at];
            match show.cursor.shape {
                CursorShape::Hidden => {}
                _ if !look.focused => cell.lines |= 16,
                CursorShape::Block => (cell.fg, cell.bg) = (p.bg, p.highlight),
                CursorShape::Beam => cell.lines |= 4,
                CursorShape::Underline => cell.lines |= 8,
                CursorShape::HollowBlock => cell.lines |= 16,
            }
        }
        let side = self.place_marks(look.orders, look.pointed, &wrapped);
        // La barra solo sale al subir.
        let total = term.total_lines().max(rows);
        let bar = if offset == 0 {
            (0, 0)
        } else {
            let size = (rows * rows / total).max(1);
            let top = (total - rows - offset) * (rows - size) / (total - rows).max(1);
            (top, top + size)
        };
        if self.cells.len() != self.new.len() || self.changed.len() != rows {
            self.changed = vec![now; rows];
            self.reset = now;
        } else {
            for (row, changed) in self.changed.iter_mut().enumerate() {
                let line = row * columns..(row + 1) * columns;
                let barred = |b: (usize, usize)| (b.0..b.1).contains(&row);
                if self.cells[line.clone()] != self.new[line] || barred(bar) != barred(self.bar) || side[row] != self.side[row] {
                    *changed = now;
                }
            }
        }
        self.bar = bar;
        self.side = side;
        std::mem::swap(&mut self.cells, &mut self.new);
    }

    /// Pone el tiempo de cada orden donde no hay texto. Devuelve las señales.
    fn place_marks(&mut self, orders: &Orders, pointed: Option<usize>, wrapped: &[bool]) -> Vec<Option<Color32>> {
        let p = palette();
        let (columns, rows) = self.size;
        let mut side = vec![None; rows];
        // Las que aún se están escribiendo no son órdenes todavía.
        self.marks.retain(|m| orders.get(m.number).is_some());
        for mark in &mut self.marks {
            let first = *mark.rows.start();
            let last = (first..rows).find(|r| !wrapped[*r]).unwrap_or(rows - 1);
            mark.rows = first..=last;
            let end = orders.get(mark.number).and_then(|o| o.end);
            side[first] = Some(match end {
                None => WORKING,
                Some((_, 0 | 130)) => p.accent,
                Some(_) => FAILED,
            });
            let Some(end) = end else { continue };
            let text = label(end, pointed.is_some_and(|r| mark.rows.contains(&r)));
            // Siempre el mismo sitio, se vean o no los botones.
            let needed = text.chars().count() + BUTTONS + 2;
            let free = |row: usize| {
                let cells = &self.new[row * columns..(row + 1) * columns];
                cells.iter().rev().take_while(|c| c.c == ' ' && c.bg == p.bg && c.lines == 0).count()
            };
            let Some(row) = mark.rows.clone().find(|r| free(*r) >= needed) else { continue };
            let start = columns - text.chars().count();
            mark.room = Some((row, start));
            for (cell, c) in self.new[row * columns + start..].iter_mut().zip(text.chars()) {
                (cell.c, cell.fg) = (c, if matches!(end.1, 0 | 130) { p.muted } else { FAILED });
            }
        }
        side
    }

    /// Ha cambiado algo después de ese fotograma.
    pub fn newer(&self, shown: u64) -> bool {
        self.changed.iter().any(|c| *c > shown)
    }

    /// Hay que pintarlo todo otra vez: ha cambiado la letra o el sitio.
    pub fn restart(&mut self, now: u64) {
        self.reset = now;
        self.changed.fill(now);
    }

    /// Pinta en `area` las filas que han cambiado después de `since` y dice cuáles.
    pub fn paint(&self, canvas: &mut Canvas, area: PxRect, letters: &mut Letters, since: u64) -> Vec<PxRect> {
        let (columns, rows) = self.size;
        let (cw, ch) = letters.cell;
        let width = canvas.width;
        let all = self.reset > since;
        let p = palette();
        if all {
            for y in area[1]..area[3] {
                canvas.pixels[y as usize * width..][area[0] as usize..area[2] as usize].fill(p.bg);
            }
        }
        for (cells, _) in self.cells.chunks_exact(columns).zip(&self.changed).filter(|(_, c)| **c > since) {
            for cell in cells {
                letters.prepare(cell.c, cell.style, false);
                letters.prepare(cell.mark, 0, true);
            }
        }
        letters.open = None;
        let pad = (PAD * letters.made.2).round() as usize;
        let (left, top) = (area[0] as usize + pad, area[1] as usize);
        let letters = &*letters;
        let bar = |row: usize| (self.bar.0..self.bar.1).contains(&row);
        let edge = area[2] as usize;
        let mut work: Vec<_> = canvas.pixels[top * width..]
            .chunks_exact_mut(ch * width)
            .zip(self.cells.chunks_exact(columns))
            .enumerate()
            .filter(|(row, _)| self.changed[*row] > since)
            .collect();
        let paint = |lines: &mut [(usize, Row)]| {
            for (row, (pixels, cells)) in lines {
                paint_row(pixels, (width, edge), left, cells, letters);
                // Hasta el borde: la última columna no siempre llega.
                let bar = bar(*row).then_some(p.border);
                paint_side(pixels, width, area[0] as usize..left, self.side[*row]);
                for line in pixels.chunks_exact_mut(width) {
                    line[left + columns * cw..edge].fill(p.bg);
                    if let Some(color) = bar {
                        line[edge.saturating_sub(5)..edge - 1].fill(color);
                    }
                }
            }
        };
        // Muchas a la vez se reparten; para unas pocas no compensa abrir hilos.
        if work.len() * ch * columns * cw >= 700_000 {
            let share = work.len().div_ceil(4);
            std::thread::scope(|s| {
                let mut parts = work.chunks_mut(share);
                let first = parts.next();
                parts.for_each(|part| drop(s.spawn(|| paint(part))));
                first.into_iter().for_each(paint);
            });
        } else {
            paint(&mut work);
        }
        if all {
            return vec![area];
        }
        let mut out: Vec<PxRect> = vec![];
        for row in (0..rows).filter(|r| self.changed[*r] > since) {
            let y = (top + row * ch) as i32;
            match out.last_mut() {
                Some(last) if last[3] == y => last[3] += ch as i32,
                _ => out.push([area[0], y, area[2], y + ch as i32]),
            }
        }
        out
    }
}

/// La señal de una orden, en el margen: ahí no hay letras que tapar.
fn paint_side(pixels: &mut [Color32], width: usize, margin: std::ops::Range<usize>, color: Option<Color32>) {
    let (room, high) = (margin.len(), pixels.len() / width);
    let (x, y) = (margin.start + room * 3 / 10, high / 6);
    let thick = (room * 3 / 10).max(2);
    for (i, line) in pixels.chunks_exact_mut(width).enumerate() {
        line[margin.clone()].fill(palette().bg);
        if let Some(color) = color.filter(|_| (y..high - y).contains(&i)) {
            line[x..x + thick].fill(color);
        }
    }
}

/// `width` es lo que mide una fila de píxeles; de `edge` en adelante no es suyo.
fn paint_row(pixels: &mut [Color32], (width, edge): (usize, usize), left: usize, cells: &[Cell], letters: &Letters) {
    let (cw, ch) = letters.cell;
    // El fondo es igual en todas las líneas de la fila.
    let (first, rest) = pixels.split_at_mut(width);
    let first = &mut first[left..left + cells.len() * cw];
    for (out, cell) in first.chunks_exact_mut(cw).zip(cells) {
        out.fill(cell.bg);
    }
    for line in rest.chunks_exact_mut(width) {
        line[left..left + first.len()].copy_from_slice(first);
    }
    let thick = (ch / 14).max(1);
    for (i, cell) in cells.iter().enumerate() {
        let x = left + i * cw;
        for (c, style) in [(cell.c, cell.style), (cell.mark, 0)] {
            if c > ' '
                && let Some(shape) = letters.shapes.get(&(c, style)).filter(|s| s.width > 0)
            {
                paint_shape(pixels, (width, edge), x, ch, shape, cell.fg);
            }
        }
        if cell.lines == 0 {
            continue;
        }
        let mut fill = |x0: usize, x1: usize, y0: usize, y1: usize, color: Color32| {
            for y in y0..y1.min(ch) {
                pixels[y * width + x + x0..y * width + x + x1].fill(color);
            }
        };
        let under = (letters.base as usize + 2 * thick).min(ch - thick);
        let cursor = palette().highlight;
        if cell.lines & 1 != 0 {
            fill(0, cw, under, under + thick, cell.fg);
        }
        if cell.lines & 2 != 0 {
            fill(0, cw, ch / 2, ch / 2 + thick, cell.fg);
        }
        if cell.lines & 4 != 0 {
            fill(0, (2 * thick).min(cw), 0, ch, cursor);
        }
        if cell.lines & 8 != 0 {
            fill(0, cw, ch - 2 * thick, ch, cursor);
        }
        if cell.lines & 16 != 0 {
            fill(0, cw, 0, thick, cursor);
            fill(0, cw, ch - thick, ch, cursor);
            fill(0, thick, 0, ch, cursor);
            fill(cw - thick.min(cw), cw, 0, ch, cursor);
        }
    }
}

fn paint_shape(pixels: &mut [Color32], (width, edge): (usize, usize), x: usize, ch: usize, shape: &Shape, color: Color32) {
    let [fr, fg, fb, _] = color.to_array().map(u32::from);
    let left = (x as i32 + shape.x).max(0) as usize;
    let room = shape.width.min(edge.saturating_sub(left));
    for (y, line) in shape.image.chunks_exact(shape.width).enumerate() {
        let at = (shape.y as usize + y) * width + left;
        if let Some(pixels) = pixels.get_mut(at..at + room) {
            pixels.iter_mut().zip(line).for_each(|(p, over)| *p = p.blend(*over));
        }
    }
    for (y, line) in shape.cover.chunks_exact(shape.width).enumerate() {
        let y = shape.y + y as i32;
        if y < 0 || y >= ch as i32 {
            continue;
        }
        let at = y as usize * width + left;
        for (p, a) in pixels[at..at + room].iter_mut().zip(line) {
            match *a {
                0 => {}
                255 => *p = color,
                a => {
                    let a = a as u32;
                    let [r, g, b, _] = p.to_array().map(u32::from);
                    let mix = |x: u32, y: u32| ((x * (255 - a) + y * a + 127) / 255) as u8;
                    *p = Color32::from_rgb(mix(r, fr), mix(g, fg), mix(b, fb));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn las_letras_se_leen_sobre_cualquier_fondo() {
        for (_, scheme) in SCHEMES {
            for bg in scheme {
                let bg = Color32::from_rgb(bg[0], bg[1], bg[2]);
                for fg in scheme.iter().map(|c| Color32::from_rgb(c[0], c[1], c[2])) {
                    let light = |c: Color32| (c.r() as i32 * 3 + c.g() as i32 * 6 + c.b() as i32) / 10;
                    assert!((light(readable(fg, bg)) - light(bg)).abs() >= 90, "{fg:?} {bg:?}");
                }
            }
        }
    }

    #[test]
    fn las_letras_raras_tambien_se_dibujan() {
        let mut letters = Letters::new("", 15.0, 1.0);
        // La última no está en ninguna letra.
        for c in ['ñ', '€', '─', '█', '🚀', '✅', '\u{10fffd}'] {
            letters.prepare(c, 0, false);
            assert!(letters.shapes[&(c, 0)].width > 0, "{c}");
        }
    }

    #[test]
    fn los_emojis_en_color_caben_en_su_sitio() {
        assert_eq!(['🚀', '日', '❤', '1'].map(|c| pictured(c, true, None)), [WIDE, 0, WIDE, 0]);
        assert_eq!(['❤', '™', '1'].map(|c| pictured(c, false, Some('\u{fe0f}'))), [NARROW, NARROW, 0]);
        assert_eq!((pictured('❤', false, None), pictured('⌚', true, Some('\u{fe0e}'))), (0, 0));
        for size in [8.0, 15.0, 40.0] {
            let mut letters = Letters::new("", size, 1.0);
            for (c, kind) in [('🚀', WIDE), ('✅', WIDE), ('❤', NARROW)] {
                letters.prepare(c, kind, false);
                let shape = &letters.shapes[&(c, kind)];
                assert!(shape.width > 0);
                // En un equipo sin esa letra se quedan de un trazo.
                if letters.pictures.as_ref().is_some_and(|p| p.is_some()) {
                    let height = shape.image.len() / shape.width;
                    let cells = if kind == WIDE { 2 } else { 1 };
                    assert!(shape.x as usize + shape.width <= cells * letters.cell.0 && shape.y as usize + height <= letters.cell.1);
                    assert!(shape.image.iter().filter(|p| p.a() > 200).count() * 6 > shape.image.len(), "{c} {size}");
                }
            }
        }
    }

    /// Lo que cuesta cada imagen con todo cambiando, en un monitor de 1440p:
    /// `cargo test --release -p term-rs -- --ignored medir_dibujo --nocapture`
    #[test]
    #[ignore]
    fn medir_dibujo() {
        use crate::session::{Launch, Session};
        use alacritty_terminal::{event::WindowSize, grid::Scroll};
        use std::time::Instant;
        let mut letters = Letters::new("", 14.0, 1.0);
        let (cw, ch) = letters.cell;
        let (width, height) = (2560, 1440);
        let size = ((width - 20) / cw, height / ch);
        let line = "for i in $(seq 400); do printf '\\033[1;3%dm%07d\\033[0m murciélago ─┼─ \\033[48;5;%dm fondo \\033[0m texto normal de la línea, que llega un poco más allá de la mitad %s\\n' $((i%8)) $i $((i%256)) \"$(seq -s ' ' 45)\"; done; echo ya; sleep 60";
        let launch = Launch { dir: None, command: ["bash", "-c", line].map(String::from).to_vec(), history: 1000 };
        let window = WindowSize { num_lines: size.1 as u16, num_cols: size.0 as u16, cell_width: cw as u16, cell_height: ch as u16 };
        let session = Session::start(1, &launch, window, Default::default()).unwrap();
        while !session.term.lock().grid().display_iter().any(|c| c.c == 'y' && c.point.column.0 == 0) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let mut screen = Screen { size, ..Default::default() };
        let mut pixels = vec![Color32::TRANSPARENT; width * height];
        let (mut read, mut paint) = (vec![], vec![]);
        for now in 1..=300 {
            let mut term = session.term.lock();
            term.scroll_display(Scroll::Delta(if now % 100 < 50 { 1 } else { -1 }));
            let orders = session.orders();
            let look = Look { scheme: &SCHEMES[0].1, focused: true, search: None, orders: &orders, pointed: None };
            let start = Instant::now();
            screen.collect(&term, look, now);
            read.push(start.elapsed().as_secs_f64() * 1e3);
            let start = Instant::now();
            let mut canvas = Canvas { width, height, pixels: &mut pixels };
            screen.paint(&mut canvas, [0, 0, width as i32, height as i32], &mut letters, now - 1);
            paint.push(start.elapsed().as_secs_f64() * 1e3);
        }
        for (name, mut times) in [("leer", read), ("pintar", paint)] {
            times.sort_by(f64::total_cmp);
            println!("{name}: mediana {:.2} ms, p95 {:.2}", times[150], times[285]);
        }
        println!("{} x {} letras; huella {:x}", size.0, size.1, print_of(&pixels));
    }

    /// Para ver que un cambio no mueve ni un píxel.
    fn print_of(pixels: &[Color32]) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        pixels.hash(&mut hasher);
        hasher.finish()
    }
}
