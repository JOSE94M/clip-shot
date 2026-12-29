//! Iconos de línea (cuadro de 24) y colores por tipo.

use crate::folder::Kind;
use ui_kit::egui::{Color32, CornerRadius, Painter, Rect, Shape, Stroke, pos2, vec2};

pub type Icon = &'static [&'static [(f32, f32)]];

pub const HOME: Icon = &[&[(4., 11.), (12., 4.), (20., 11.), (20., 20.), (15., 20.), (15., 14.), (9., 14.), (9., 20.), (4., 20.), (4., 11.)]];
pub const DOWN: Icon = &[&[(12., 4.), (12., 15.)], &[(7., 11.), (12., 16.), (17., 11.)], &[(5., 20.), (19., 20.)]];
pub const TRASH: Icon =
    &[&[(5., 7.), (19., 7.)], &[(9., 7.), (9., 4.), (15., 4.), (15., 7.)], &[(7., 7.), (8., 20.), (16., 20.), (17., 7.)]];
pub const DESKTOP: Icon = &[&[(3., 4.), (21., 4.), (21., 16.), (3., 16.), (3., 4.)], &[(12., 16.), (12., 20.)], &[(8., 20.), (16., 20.)]];
pub const DISK: Icon = &[&[(5., 4.), (19., 4.), (21., 14.), (21., 20.), (3., 20.), (3., 14.), (5., 4.)], &[(3., 14.), (21., 14.)], &[(16., 17.), (17.5, 17.)]];
pub const NETWORK: Icon = &[
    &[(9., 3.), (15., 3.), (15., 9.), (9., 9.), (9., 3.)], &[(12., 9.), (12., 15.)], &[(6., 15.), (6., 12.), (18., 12.), (18., 15.)],
    &[(3., 15.), (9., 15.), (9., 21.), (3., 21.), (3., 15.)], &[(15., 15.), (21., 15.), (21., 21.), (15., 21.), (15., 15.)],
];
pub const EJECT: Icon = &[&[(12., 5.), (19., 14.), (5., 14.), (12., 5.)], &[(5., 19.), (19., 19.)]];
pub const STAR: Icon = &[&[
    (12., 3.5), (14.6, 9.), (20.5, 9.8), (16.2, 13.9), (17.3, 19.8), (12., 16.9), (6.7, 19.8), (7.8, 13.9), (3.5, 9.8), (9.4, 9.), (12., 3.5),
]];
pub const PLUS: Icon = &[&[(12., 5.), (12., 19.)], &[(5., 12.), (19., 12.)]];
/// Una carpeta con un más dentro.
pub const NEW_FOLDER: Icon = &[FOLDER[0], &[(12., 11.5), (12., 17.5)], &[(9., 14.5), (15., 14.5)]];
/// Tres mandos: los ajustes.
pub const TUNE: Icon = &[
    &[(4., 7.), (13., 7.)], &[(18., 7.), (20., 7.)], &[(13., 7.), (15.5, 4.5), (18., 7.), (15.5, 9.5), (13., 7.)],
    &[(4., 17.), (6., 17.)], &[(11., 17.), (20., 17.)], &[(6., 17.), (8.5, 14.5), (11., 17.), (8.5, 19.5), (6., 17.)],
];
pub const NEXT: Icon = &[&[(9., 5.), (16., 12.), (9., 19.)]];
pub const BACK: Icon = &[&[(15., 5.), (8., 12.), (15., 19.)]];
pub const UP: Icon = &[&[(12., 19.), (12., 5.)], &[(6., 11.), (12., 5.), (18., 11.)]];
pub const FALL: Icon = &[&[(12., 5.), (12., 19.)], &[(6., 13.), (12., 19.), (18., 13.)]];
pub const CLOSE: Icon = &[&[(6., 6.), (18., 18.)], &[(18., 6.), (6., 18.)]];
pub const FIND: Icon = &[
    &[(10.5, 4.), (15., 5.9), (17., 10.5), (15., 15.1), (10.5, 17.), (5.9, 15.1), (4., 10.5), (5.9, 5.9), (10.5, 4.)],
    &[(15.3, 15.3), (20.5, 20.5)],
];
pub const EYE: Icon = &[
    &[(2.5, 12.), (6.5, 7.6), (12., 5.8), (17.5, 7.6), (21.5, 12.), (17.5, 16.4), (12., 18.2), (6.5, 16.4), (2.5, 12.)],
    &[(12., 9.), (14.1, 9.9), (15., 12.), (14.1, 14.1), (12., 15.), (9.9, 14.1), (9., 12.), (9.9, 9.9), (12., 9.)],
];
/// Encima del ojo, lo tacha.
pub const SLASH: Icon = &[&[(4.5, 20.), (19.5, 4.)]];
pub const PAUSE: Icon = &[&[(9., 5.), (9., 19.)], &[(15., 5.), (15., 19.)]];
pub const RESUME: Icon = &[&[(8., 5.), (18., 12.), (8., 19.), (8., 5.)]];
pub const TILES: Icon = &[
    &[(4., 4.), (11., 4.), (11., 13.), (4., 13.), (4., 4.)],
    &[(13., 4.), (20., 4.), (20., 9.), (13., 9.), (13., 4.)],
    &[(13., 11.), (20., 11.), (20., 20.), (13., 20.), (13., 11.)],
    &[(4., 15.), (11., 15.), (11., 20.), (4., 20.), (4., 15.)],
];
const FOLDER: Icon = &[&[(3., 6.), (10., 6.), (12., 9.), (21., 9.), (21., 20.), (3., 20.), (3., 6.)]];
const PAGE: &[(f32, f32)] = &[(6., 3.), (14., 3.), (19., 8.), (19., 21.), (6., 21.), (6., 3.)];
const CORNER: &[(f32, f32)] = &[(14., 3.), (14., 8.), (19., 8.)];
const PDF: Icon = &[PAGE, CORNER, &[(9., 13.), (15., 13.)], &[(9., 17.), (13., 17.)]];
pub const TEXT: Icon = &[PAGE, CORNER, &[(9., 13.), (16., 13.)], &[(9., 17.), (16., 17.)]];
const DOCUMENT: Icon = &[PAGE, CORNER, &[(8.5, 12.5), (10.2, 18.), (12., 14.), (13.8, 18.), (15.5, 12.5)]];
const CODE: Icon = &[PAGE, CORNER, &[(10.5, 12.), (8., 14.7), (10.5, 17.4)], &[(14., 12.), (16.5, 14.7), (14., 17.4)]];
const OTHER: Icon = &[PAGE, CORNER];
const SHEET: Icon = &[
    &[(4., 4.), (20., 4.), (20., 20.), (4., 20.), (4., 4.)],
    &[(4., 10.), (20., 10.)],
    &[(4., 15.), (20., 15.)],
    &[(10., 4.), (10., 20.)],
];
const ARCHIVE: Icon =
    &[&[(4., 7.), (20., 7.), (20., 20.), (4., 20.), (4., 7.), (6., 3.), (18., 3.), (20., 7.)], &[(12., 7.), (12., 15.)]];
const PROGRAM: Icon = &[
    &[(12., 3.), (20., 7.5), (20., 16.5), (12., 21.), (4., 16.5), (4., 7.5), (12., 3.)],
    &[(4., 7.5), (12., 12.), (20., 7.5)],
    &[(12., 12.), (12., 21.)],
];
pub const PHOTO: Icon = &[
    &[(4., 5.), (20., 5.), (20., 19.), (4., 19.), (4., 5.)],
    &[(4., 16.), (9., 11.), (13., 15.), (16., 12.), (20., 16.)],
];
pub const VIDEO: Icon = &[
    &[(4., 5.), (20., 5.), (20., 19.), (4., 19.), (4., 5.)],
    &[(10., 9.), (15., 12.), (10., 15.), (10., 9.)],
];
pub const MUSIC: Icon = &[
    &[(9., 18.), (9., 6.), (19., 4.), (19., 16.)],
    &[(9., 18.), (8.2, 19.8), (6.5, 20.5), (4.8, 19.8), (4., 18.), (4.8, 16.2), (6.5, 15.5), (8.2, 16.2), (9., 18.)],
    &[(19., 16.), (18.2, 17.8), (16.5, 18.5), (14.8, 17.8), (14., 16.), (14.8, 14.2), (16.5, 13.5), (18.2, 14.2), (19., 16.)],
];

pub fn paint(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let k = rect.width() / 24.0;
    for line in icon {
        let points = line.iter().map(|(x, y)| rect.min + vec2(*x, *y) * k).collect();
        p.add(Shape::line(points, Stroke::new(1.6, color)));
    }
}

pub fn paint_kind(p: &Painter, rect: Rect, kind: Kind, accent: Color32) {
    let (icon, color) = match kind {
        Kind::Folder => (FOLDER, accent),
        Kind::Photo => (PHOTO, Color32::from_rgb(0xf0, 0xc6, 0x74)),
        Kind::Video => (VIDEO, Color32::from_rgb(0xf2, 0x9b, 0xb8)),
        Kind::Pdf => (PDF, Color32::from_rgb(0xff, 0x9d, 0x8f)),
        Kind::Document => (DOCUMENT, Color32::from_rgb(0xee, 0xec, 0xf2)),
        Kind::Text => (TEXT, Color32::from_rgb(0xc6, 0xc3, 0xcf)),
        Kind::Sheet => (SHEET, Color32::from_rgb(0xd6, 0xb0, 0xe6)),
        Kind::Code => (CODE, Color32::from_rgb(0xf2, 0xa3, 0x6b)),
        Kind::Archive => (ARCHIVE, Color32::from_rgb(0xd3, 0xae, 0x84)),
        Kind::Program => (PROGRAM, Color32::from_rgb(0xc9, 0xc9, 0xd3)),
        Kind::Music => (MUSIC, Color32::from_rgb(0xf0, 0xc6, 0x74)),
        Kind::Other => (OTHER, Color32::from_rgb(0xa5, 0xa2, 0xb0)),
    };
    if kind == Kind::Folder {
        let k = rect.width() / 24.0;
        let part = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(rect.min + vec2(x, y) * k, vec2(w, h) * k);
        let fill = accent.gamma_multiply(0.25);
        p.rect_filled(part(3., 6., 8., 3.), CornerRadius::ZERO, fill);
        p.rect_filled(part(3., 9., 18., 11.), CornerRadius::ZERO, fill);
    }
    paint(p, rect, icon, color);
}

/// Triángulo de «reproducir» dentro de un cuadro.
pub fn play(p: &Painter, rect: Rect, color: Color32) {
    let points = vec![rect.min, pos2(rect.right(), rect.center().y), rect.left_bottom()];
    p.add(Shape::convex_polygon(points, color, Stroke::NONE));
}
