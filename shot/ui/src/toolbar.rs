//! Barra flotante del editor.

use ui_kit::palette;
use crate::overlay::{Overlay, Request};
use shot_editor::Tool;
use ui_kit::{

    egui::{self, Color32, Key, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, pos2, vec2},
};

pub(crate) const TOOLS: [(Tool, &str, Key); 10] = [
    (Tool::Move, "Mover y ajustar (V)", Key::V),
    (Tool::Pen, "Lápiz (P)", Key::P),
    (Tool::Marker, "Subrayador (M)", Key::M),
    (Tool::Line, "Línea (L)", Key::L),
    (Tool::Arrow, "Flecha (A)", Key::A),
    (Tool::Rect, "Rectángulo (R)", Key::R),
    (Tool::Ellipse, "Elipse (E)", Key::E),
    (Tool::Text, "Texto (T)", Key::T),
    (Tool::Pixelate, "Ocultar datos (B)", Key::B),
    (Tool::Step, "Pasos numerados (N)", Key::N),
];

const PALETTE: [[u8; 3]; 7] = [
    [240, 62, 62],
    [255, 146, 43],
    [255, 212, 59],
    [55, 178, 77],
    [34, 139, 230],
    [255, 255, 255],
    [24, 24, 28],
];

const BUTTON: f32 = 32.0;
const SIZE: egui::Vec2 = vec2(586.0, 80.0);
/// Dónde cae el campo del tamaño dentro de la barra, para las pruebas.
#[cfg(test)]
pub(crate) const SIZE_FIELD: egui::Vec2 = vec2(325.0, 57.0);

pub(crate) fn to_hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// Debajo de la selección; si no cabe, encima; si tampoco, dentro.
pub(crate) fn place(sel: Rect, area: Rect) -> Rect {
    const GAP: f32 = 12.0;
    let y = if sel.max.y + GAP + SIZE.y <= area.max.y {
        sel.max.y + GAP
    } else if sel.min.y - GAP - SIZE.y - 24.0 >= area.min.y {
        sel.min.y - GAP - SIZE.y - 24.0
    } else {
        sel.max.y - GAP - SIZE.y
    };
    let x = (sel.max.x - SIZE.x).clamp(area.min.x + 4.0, (area.max.x - SIZE.x - 4.0).max(area.min.x + 4.0));
    let y = y.clamp(area.min.y + 4.0, (area.max.y - SIZE.y - 4.0).max(area.min.y + 4.0));
    Rect::from_min_size(pos2(x, y).round(), SIZE)
}

/// Dibuja la barra. Devuelve si el puntero está encima.
pub(crate) fn show(app: &mut Overlay, ui: &mut egui::Ui, sel: Rect) -> bool {
    let rect = place(sel, ui.ctx().content_rect());
    let area = egui::Area::new(egui::Id::unique("barra")).fixed_pos(rect.min).order(egui::Order::Foreground);
    area.show(ui.ctx(), |ui| {
        ui.painter().rect(rect, 10.0, palette().bg, Stroke::new(1.0, palette().border), StrokeKind::Inside);
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(7.0)));
        inner.spacing_mut().item_spacing = vec2(2.0, 3.0);
        inner.horizontal(|ui| {
            for (tool, name, _) in TOOLS {
                if button(ui, name, app.tool == tool, true, |p, r, c| tool_icon(p, r, c, tool)).clicked() {
                    app.set_tool(tool);
                }
            }
            ui.add_space(8.0);
            let undo = button(ui, "Deshacer (Ctrl+Z)", false, app.scene.can_undo(), |p, r, c| curve_icon(p, r, c, 1.0));
            if undo.clicked() {
                app.undo();
            }
            let redo = button(ui, "Rehacer (Ctrl+Y)", false, app.scene.can_redo(), |p, r, c| curve_icon(p, r, c, -1.0));
            if redo.clicked() {
                app.redo();
            }
            ui.add_space(8.0);
            let actions: [(&str, Request, Icon); 4] = [
                ("Fijar en pantalla", Request::Pin, pin_icon),
                ("Guardar (Ctrl+S)", Request::Save, save_icon),
                ("Copiar (Ctrl+C o Intro)", Request::Copy, copy_icon),
                ("Cerrar (Esc)", Request::Cancel, close_icon),
            ];
            for (name, request, icon) in actions {
                if button(ui, name, false, true, icon).clicked() {
                    app.finish(request);
                }
            }
        });
        inner.horizontal(|ui| options(app, ui));
    });
    let over = ui.ctx().input(|i| i.pointer.latest_pos()).is_some_and(|q| rect.contains(q));
    over || ui.ctx().is_pointer_over_egui() && egui::Popup::is_any_open(ui.ctx())
}

type Icon = fn(&Painter, Rect, Color32);

fn options(app: &mut Overlay, ui: &mut egui::Ui) {
    let before = app.style;
    ui.spacing_mut().item_spacing.x = 5.0;
    for c in PALETTE {
        let (rect, resp) = ui.allocate_exact_size(vec2(20.0, 26.0), Sense::click());
        let color = Color32::from_rgb(c[0], c[1], c[2]);
        let radius = if app.style.color == c { 9.0 } else { 7.0 };
        let ring = if app.style.color == c { Color32::WHITE } else { Color32::from_gray(110) };
        ui.painter().circle(rect.center(), radius, color, Stroke::new(1.5, ring));
        if resp.clicked() {
            app.style.color = c;
            app.hex = to_hex(c);
        }
    }
    let field = egui::TextEdit::singleline(&mut app.hex).desired_width(70.0).char_limit(7);
    if ui.add(field).on_hover_text("Color en hexadecimal").changed()
        && let Some(c) = shot_config::parse_hex(&app.hex)
    {
        app.style.color = c;
    }
    ui.add_space(4.0);
    size_field(app, ui);
    match app.tool {
        Tool::Rect | Tool::Ellipse => {
            ui.checkbox(&mut app.style.filled, "Relleno");
        }
        Tool::Text => {
            ui.checkbox(&mut app.style.bold, "Negrita");
            ui.checkbox(&mut app.style.pill, "Fondo");
        }
        Tool::Move if app.picked.is_some() => {
            let delete = ui.button("Borrar");
            if delete.clicked() {
                app.delete_picked();
            }
        }
        _ => {}
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui_kit::settings::gear(ui).clicked() {
            app.settings = Some(crate::Settings::new(shot_config::Config::load().unwrap_or_default()));
            ui.ctx().request_repaint();
        }
    });
    if app.style != before {
        app.restyle();
    }
}

/// Número que se escribe o se cambia con las flechas, el teclado o la rueda.
fn size_field(app: &mut Overlay, ui: &mut egui::Ui) {
    let (name, tip) = if app.sizing_text() {
        ("Letra", "Tamaño de letra: escríbelo o usa ↑ y ↓")
    } else {
        ("Grosor", "Grosor: escríbelo o usa la rueda del ratón")
    };
    ui.label(egui::RichText::new(name).small());
    let id = egui::Id::unique("tamaño");
    let focused = ui.memory(|m| m.has_focus(id));
    if !focused {
        app.number = format!("{:.0}", app.sizing().0);
    }
    let field = egui::TextEdit::singleline(&mut app.number).id(id).desired_width(30.0).char_limit(3);
    let mut out = field.show(ui);
    // Al entrar se selecciona todo: así se escribe encima sin borrar antes.
    if out.response.gained_focus() {
        let all = egui::text::CCursorRange::select_all(&out.galley);
        out.state.cursor.set_char_range(Some(all));
        out.state.store(ui.ctx(), id);
    }
    let changed = (*out.response).clone().on_hover_text(tip).changed();
    let typed = app.number.trim().parse::<f32>().ok().filter(|_| changed);
    let (value, range) = app.sizing();
    // A medio escribir puede quedar fuera de los límites: se espera al resto.
    if let Some(n) = typed.filter(|n| range.contains(n)) {
        *value = n;
    }
    let mut step = 0.0;
    if focused {
        step += ui.input_mut(|i| {
            i.count_and_consume_key(egui::Modifiers::NONE, Key::ArrowUp) as f32
                - i.count_and_consume_key(egui::Modifiers::NONE, Key::ArrowDown) as f32
        });
    }
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 26.0), Sense::hover());
    let (up, down) = rect.split_top_bottom_at_fraction(0.5);
    for (r, dir, tip) in [(up, 1.0, "Más grande"), (down, -1.0, "Más pequeño")] {
        let resp = ui.interact(r, id.with(tip), Sense::click()).on_hover_text(tip);
        let color = if resp.hovered() { palette().accent } else { palette().text };
        let (c, h) = (r.center(), 3.0 * dir);
        let points = vec![c + vec2(-4.5, h / 2.0), c + vec2(0.0, -h), c + vec2(4.5, h / 2.0)];
        ui.painter().add(Shape::line(points, Stroke::new(1.8, color)));
        if resp.clicked() {
            step += dir;
        }
    }
    if step != 0.0 {
        app.resize_stroke(step);
        app.number = format!("{:.0}", app.sizing().0);
    }
}

fn button(ui: &mut egui::Ui, name: &str, on: bool, enabled: bool, icon: impl FnOnce(&Painter, Rect, Color32)) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(BUTTON, BUTTON), sense);
    let fill = match (on, enabled && resp.hovered()) {
        (true, _) => palette().accent,
        (_, true) => palette().hover,
        _ => Color32::TRANSPARENT,
    };
    ui.painter().rect_filled(rect, 6.0, fill);
    let color = if on { palette().on_accent } else if enabled { palette().text } else { palette().border };
    icon(ui.painter(), rect.shrink(8.0), color);
    resp.on_hover_text(name)
}

fn at(r: Rect, x: f32, y: f32) -> Pos2 {
    r.min + r.size() * vec2(x, y)
}

fn lines(p: &Painter, r: Rect, c: Color32, points: &[(f32, f32)]) {
    p.add(Shape::line(points.iter().map(|(x, y)| at(r, *x, *y)).collect(), Stroke::new(1.6, c)));
}

fn tool_icon(p: &Painter, r: Rect, c: Color32, tool: Tool) {
    let s = Stroke::new(1.6, c);
    match tool {
        Tool::Move => {
            p.add(Shape::convex_polygon(vec![at(r, 0.15, 0.0), at(r, 0.9, 0.62), at(r, 0.15, 0.85)], c, Stroke::NONE));
        }
        Tool::Pen => {
            lines(p, r, c, &[(0.0, 1.0), (0.08, 0.7), (0.75, 0.03), (0.97, 0.25), (0.3, 0.92), (0.0, 1.0)]);
        }
        Tool::Marker => {
            p.line_segment([at(r, 0.2, 0.62), at(r, 0.85, 0.05)], Stroke::new(5.0, c));
            p.line_segment([at(r, 0.0, 0.97), at(r, 1.0, 0.97)], Stroke::new(3.0, Color32::from_rgb(255, 212, 59)));
        }
        Tool::Line => lines(p, r, c, &[(0.05, 0.95), (0.95, 0.05)]),
        Tool::Arrow => {
            lines(p, r, c, &[(0.05, 0.95), (0.95, 0.05)]);
            lines(p, r, c, &[(0.4, 0.05), (0.95, 0.05), (0.95, 0.6)]);
        }
        Tool::Rect => {
            p.rect_stroke(r.shrink2(vec2(0.0, 2.0)), 1.0, s, StrokeKind::Middle);
        }
        Tool::Ellipse => {
            p.circle_stroke(r.center(), r.width() / 2.0, s);
        }
        Tool::Text => {
            lines(p, r, c, &[(0.1, 0.2), (0.1, 0.05), (0.9, 0.05), (0.9, 0.2)]);
            lines(p, r, c, &[(0.5, 0.05), (0.5, 0.97)]);
        }
        Tool::Pixelate => {
            for (x, y) in [(0, 0), (2, 0), (1, 1), (3, 1), (0, 2), (2, 2), (1, 3), (3, 3)] {
                let cell = r.size() / 4.0;
                p.rect_filled(Rect::from_min_size(r.min + cell * vec2(x as f32, y as f32), cell), 0.0, c);
            }
        }
        Tool::Step => {
            p.circle_stroke(r.center(), r.width() / 2.0, s);
            lines(p, r, c, &[(0.38, 0.36), (0.53, 0.24), (0.53, 0.78)]);
        }
    }
}

/// Flecha curva: `dir` 1 hacia la izquierda, -1 hacia la derecha.
fn curve_icon(p: &Painter, r: Rect, c: Color32, dir: f32) {
    let x = |v: f32| 0.5 + (v - 0.5) * dir;
    let arc: Vec<(f32, f32)> = (0..=12)
        .map(|i| {
            let a = std::f32::consts::PI * (i as f32 / 12.0 - 0.5);
            (x(0.62 + 0.33 * a.cos()), 0.62 + 0.33 * a.sin())
        })
        .collect();
    lines(p, r, c, &[(x(0.05), 0.29), (x(0.62), 0.29)]);
    lines(p, r, c, &arc);
    lines(p, r, c, &[(x(0.3), 0.04), (x(0.05), 0.29), (x(0.3), 0.54)]);
}

fn pin_icon(p: &Painter, r: Rect, c: Color32) {
    lines(p, r, c, &[(0.25, 0.05), (0.75, 0.05)]);
    lines(p, r, c, &[(0.35, 0.05), (0.32, 0.42), (0.12, 0.6), (0.88, 0.6), (0.68, 0.42), (0.65, 0.05)]);
    lines(p, r, c, &[(0.5, 0.6), (0.5, 1.0)]);
}

fn save_icon(p: &Painter, r: Rect, c: Color32) {
    lines(p, r, c, &[(0.5, 0.0), (0.5, 0.62)]);
    lines(p, r, c, &[(0.24, 0.38), (0.5, 0.64), (0.76, 0.38)]);
    lines(p, r, c, &[(0.03, 0.68), (0.03, 0.97), (0.97, 0.97), (0.97, 0.68)]);
}

fn copy_icon(p: &Painter, r: Rect, c: Color32) {
    p.rect_stroke(Rect::from_min_max(at(r, 0.32, 0.3), at(r, 0.97, 1.0)), 2.0, Stroke::new(1.6, c), StrokeKind::Middle);
    lines(p, r, c, &[(0.12, 0.72), (0.05, 0.72), (0.05, 0.03), (0.68, 0.03), (0.68, 0.12)]);
}

fn close_icon(p: &Painter, r: Rect, c: Color32) {
    lines(p, r, c, &[(0.1, 0.1), (0.9, 0.9)]);
    lines(p, r, c, &[(0.9, 0.1), (0.1, 0.9)]);
}
