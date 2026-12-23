use super::*;
use std::path::PathBuf;
use clip_core::Clip;
use std::{cell::RefCell, rc::Rc};
use ui_kit::{egui::Event, render_offscreen};

struct Fixture {
    dir: PathBuf,
    store: Store,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("clip-ui-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = Store::open(&dir, &[7; 32]).unwrap();
        let mut png = Vec::new();
        image::RgbaImage::from_fn(900, 500, |x, y| image::Rgba([(x / 4) as u8, (y / 2) as u8, 140, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        store.add(&Clip::Files("file:///home/usuario/Informe%20final.pdf\nfile:///tmp/b.png".into()), Some("com.system76.CosmicFiles"), false).unwrap();
        store.add(&Clip::Image { mime: "image/png".into(), bytes: png }, Some("shot-rs"), false).unwrap();
        let pin = store.add(&Clip::Text { text: "Correo de contacto".into(), html: None }, None, false).unwrap();
        store.set_pinned(pin, true).unwrap();
        let code = "fn main() {\n    println!(\"canción ñandú\");\n}";
        store.add(&Clip::Text { text: code.into(), html: None }, Some("com.system76.CosmicTerm"), false).unwrap();
        Self { dir, store }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn key(key: Key, modifiers: Modifiers) -> Vec<Event> {
    vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]
}

fn key_frames(k: Key) -> Vec<Vec<Event>> {
    vec![vec![], key(k, Modifiers::NONE)]
}

fn snapshot(name: &str, popup: &mut Popup, all: Vec<Vec<Event>>) {
    let px = render_offscreen(popup, [500, 620], all);
    if let Some(dir) = std::env::var_os("SNAPSHOT_DIR") {
        let bytes = px.iter().flat_map(|c| c.to_array()).collect();
        let img = image::RgbaImage::from_raw(500, 620, bytes).unwrap();
        img.save(PathBuf::from(dir).join(format!("clip-{name}.png"))).unwrap();
    }
}

fn drive(name: &str, frames: Vec<Vec<Event>>) -> (Vec<Action>, bool) {
    let f = Fixture::new(name);
    let log = Rc::new(RefCell::new(Vec::new()));
    let sink = log.clone();
    let mut popup = Popup::new(&f.store, false, false, move |a| sink.borrow_mut().push(a)).unwrap();
    let mut all = vec![vec![], vec![]];
    all.extend(frames);
    snapshot(name, &mut popup, all);
    let done = popup.done;
    drop(popup);
    (Rc::try_unwrap(log).unwrap().into_inner(), done)
}

// Orden inicial: 3 (fijada), 4 (código), 2 (imagen), 1 (archivos).

#[test]
fn intro_pega_lo_seleccionado_y_mayus_quita_formato() {
    let none = Modifiers::NONE;
    let (a, done) = drive("intro", vec![key(Key::ArrowDown, none), key(Key::Enter, none)]);
    assert_eq!(a, [Action::Activate { id: 4, plain: false }]);
    assert!(done);
    let (a, _) = drive("mayus", vec![key(Key::Enter, Modifiers::SHIFT)]);
    assert_eq!(a, [Action::Activate { id: 3, plain: true }]);
}

#[test]
fn busca_sin_acentos_y_en_nombres_de_archivo() {
    let search = |name: &str, q: &str| {
        drive(name, vec![vec![Event::Text(q.into())], vec![], key(Key::Enter, Modifiers::NONE)]).0
    };
    assert_eq!(search("acentos", "cancion"), [Action::Activate { id: 4, plain: false }]);
    assert_eq!(search("archivo", "informe final"), [Action::Activate { id: 1, plain: false }]);
    assert_eq!(search("nada", "zzzz"), []);
}

#[test]
fn borrar_fijar_y_salir() {
    let none = Modifiers::NONE;
    let (a, done) = drive(
        "borrar",
        vec![key(Key::ArrowDown, none), key(Key::Delete, none), key(Key::P, Modifiers::CTRL), key(Key::Escape, none)],
    );
    assert_eq!(a, [Action::Delete { id: 4 }, Action::Pin { id: 2, pinned: true }]);
    assert!(done);
}

#[test]
fn el_tabulador_cambia_de_categoria() {
    let none = Modifiers::NONE;
    let (a, _) = drive("imagenes", vec![key(Key::Tab, none), key(Key::Tab, none), vec![], key(Key::Enter, none)]);
    assert_eq!(a, [Action::Activate { id: 2, plain: false }]);
}

fn click(at: Pos2) -> Vec<Vec<Event>> {
    let press = |pressed| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    vec![vec![Event::PointerMoved(at)], vec![press(true)], vec![press(false)]]
}

// En las pruebas el panel va centrado: de (20, 20) a (480, 600).

#[test]
fn se_cierra_con_la_x_o_pinchando_fuera() {
    assert!(drive("equis", click(pos2(450.0, 48.0))).1);
    assert!(drive("fuera", click(pos2(5.0, 300.0))).1);
    assert!(!drive("dentro", click(pos2(250.0, 590.0))).1);
}

#[test]
fn las_contrasenas_se_tapan_y_no_se_pueden_adivinar_buscando() {
    let mut f = Fixture::new("secreta");
    let id = f.store.add(&Clip::Text { text: "hunter2".into(), html: None }, Some("org.keepassxc.KeePassXC"), true).unwrap();
    let search = |q: &str| {
        let mut p = Popup::new(&f.store, false, false, |_| {}).unwrap();
        p.query = q.into();
        p.filter();
        p.visible.iter().map(|i| p.entries[*i].id).collect::<Vec<_>>()
    };
    assert_eq!((search("hunter2"), search("contraseña")), (vec![], vec![id]));
    let mut p = Popup::new(&f.store, false, false, |_| {}).unwrap();
    p.selected = 1;
    snapshot("secreta", &mut p, vec![vec![], vec![]]);
}

#[test]
fn escape_sale_del_ajuste_del_atajo_sin_cerrar() {
    let f = Fixture::new("atajo");
    let mut p = Popup::new(&f.store, false, false, |_| {}).unwrap();
    p.shortcut = Some(ShortcutEditor::new("clip-rs toggle", "Historial", "v"));
    snapshot("atajo", &mut p, vec![vec![], vec![]]);
    snapshot("atajo2", &mut p, key_frames(Key::Escape));
    assert!(p.shortcut.is_none() && !p.done);
}
