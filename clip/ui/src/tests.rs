use super::*;
use clip_core::Clip;
use std::path::PathBuf;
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
        store
            .add(
                &Clip::Files("file:///home/usuario/Informe%20final.pdf\nfile:///tmp/b.png".into()),
                Some("com.system76.CosmicFiles"),
                false,
            )
            .unwrap();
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

fn snapshot(name: &str, popup: &mut Popup, all: Vec<Vec<Event>>) -> Vec<Color32> {
    let px = render_offscreen(popup, [500, 620], all);
    if let Some(dir) = std::env::var_os("SNAPSHOT_DIR") {
        let bytes = px.iter().flat_map(|c| c.to_array()).collect();
        let img = image::RgbaImage::from_raw(500, 620, bytes).unwrap();
        img.save(PathBuf::from(dir).join(format!("clip-{name}.png"))).unwrap();
    }
    px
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
    assert_eq!(a, [Action::Activate { paste: true, id: 4, plain: false }]);
    assert!(done);
    let (a, _) = drive("mayus", vec![key(Key::Enter, Modifiers::SHIFT)]);
    assert_eq!(a, [Action::Activate { paste: true, id: 3, plain: true }]);
}

#[test]
fn busca_sin_acentos_y_en_nombres_de_archivo() {
    let search = |name: &str, q: &str| {
        drive(name, vec![vec![Event::Text(q.into())], vec![], key(Key::Enter, Modifiers::NONE)]).0
    };
    assert_eq!(search("acentos", "cancion"), [Action::Activate { paste: true, id: 4, plain: false }]);
    assert_eq!(search("archivo", "informe final"), [Action::Activate { paste: true, id: 1, plain: false }]);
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
    assert_eq!(a, [Action::Activate { paste: true, id: 2, plain: false }]);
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
    let id =
        f.store.add(&Clip::Text { text: "hunter2".into(), html: None }, Some("org.keepassxc.KeePassXC"), true).unwrap();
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

#[test]
fn recorrer_muchas_imagenes_no_acumula_miniaturas() {
    let mut f = Fixture::new("miniaturas");
    for i in 0..60 {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(8, 8, image::Rgba([i, 0, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        f.store.add(&Clip::Image { mime: "image/png".into(), bytes: png }, None, false).unwrap();
    }
    let mut p = Popup::new(&f.store, false, false, |_| {}).unwrap();
    snapshot("miniaturas", &mut p, (0..60).map(|_| key(Key::ArrowDown, Modifiers::NONE)).collect());
    assert!(p.selected > 50 && p.thumbs.len() <= MAX_THUMBS, "{}", p.thumbs.len());
}

#[test]
fn distingue_enlaces_de_texto() {
    assert!(is_link(" https://ejemplo.org/a?b=1\n"));
    assert!(!is_link("mira https://ejemplo.org") && !is_link("https://ejemplo.org y más"));
}

#[test]
fn los_botones_no_tapan_el_texto() {
    let mut f = Fixture::new("largo");
    let text = "MMMM ".repeat(40);
    f.store.add(&Clip::Text { text, html: None }, None, false).unwrap();
    f.store
        .add(
            &Clip::Text { text: format!("https://ejemplo.org/{}", "ruta/".repeat(30)), html: None },
            Some("firefox"),
            false,
        )
        .unwrap();
    let mut p = Popup::new(&f.store, false, false, |_| {}).unwrap();
    p.selected = 2;
    let px = snapshot("largo", &mut p, vec![vec![], vec![]]);
    // Franja a la izquierda del primer botón, en la fila elegida: solo fondo.
    let row = 116 + 2 * ROW as usize;
    let clean = |x: usize| (row + 14..row + 42).all(|y| px[y * 500 + x] == palette().hover);
    assert!((400..404).all(clean));
}

#[test]
fn temas_en_historial_y_ajustes() {
    let f = Fixture::new("temas");
    for i in 0..2 {
        ui_kit::Theme::preset(i).activate().unwrap();
        let mut p = Popup::new(&f.store, false, false, |_| {}).unwrap();
        snapshot(&format!("tema-{i}"), &mut p, vec![vec![], vec![]]);
        p.shortcut = Some(ShortcutEditor::new("clip-rs toggle", "Historial", "v"));
        for tab in 0..4 {
            p.prefs.panel.tab = tab;
            snapshot(&format!("tema-{i}-{tab}"), &mut p, vec![vec![], vec![]]);
        }
    }
}

#[test]
fn guardar_preferencias_y_compartir_solo_el_tema() {
    use std::{env, fs, process::Command};
    let root = env::temp_dir().join(format!("clip-preferences-{}", std::process::id()));
    if env::var_os("CLIP_TEST_SETTINGS").is_none() {
        fs::create_dir(&root).unwrap();
        let status = Command::new(env::current_exe().unwrap())
            .args(["--exact", "tests::guardar_preferencias_y_compartir_solo_el_tema"])
            .env("CLIP_TEST_SETTINGS", "1")
            .env("XDG_CONFIG_HOME", &root)
            .env("HOME", &root)
            .env("XDG_CURRENT_DESKTOP", "COSMIC")
            .status();
        fs::remove_dir_all(&root).unwrap();
        assert!(status.unwrap().success());
        return;
    }
    let root = PathBuf::from(env::var_os("XDG_CONFIG_HOME").unwrap());
    assert_eq!(root.parent(), Some(env::temp_dir().as_path()));
    assert!(root.file_name().unwrap().to_string_lossy().starts_with("clip-preferences-"));
    let path = clip_core::Config::path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "max_items = 26\nterminals = ['mi-terminal']\nexcluded_apps = ['secreto']\n").unwrap();
    let f = Fixture::new("preferencias");
    let mut popup =
        Popup::new(&f.store, false, false, |a| assert!(matches!(a, Action::Activate { paste: false, .. }))).unwrap();
    let press = |x, y| click(pos2(x, y));
    let save = || press(77., 525.);
    snapshot(
        "guardado",
        &mut popup,
        [vec![vec![], vec![]], press(442., 570.), vec![vec![]], press(430., 153.), save()].concat(),
    );
    let saved = clip_core::Config::load().unwrap();
    assert!(!saved.auto_paste);
    assert_eq!(saved.max_items, 26);
    assert_eq!(saved.terminals, ["mi-terminal"]);
    assert!(saved.is_excluded(Some("secreto")));
    snapshot("previa", &mut popup, [vec![vec![], vec![]], press(408., 73.), press(147., 151.), vec![vec![]]].concat());
    assert_eq!(ui_kit::current_theme(), ui_kit::Theme::preset(1));
    snapshot("tema-guardado", &mut popup, [vec![vec![], vec![]], save()].concat());
    assert!(!ui_kit::config_path("shot-rs", "theme.toml").exists());
    ui_kit::Theme::default().activate().unwrap();
    ui_kit::load_theme("clip-rs");
    assert_eq!(ui_kit::current_theme(), ui_kit::Theme::preset(1));
    snapshot("compartir", &mut popup, [vec![vec![], vec![]], press(152., 384.)].concat());
    for app in ["shot-rs", "clock-rs"] {
        assert!(!ui_kit::config_path(app, "config.toml").exists());
        ui_kit::Theme::default().activate().unwrap();
        ui_kit::load_theme(app);
        assert_eq!(ui_kit::current_theme(), ui_kit::Theme::preset(1));
    }
    snapshot("selector", &mut popup, [vec![vec![], vec![]], press(133., 323.), vec![vec![], vec![]]].concat());
    snapshot("fabrica", &mut popup, [vec![vec![], vec![]], press(107., 357.), vec![vec![]]].concat());
    assert_eq!(ui_kit::current_theme(), ui_kit::Theme::default());
    snapshot(
        "volver-tras-guardar",
        &mut popup,
        vec![vec![], vec![], key(Key::Escape, Modifiers::NONE), key(Key::Enter, Modifiers::NONE)],
    );
    assert!(popup.done);
    assert_eq!(ui_kit::current_theme(), ui_kit::Theme::preset(1));
}
