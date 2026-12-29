use super::*;
use std::{
    fs,
    time::{Duration, Instant},
};
use ui_kit::egui::{MouseWheelSource, MouseWheelUnit, RawInput, TouchPhase};

#[path = "tests_ops.rs"]
mod operations;
#[path = "tests_chooser.rs"]
mod choosing;

/// Una ventana sin compositor, movida a base de eventos.
struct Screen {
    ctx: egui::Context,
    app: Files,
    time: f64,
    root: PathBuf,
    /// Solo pinta cuando hay que enseñar algo.
    painter: Option<ui_kit::Painter>,
    pixels: Vec<Color32>,
    size: egui::Vec2,
    /// Hace de portapapeles del escritorio.
    kept: Vec<ui_kit::Format>,
}

const WINDOW: egui::Vec2 = vec2(1280.0, 880.0);
/// Primera fila de la carpeta principal y de la de al lado, sin fotos encima.
const FIRST: Pos2 = pos2(300.0, BAR + HEAD + view::TITLES + 20.0);
const FIRST_SIDE: Pos2 = pos2(1000.0, FIRST.y);
const UP: Pos2 = pos2(SIDEBAR + 25.0, BAR + 24.0);

impl Screen {
    fn new(name: &str) -> Self {
        let root = crate::test_dir(&format!("ventana-{name}"));
        fs::create_dir_all(root.join("a/b/c/d")).unwrap();
        fs::write(root.join("nota.txt"), "x").unwrap();
        Self::at(root.clone(), root)
    }

    fn at(root: PathBuf, start: PathBuf) -> Self {
        let app = Files::new(vec![start], None, Config::default(), root.join(".cache"), root.join(".papelera"));
        let ctx = egui::Context::default();
        ui_kit::dark_theme(&ctx);
        let mut s = Self { ctx, app, time: 0.0, root, painter: None, pixels: vec![], size: WINDOW, kept: vec![] };
        s.settle();
        s
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.02;
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, self.size));
        let input = RawInput { screen_rect, time: Some(self.time), events, focused: true, ..Default::default() };
        let mut out = self.ctx.run_ui(input, |ui| self.app.ui(0, ui));
        self.app.clipboard.serve(&mut self.kept);
        let Some(painter) = &mut self.painter else { return out.textures_delta.clear() };
        let prims = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        let (width, height) = (self.size.x as usize, self.size.y as usize);
        self.pixels = vec![Color32::TRANSPARENT; width * height];
        painter.paint(&mut ui_kit::Canvas { width, height, pixels: &mut self.pixels }, &prims, out.textures_delta, 1.0);
    }

    fn settle(&mut self) {
        for _ in 0..1000 {
            self.frame(vec![]);
            if !self.app.busy {
                return self.frame(vec![]);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("no termina de leer");
    }

    fn press(&mut self, pos: Pos2, button: PointerButton) {
        for pressed in [true, false] {
            let press = Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE };
            self.frame(vec![Event::PointerMoved(pos), press]);
        }
    }

    fn click(&mut self, pos: Pos2) {
        self.time += 1.0;
        self.press(pos, PointerButton::Primary);
        self.settle();
    }

    fn double(&mut self, pos: Pos2) {
        self.time += 1.0;
        self.press(pos, PointerButton::Primary);
        // Entre las dos da tiempo a que la carpeta se abra y cambie la vista.
        self.settle_within(0.2);
        self.press(pos, PointerButton::Primary);
        self.settle();
    }

    fn save(&mut self, path: &str) {
        self.settle();
        let bytes: Vec<u8> = self.pixels.iter().flat_map(|p| p.to_array()).collect();
        let (w, h) = (self.size.x as u32, self.size.y as u32);
        image::save_buffer(path, &bytes, w, h, image::ColorType::Rgba8).unwrap();
    }

    fn settle_within(&mut self, seconds: f64) {
        let start = self.time;
        self.settle();
        self.time = self.time.min(start + seconds);
    }

    fn key(&mut self, modifiers: Modifiers, key: Key) {
        let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        self.frame(vec![Event::ModifiersChanged(modifiers), event(true)]);
        self.frame(vec![event(false), Event::ModifiersChanged(Modifiers::NONE)]);
        self.settle();
    }

    fn places(&mut self) -> (String, String) {
        let root = self.root.clone();
        let short = |p: &Path| p.strip_prefix(&root).unwrap().to_string_lossy().into_owned();
        let place = self.app.tab().history.now();
        (short(&place.main), place.side.as_deref().map_or("-".into(), short))
    }

    #[track_caller]
    fn expect(&mut self, main: &str, side: &str) {
        assert_eq!(self.places(), (main.to_string(), side.to_string()));
        let tab = self.app.tab();
        assert_eq!(tab.main.dir, tab.history.now().main);
        assert_eq!(tab.side.as_ref().map(|s| &s.dir), tab.history.now().side.as_ref());
    }

    fn picked(&mut self) -> String {
        self.app.tab().active().entry().map_or("-".into(), |e| e.name.clone())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn un_clic_abre_al_lado_avanza_y_subir_lo_deshace() {
    let mut s = Screen::new("clic");
    s.click(FIRST);
    s.expect("", "a");
    s.click(FIRST_SIDE);
    s.expect("a", "a/b");
    s.click(FIRST_SIDE);
    s.expect("a/b", "a/b/c");
    s.click(UP);
    s.expect("a", "a/b");
    s.click(UP);
    s.expect("", "a");
    // Un fichero cierra la de al lado.
    s.click(FIRST + vec2(0.0, view::ROW));
    s.expect("", "-");
    assert_eq!(s.picked(), "nota.txt");
}

#[test]
fn el_doble_clic_entra_del_todo_aunque_la_vista_cambie_debajo() {
    let mut s = Screen::new("doble");
    s.double(FIRST);
    s.expect("a", "-");
    s.click(UP);
    s.expect("", "a");
    // Al avanzar, bajo el ratón queda otra carpeta: el segundo clic no es para ella.
    s.double(FIRST_SIDE);
    s.expect("a/b", "-");
    // Donde al pulsar se abre la de al lado, también vale.
    s.double(FIRST_SIDE);
    s.expect("a/b/c", "-");
    // Y donde solo queda hueco vacío.
    s.click(UP);
    s.double(FIRST_SIDE);
    s.expect("a/b/c/d", "-");
}

#[test]
fn un_doble_clic_en_una_carpeta_nunca_abre_un_fichero() {
    let mut s = Screen::new("sorpresa");
    fs::write(s.root.join("a/b/nota.txt"), "x").unwrap();
    fs::remove_dir_all(s.root.join("a/b/c")).unwrap();
    s.click(FIRST);
    s.time += 1.0;
    s.press(FIRST_SIDE, PointerButton::Primary);
    s.settle_within(0.2);
    s.press(FIRST_SIDE, PointerButton::Primary);
    assert!(s.app.opening.is_empty());
    s.settle();
    s.expect("a/b", "-");
}

#[test]
fn todo_se_puede_hacer_con_el_teclado() {
    let none = Modifiers::NONE;
    let mut s = Screen::new("teclado");
    s.key(none, Key::ArrowDown);
    assert_eq!(s.picked(), "a");
    s.key(none, Key::ArrowRight);
    s.expect("", "a");
    s.key(none, Key::ArrowRight);
    assert_eq!((s.app.tab().on_side, s.picked()), (true, "b".into()));
    s.key(none, Key::ArrowRight);
    s.expect("a", "a/b");
    s.key(none, Key::ArrowLeft);
    s.expect("", "a");
    s.key(Modifiers::ALT, Key::ArrowLeft);
    s.expect("a", "a/b");
    s.key(Modifiers::ALT, Key::ArrowRight);
    s.expect("", "a");
    s.key(none, Key::ArrowDown);
    s.expect("", "-");
    assert_eq!(s.picked(), "nota.txt");
    s.key(none, Key::Home);
    s.key(none, Key::Enter);
    s.expect("a", "-");
    s.key(none, Key::Backspace);
    s.expect("", "a");
    s.key(none, Key::Escape);
    s.expect("", "-");
}

#[test]
fn las_flechas_recorren_el_mosaico_y_la_lista_sin_atascarse() {
    let mut s = Screen::new("mosaico");
    for i in 0..20 {
        fs::write(s.root.join(format!("foto{i}.jpg")), "no es una foto").unwrap();
    }
    s.key(Modifiers::CTRL, Key::R);
    let go = |s: &mut Screen, key, name: &str| {
        s.key(Modifiers::NONE, key);
        assert_eq!(s.picked(), name, "{key:?}");
    };
    // Siete por fila y dos filas: la última pieza dice cuántas quedan.
    go(&mut s, Key::ArrowDown, "foto0.jpg");
    go(&mut s, Key::ArrowRight, "foto1.jpg");
    go(&mut s, Key::ArrowDown, "foto8.jpg");
    go(&mut s, Key::ArrowDown, "a");
    go(&mut s, Key::ArrowDown, "nota.txt");
    go(&mut s, Key::ArrowUp, "a");
    go(&mut s, Key::ArrowUp, "foto13.jpg");
    go(&mut s, Key::ArrowRight, "foto13.jpg");
    go(&mut s, Key::ArrowUp, "foto6.jpg");
    // Teclear el nombre de una escondida las enseña todas.
    assert!(!s.app.tab().main.expanded);
    s.frame(vec![Event::Text("FOTO19".into())]);
    s.settle();
    assert_eq!(s.picked(), "foto19.jpg");
    // La última fila está a medias: se baja a la última pieza, no se salta.
    s.key(Modifiers::NONE, Key::Home);
    (0..6).for_each(|_| s.key(Modifiers::NONE, Key::ArrowRight));
    go(&mut s, Key::ArrowDown, "foto13.jpg");
    go(&mut s, Key::ArrowDown, "foto19.jpg");
    go(&mut s, Key::ArrowDown, "a");
}

#[test]
fn se_entera_sola_de_los_cambios() {
    let mut s = Screen::new("cambios");
    s.click(FIRST + vec2(0.0, view::ROW));
    fs::write(s.root.join("nuevo.txt"), "x").unwrap();
    fs::remove_file(s.root.join("nota.txt")).unwrap();
    let limit = Instant::now() + Duration::from_secs(5);
    let names = |s: &Screen| s.app.tabs[0].main.entries.iter().filter(|e| !e.hidden).map(|e| e.name.clone()).collect::<Vec<_>>();
    while !names(&s).contains(&"nuevo.txt".to_string()) && Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(10));
        s.frame(vec![]);
    }
    s.settle();
    let mut now = names(&s);
    now.sort();
    assert_eq!(now, ["a", "nuevo.txt"]);
    assert_eq!((s.picked(), s.app.tabs[0].main.entries.iter().find(|e| e.name == "a").unwrap().count), ("-".into(), Some(1)));
}

#[test]
fn pestanas_ocultos_y_ruta_escrita() {
    let mut s = Screen::new("pestanas");
    fs::write(s.root.join(".oculto"), "x").unwrap();
    s.key(Modifiers::CTRL, Key::R);
    let before = s.app.tab().main.len();
    s.key(Modifiers::CTRL, Key::H);
    assert_eq!(s.app.tab().main.len(), before + 1);

    let dir = s.root.join("a/b");
    s.app.apply(Action::NewTab(dir), 0.0);
    s.settle();
    s.expect("a/b", "-");
    s.key(Modifiers::CTRL, Key::Tab);
    s.expect("", "-");
    s.key(Modifiers::CTRL, Key::Tab);
    s.key(Modifiers::CTRL, Key::W);
    assert_eq!(s.app.tabs.len(), 1);
    s.expect("", "-");

    for (text, main) in [("a/b", "a/b"), ("../b/c", "a/b/c"), ("no-existe", "a/b/c")] {
        s.key(Modifiers::CTRL, Key::L);
        s.app.path.as_mut().unwrap().0 = text.replace("../", &format!("{}/a/", s.root.display()));
        s.key(Modifiers::NONE, Key::Enter);
        s.expect(main, "-");
        assert_eq!((s.app.path.is_none(), s.app.notice.is_some()), (true, text == "no-existe"));
    }
    s.key(Modifiers::CTRL, Key::L);
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.path.is_none());
    s.key(Modifiers::CTRL, Key::W);
    assert!(s.app.finished());
}

#[test]
fn vista_previa_y_menus() {
    let mut s = Screen::new("previa");
    s.click(FIRST + vec2(0.0, view::ROW));
    s.key(Modifiers::NONE, Key::Space);
    assert!(matches!(&s.app.preview.as_ref().unwrap().content, Content::Text { lines, .. } if lines == &["x"]));
    // Lo de debajo no recibe el ratón: pulsar fuera solo la cierra.
    s.click(pos2(1250.0, 300.0));
    assert!(s.app.preview.is_none());
    s.expect("", "-");

    s.press(FIRST, PointerButton::Secondary);
    s.settle();
    assert_eq!(s.app.menu.as_ref().unwrap().0.as_ref().unwrap().kind, Kind::Folder);
    // Tercera opción: otra pestaña.
    s.click(FIRST + vec2(40.0, 6.0 + MENU_ROW * 2.5));
    assert_eq!((s.app.tabs.len(), s.places().0), (2, "a".into()));
    assert!(s.app.menu.is_none());
    s.app.apply(Action::Settings, 0.0);
    s.settle();
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.settings.is_none());
}

#[test]
fn sin_permiso_o_sin_carpeta_lo_dice() {
    use std::os::unix::fs::PermissionsExt;
    let mut s = Screen::new("permiso");
    let closed = s.root.join("a/b");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    s.app.apply(Action::Go(closed.clone()), 0.0);
    s.settle();
    let error = s.app.tab().main.error.clone();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(error.unwrap().contains("permiso"));
    s.app.apply(Action::Go(s.root.join("nada")), 0.0);
    s.settle();
    assert!(s.app.tab().main.error.as_ref().unwrap().contains("ya no existe"));
}

#[test]
fn abrir_un_archivo_lo_deja_elegido_en_su_carpeta() {
    let mut s = Screen::new("archivo");
    let root = s.root.join("a");
    fs::write(root.join("uno.txt"), "x").unwrap();
    s.app = Files::new(vec![root.join("uno.txt")], None, Config::default(), root.join(".cache"), root.join(".papelera"));
    s.settle();
    s.expect("a", "-");
    assert_eq!(s.picked(), "uno.txt");
}

/// Pulsaciones al azar por toda la ventana: nunca se rompe ni pierde el sitio.
/// Solo se pulsa donde no hay ficheros que abrir.
#[test]
fn aguanta_pulsaciones_al_azar() {
    let mut s = Screen::new("azar");
    let mut seed = 11u64;
    let mut random = |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    fs::remove_file(s.root.join("nota.txt")).unwrap();
    let keys = [Key::ArrowDown, Key::ArrowUp, Key::ArrowLeft, Key::ArrowRight, Key::Tab, Key::Home, Key::Escape, Key::Space];
    for _ in 0..1500 {
        match random(3) {
            0 => {
                let key = keys[random(keys.len() as u64) as usize];
                let event = Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
                s.frame(vec![event]);
            }
            // Fuera de la barra lateral y de la de abajo, para no salir de la carpeta de prueba.
            _ => s.press(pos2(200.0 + random(1080) as f32, 104.0 + random(700) as f32), PointerButton::Primary),
        }
        if !s.app.tab().main.dir.starts_with(&s.root) {
            s.app.apply(Action::Go(s.root.clone()), 0.0);
        }
        assert!(s.app.opening.is_empty());
        let tab = s.app.tab();
        assert_eq!(tab.side.as_ref().map(|p| &p.dir), tab.history.now().side.as_ref());
    }
    s.settle();
}

/// Mide cada fotograma a la resolución de un monitor de 1440p y guarda cómo
/// queda. `MEDIR=carpeta[:al lado] SALIDA=x.png cargo test --release -- --ignored medir --nocapture`
#[test]
#[ignore]
fn medir() {
    const SIZE: [usize; 2] = [2560, 1440];
    let Ok(dirs) = std::env::var("MEDIR") else { return };
    let (dir, side) = dirs.split_once(':').map_or((dirs.as_str(), None), |(a, b)| (a, Some(b)));
    ui_kit::Theme::preset(4).activate().unwrap();
    let start = Instant::now();
    let cache = places::xdg("XDG_CACHE_HOME", ".cache").join("thumbnails");
    let zoom = std::env::var("ZOOM").map_or(100, |z| z.parse().unwrap());
    let config = Config { zoom, ..Config::default() };
    let mut app = Files::new(vec![dir.into()], None, config, cache, "/no-hay-papelera".into());
    if let Some(side) = side {
        app.apply(Action::Enter(side.into()), 0.0);
    }
    let ctx = egui::Context::default();
    ui_kit::dark_theme(&ctx);
    let mut painter = ui_kit::Painter::default();
    let mut pixels = vec![Color32::TRANSPARENT; SIZE[0] * SIZE[1]];
    let mut frame = |app: &mut Files, events: Vec<Event>, pixels: &mut Vec<Color32>| -> f64 {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(SIZE[0] as f32, SIZE[1] as f32));
        let time = Some(start.elapsed().as_secs_f64());
        let input = RawInput { screen_rect: Some(rect), time, events, max_texture_side: Some(8192), ..Default::default() };
        let t = Instant::now();
        let out = ctx.run_ui(input, |ui| app.ui(0, ui));
        let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
        pixels.fill(Color32::TRANSPARENT);
        let mut canvas = ui_kit::Canvas { width: SIZE[0], height: SIZE[1], pixels };
        painter.paint(&mut canvas, &prims, out.textures_delta, 1.0);
        t.elapsed().as_secs_f64() * 1e3
    };
    let first = frame(&mut app, vec![], &mut pixels);
    while app.busy && start.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(5));
        frame(&mut app, vec![], &mut pixels);
    }
    let usage = fs::read_to_string("/proc/self/stat").unwrap();
    let cpu: f64 = usage.rsplit(") ").next().unwrap().split(' ').skip(11).take(2).map(|n| n.parse::<f64>().unwrap()).sum();
    println!("primero {first:.1} ms; todo a la vista {:.0} ms, CPU {:.2} s", start.elapsed().as_secs_f64() * 1e3, cpu / 100.0);
    let save = |pixels: &[Color32], end: &str| {
        let Ok(path) = std::env::var("SALIDA") else { return };
        let bytes: Vec<u8> = pixels.iter().flat_map(|p| p.to_array()).collect();
        let path = path.replace(".png", end);
        image::save_buffer(path, &bytes, SIZE[0] as u32, SIZE[1] as u32, image::ColorType::Rgba8).unwrap();
    };
    save(&pixels, ".png");
    frame(&mut app, vec![Event::PointerMoved(pos2(1000.0, 900.0))], &mut pixels);
    for (name, step) in [("quieto", 0.0), ("bajando despacio", -40.0), ("bajando deprisa", -400.0)] {
        let mut times: Vec<f64> = (0..240)
            .map(|_| {
                let next = Instant::now() + Duration::from_micros(6944);
                let wheel = Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta: vec2(0.0, step),
                    phase: TouchPhase::Move,
                    source: MouseWheelSource::Unknown,
                    modifiers: Modifiers::NONE,
                };
                let t = frame(&mut app, if step == 0.0 { vec![] } else { vec![wheel] }, &mut pixels);
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
                t
            })
            .collect();
        times.sort_by(f64::total_cmp);
        let late = times.iter().filter(|t| **t > 6.94).count();
        println!("{name:<17} mediana {:.2} ms, p95 {:.2}, peor {:.2}; tarde {late}/240", times[120], times[228], times[239]);
    }
    save(&pixels, "-abajo.png");
    let status = fs::read_to_string("/proc/self/status").unwrap();
    status.lines().filter(|l| l.starts_with("VmHWM") || l.starts_with("VmRSS")).for_each(|l| println!("{l}"));
}

#[test]
fn el_zoom_agranda_los_archivos_sin_perder_el_sitio() {
    let mut s = Screen::new("zoom");
    for n in 0..150 {
        fs::write(s.root.join(format!("foto {n:03}.jpg")), "no lo es").unwrap();
        fs::write(s.root.join(format!("t{n:03}.txt")), "x").unwrap();
    }
    s.key(Modifiers::CTRL, Key::R);
    let wheel = |s: &mut Screen, y: f32, modifiers| {
        let unit = egui::MouseWheelUnit::Point;
        let event = Event::MouseWheel { unit, delta: vec2(0.0, y), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers };
        s.frame(vec![Event::ModifiersChanged(modifiers), event]);
        s.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
        s.settle();
    };
    let top = |s: &mut Screen| s.app.tab().main.layout.unwrap().top;
    // Con el puntero en medio, ni las fotos ni la lista se van a otro sitio.
    s.app.apply(Action::Expand(false), 0.0);
    let middle = pos2(700.0, 500.0);
    let under = |s: &mut Screen| {
        // Puede caer justo entre dos fotos.
        for step in [vec2(0.0, 0.0), vec2(0.0, 12.0), vec2(12.0, 0.0)] {
            s.click(middle + step);
            if s.picked() != "-" {
                break;
            }
        }
        s.frame(vec![Event::PointerMoved(middle)]);
        s.picked()
    };
    for down in [500.0, 4000.0] {
        s.frame(vec![Event::PointerMoved(middle)]);
        wheel(&mut s, -down, Modifiers::NONE);
        for _ in 0..40 {
            s.frame(vec![]);
        }
        assert!(top(&mut s) > 400.0);
        let mut name = under(&mut s);
        for (key, zoom) in [(Key::Plus, 125), (Key::Plus, 150), (Key::Minus, 125), (Key::Minus, 100), (Key::Minus, 80), (Key::Num0, 100)] {
            s.key(Modifiers::CTRL, key);
            assert_eq!(s.app.config().zoom, zoom);
            if name.starts_with('t') {
                assert_eq!(under(&mut s), name, "{zoom}");
            } else {
                // Cambia cuántas caben: la de antes está en la fila del puntero.
                let number = |name: &str| name[5..8].parse::<i32>().unwrap();
                let now = under(&mut s);
                assert!(number(&now).abs_diff(number(&name)) < 9, "{zoom}: {name} {now}");
                name = now;
            }
        }
    }
    // La rueda, por muescas o poco a poco, y no pasa de los extremos.
    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    let before = top(&mut s);
    wheel(&mut s, 45.0, ctrl);
    assert_eq!(s.app.config().zoom, 125);
    wheel(&mut s, -20.0, ctrl);
    assert_eq!(s.app.config().zoom, 125);
    wheel(&mut s, -20.0, ctrl);
    assert_eq!(s.app.config().zoom, 100);
    assert!((top(&mut s) - before).abs() < 60.0, "con Ctrl no se desplaza");
    (0..9).for_each(|_| wheel(&mut s, 45.0, ctrl));
    assert_eq!(s.app.config().zoom, 300);
    (0..9).for_each(|_| wheel(&mut s, -45.0, ctrl));
    assert_eq!(s.app.config().zoom, 80);
    // Arriba del todo se queda arriba.
    s.key(Modifiers::NONE, Key::Home);
    s.key(Modifiers::CTRL, Key::Plus);
    assert_eq!((top(&mut s), s.app.config().zoom), (0.0, 100));
    // Con una pregunta delante, no.
    s.app.apply(Action::NewFolder, 0.0);
    s.key(Modifiers::CTRL, Key::Plus);
    assert_eq!(s.app.config().zoom, 100);
}

#[test]
fn los_ocultos_se_ven_con_ctrl_h_y_con_el_ojo() {
    let mut s = Screen::new("ocultos");
    fs::write(s.root.join(".secreto.txt"), "x").unwrap();
    s.key(Modifiers::CTRL, Key::R);
    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    let seen = |s: &mut Screen| {
        let pane = s.app.tab().active();
        pane.rows.iter().any(|i| pane.entries[*i as usize].name == ".secreto.txt")
    };
    assert!(!seen(&mut s));
    s.key(ctrl, Key::H);
    assert!(seen(&mut s) && s.app.config().hidden);
    s.key(ctrl, Key::H);
    assert!(!seen(&mut s) && !s.app.config().hidden);
    // El ojo, junto a «Miniaturas», también en una ventana estrecha.
    for (size, left) in [(WINDOW, 217.0), (vec2(560.0, 420.0), 125.0)] {
        s.size = size;
        s.settle();
        for on in [true, false] {
            s.click(pos2(size.x - left, BAR / 2.0));
            assert_eq!(seen(&mut s), on, "{size}");
        }
    }
    // Buscando, vuelve a buscar sin borrar lo escrito.
    s.key(ctrl, Key::F);
    s.frame(vec![Event::Text("secreto".into())]);
    s.settle();
    for on in [true, false] {
        s.key(ctrl, Key::H);
        assert_eq!(seen(&mut s), on);
        assert!(s.app.tab().search.as_ref().unwrap().query.text == "secreto");
    }
}

/// Guarda en `SALIDA` cómo se ve cada parte, con la carpeta de `MEDIR`.
#[test]
#[ignore]
fn capturas() {
    let (Ok(dir), Ok(out)) = (std::env::var("MEDIR"), std::env::var("SALIDA")) else { return };
    ui_kit::Theme::preset(4).activate().unwrap();
    let mut s = Screen::new("capturas");
    let cache = places::xdg("XDG_CACHE_HOME", ".cache").join("thumbnails");
    s.app = Files::new(vec![dir.clone().into()], None, Config::default(), cache, s.root.join(".papelera"));
    s.ctx = egui::Context::default();
    ui_kit::dark_theme(&s.ctx);
    s.painter = Some(ui_kit::Painter::default());
    s.settle();
    let save = |s: &mut Screen, name: &str| s.save(&format!("{out}/{name}.png"));
    let item = |name: &str| Item { path: Path::new(&dir).join(name), kind: Kind::of(name), side: false };
    for (name, times) in [("80", 1), ("150", 3), ("300", 3)] {
        (0..times).for_each(|_| s.app.apply(Action::Zoom(Some(name != "80")), 0.0));
        save(&mut s, &format!("zoom-{name}"));
        s.app.apply(Action::Enter(Path::new(&dir).join("Capturas")), 0.0);
        save(&mut s, &format!("zoom-{name}-lado"));
        s.app.apply(Action::CloseSide, 0.0);
    }
    s.app.apply(Action::Zoom(None), 0.0);
    s.app.apply(Action::NewTab(Path::new(&dir).join("Capturas")), 0.0);
    s.app.apply(Action::Tab(0), 0.0);
    s.app.apply(Action::Enter(Path::new(&dir).join("Capturas")), 0.0);
    save(&mut s, "lado");
    s.app.apply(Action::CloseSide, 0.0);
    s.app.apply(Action::Menu(item("Notas.txt"), pos2(500.0, 500.0)), 0.0);
    save(&mut s, "menu");
    s.app.apply(Action::OpenWith(Path::new(&dir).join("Notas.txt")), 0.0);
    save(&mut s, "abrir-con");
    s.key(Modifiers::NONE, Key::Escape);
    s.app.pick(&item("Atardecer.jpg"));
    s.key(Modifiers::NONE, Key::Space);
    save(&mut s, "previa");
    s.key(Modifiers::NONE, Key::Escape);
    s.app.apply(Action::Go(env!("CARGO_MANIFEST_DIR").into()), 0.0);
    s.settle();
    s.app.pick(&Item { path: Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"), kind: Kind::Code, side: false });
    s.key(Modifiers::NONE, Key::Space);
    save(&mut s, "previa-texto");
    s.key(Modifiers::NONE, Key::Escape);
    s.app.apply(Action::EditPath, 0.0);
    save(&mut s, "ruta");
    s.key(Modifiers::NONE, Key::Escape);
    s.app.apply(Action::Settings, 0.0);
    save(&mut s, "ajustes");
    s.key(Modifiers::NONE, Key::Escape);
    let (w, h) = s.app.min_size().unwrap();
    s.size = vec2(w as f32, h as f32);
    s.app.apply(Action::Go(dir.clone().into()), 0.0);
    save(&mut s, "estrecha");
    s.app.apply(Action::Enter(Path::new(&dir).join("Capturas")), 0.0);
    save(&mut s, "estrecha-lado");
    s.app.apply(Action::Settings, 0.0);
    save(&mut s, "estrecha-ajustes");
}
