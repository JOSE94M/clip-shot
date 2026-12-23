use super::*;
use tiny_skia::{Color, Pixmap};

const STYLE: Style = Style { color: [255, 0, 0], width: 4.0, text_size: 24.0, filled: false, bold: false, pill: false };

fn shape(kind: Kind) -> Shape {
    Shape { kind, style: STYLE }
}

fn canvas(w: u32, h: u32) -> Pixmap {
    let mut c = Pixmap::new(w, h).unwrap();
    c.fill(Color::WHITE);
    c
}

#[test]
fn deshacer_y_rehacer() {
    let mut s = Scene::default();
    s.add(shape(Kind::Step(p(1.0, 1.0), 1)));
    s.add(shape(Kind::Step(p(2.0, 2.0), 2)));
    assert_eq!(s.next_step(), 3);
    s.undo();
    assert_eq!((s.shapes().count(), s.next_step()), (1, 2));
    s.redo();
    s.remove(0);
    s.undo();
    assert_eq!(s.shapes().count(), 2);
    s.undo();
    s.add(shape(Kind::Step(p(3.0, 3.0), 9)));
    assert!(!s.can_redo(), "dibujar algo nuevo descarta lo deshecho");
}

#[test]
fn un_clic_sin_arrastrar_no_crea_figura() {
    let mut s = Scene::default();
    for t in [Tool::Line, Tool::Arrow, Tool::Rect, Tool::Ellipse, Tool::Pixelate, Tool::Text] {
        s.add(Shape::start(t, p(5.0, 5.0), STYLE, 1).unwrap());
    }
    assert!(s.is_empty() && !s.can_undo());
}

#[test]
fn se_selecciona_la_figura_de_encima() {
    let mut s = Scene::default();
    s.add(shape(Kind::Rect(p(0.0, 0.0), p(100.0, 100.0))));
    s.add(shape(Kind::Line(p(0.0, 50.0), p(100.0, 50.0))));
    assert_eq!(s.at(p(50.0, 52.0)), Some(1));
    assert_eq!(s.at(p(50.0, 80.0)), Some(0));
    assert_eq!(s.at(p(300.0, 80.0)), None);
}

#[test]
fn mayusculas_da_figuras_regulares() {
    let mut r = Shape::start(Tool::Rect, p(10.0, 10.0), STYLE, 0).unwrap();
    r.drag(p(40.0, 0.0), true);
    assert_eq!(r.kind, Kind::Rect(p(10.0, 10.0), p(40.0, -20.0)));
}

#[test]
fn todas_las_figuras_pintan_dentro_de_sus_limites() {
    let kinds = [
        Kind::Pen(vec![p(40.0, 40.0), p(60.0, 80.0), p(90.0, 50.0)]),
        Kind::Marker(vec![p(50.0, 50.0), p(90.0, 90.0)]),
        Kind::Line(p(40.0, 40.0), p(120.0, 90.0)),
        Kind::Arrow(p(40.0, 40.0), p(120.0, 90.0)),
        Kind::Rect(p(40.0, 40.0), p(120.0, 90.0)),
        Kind::Ellipse(p(120.0, 90.0), p(40.0, 40.0)),
        Kind::Text(p(40.0, 40.0), "Ñandú\n¿qué?".into()),
        Kind::Step(p(80.0, 80.0), 12),
    ];
    for kind in kinds {
        let s = shape(kind);
        let mut c = canvas(200, 200);
        draw(&mut c.as_mut(), &s);
        let b = s.bounds();
        let mut touched = 0;
        for (i, q) in c.pixels().iter().enumerate() {
            let (x, y) = ((i % 200) as f32, (i / 200) as f32);
            if (q.red(), q.green(), q.blue()) != (255, 255, 255) {
                touched += 1;
                let inside = x >= b[0] - 2.0 && x <= b[2] + 2.0 && y >= b[1] - 2.0 && y <= b[3] + 2.0;
                assert!(inside, "{:?} pinta fuera de {b:?} en ({x},{y})", s.kind);
            }
        }
        assert!(touched > 50, "{:?} apenas pinta", s.kind);
    }
}

/// Mitad izquierda negra y derecha blanca: si el pixelado solo promediase,
/// cada mitad seguiría en su sitio.
#[test]
fn el_pixelado_destruye_la_posicion_y_no_sale_de_la_zona() {
    let mut c = canvas(200, 100);
    for (i, q) in c.pixels_mut().iter_mut().enumerate() {
        if i % 200 < 100 {
            *q = tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 0, 255).unwrap();
        }
    }
    let before = c.clone();
    draw(&mut c.as_mut(), &shape(Kind::Pixelate(p(20.0, 20.0), p(180.0, 80.0), 7)));
    let mut moved = 0;
    for y in 0..100 {
        for x in 0..200 {
            let same = c.pixel(x, y) == before.pixel(x, y);
            if (20..180).contains(&x) && (20..80).contains(&y) {
                moved += !same as u32;
            } else {
                assert!(same, "ha cambiado ({x},{y}), fuera de la zona");
            }
        }
    }
    assert!(moved > 160 * 60 / 4, "solo han cambiado {moved} píxeles");
}

#[test]
fn figuras_fuera_del_lienzo_no_rompen() {
    let mut c = canvas(20, 20);
    for (a, b) in [(p(-50.0, -50.0), p(-10.0, -10.0)), (p(-5.0, 15.0), p(500.0, 500.0))] {
        draw(&mut c.as_mut(), &shape(Kind::Pixelate(a, b, 1)));
        draw(&mut c.as_mut(), &shape(Kind::Arrow(a, b)));
    }
}
