use crate::{Outcome, Overlay, Pin, Settings, Shot, toolbar};
use shot_capture::Frame;
use shot_config::Config;
use ui_kit::{
    App,
    egui::{Color32, Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2},
    render_offscreen,
};

const W: usize = 1000;
const H: usize = 700;

fn overlay() -> Overlay {
    let mut pixels = Vec::with_capacity(W * H * 4);
    for y in 0..H {
        for x in 0..W {
            // Fondo claro con renglones, para ver lupa, subrayado y pixelado.
            let line = y % 24 < 10 && (x * 7 + y / 24 * 31) % 53 > 14 && x > 40;
            let v: u8 = if line { 60 } else { 235 };
            pixels.extend([v, v, v.saturating_add(10), 255]);
        }
    }
    let frame =
        Frame { name: String::new(), width: W as u32, height: H as u32, pixels, logical: [0, 0, W as i32, H as i32] };
    Overlay::new(vec![frame], &Config::default())
}

fn button(q: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos: q, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}

fn drag(from: Pos2, to: Pos2) -> Vec<Vec<Event>> {
    let mid = from + (to - from) / 2.0;
    vec![
        vec![Event::PointerMoved(from), button(from, true)],
        vec![Event::PointerMoved(mid)],
        vec![Event::PointerMoved(to)],
        vec![button(to, false)],
    ]
}

fn key(key: Key, modifiers: Modifiers) -> Vec<Vec<Event>> {
    vec![vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]]
}

fn draw_with(tool: Key, from: Pos2, to: Pos2) -> Vec<Vec<Event>> {
    [key(tool, Modifiers::NONE), drag(from, to)].concat()
}

fn snapshot(name: &str, app: &mut dyn App, size: [usize; 2], frames: Vec<Vec<Event>>) -> Vec<Color32> {
    let px = render_offscreen(app, size, [vec![vec![]], frames, vec![vec![]]].concat());
    if let Some(dir) = std::env::var_os("SNAPSHOT_DIR") {
        let bytes = px.iter().flat_map(|c| c.to_array()).collect();
        let img = image::RgbaImage::from_raw(size[0] as u32, size[1] as u32, bytes).unwrap();
        img.save(std::path::Path::new(&dir).join(format!("shot-{name}.png"))).unwrap();
    }
    px
}

fn finish(name: &str, frames: Vec<Vec<Event>>) -> Outcome {
    let mut app = overlay();
    snapshot(name, &mut app, [W, H], frames);
    app.outcome()
}

fn select() -> Vec<Vec<Event>> {
    drag(pos2(100.0, 100.0), pos2(700.0, 500.0))
}

fn pixel(s: &Shot, x: usize, y: usize) -> [u8; 3] {
    let i = (y * s.width as usize + x) * 4;
    [s.rgba[i], s.rgba[i + 1], s.rgba[i + 2]]
}

const RED: [u8; 3] = [240, 62, 62];

#[test]
fn copiar_entrega_el_recorte_exacto_sin_marcos_ni_barra() {
    let Outcome::Copy(shot) = finish("copiar", [select(), key(Key::C, Modifiers::CTRL)].concat()) else {
        panic!("debía copiar")
    };
    assert_eq!((shot.width, shot.height, shot.x, shot.y), (600, 400, 100, 100));
    assert!(shot.rgba.as_chunks::<4>().0.iter().all(|p| matches!(p, [60, 60, 70, 255] | [235, 235, 245, 255])));
}

#[test]
fn escape_cancela_y_guardar_sin_seleccion_no_hace_nada() {
    let frames = [key(Key::S, Modifiers::CTRL), key(Key::Escape, Modifiers::NONE)].concat();
    assert!(matches!(finish("cancelar", frames), Outcome::Cancel));
}

#[test]
fn se_cambia_de_tamano_y_se_mueve() {
    let frames = [
        select(),
        drag(pos2(700.0, 500.0), pos2(650.0, 450.0)),
        // Arrastrar mucho más allá del borde no saca la selección.
        drag(pos2(300.0, 300.0), pos2(-900.0, 320.0)),
        key(Key::C, Modifiers::CTRL),
    ]
    .concat();
    let Outcome::Copy(shot) = finish("mover", frames) else { panic!("debía copiar") };
    assert_eq!((shot.width, shot.height, shot.x, shot.y), (550, 350, 0, 120));
}

#[test]
fn las_figuras_salen_en_el_recorte_y_deshacer_las_quita() {
    let draw = draw_with(Key::L, pos2(200.0, 200.0), pos2(400.0, 200.0));
    let copy = key(Key::C, Modifiers::CTRL);
    let Outcome::Copy(shot) = finish("linea", [select(), draw.clone(), copy.clone()].concat()) else { panic!() };
    assert_eq!(pixel(&shot, 200, 100), RED);
    let undone = [select(), draw, key(Key::Z, Modifiers::CTRL), copy].concat();
    let Outcome::Copy(shot) = finish("deshacer", undone) else { panic!() };
    assert_ne!(pixel(&shot, 200, 100), RED);
}

#[test]
fn escribir_texto_no_activa_atajos() {
    let click = drag(pos2(200.0, 200.0), pos2(200.0, 200.0));
    // «r» y «b» son atajos de herramienta; Intro copia si no se escribe.
    let typed = vec![
        vec![
            Event::Key { key: Key::R, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE },
            Event::Text("r".into()),
        ],
        vec![Event::Text("ábñ".into())],
    ];
    let mut app = overlay();
    let frames = [select(), key(Key::T, Modifiers::NONE), click, typed, key(Key::Enter, Modifiers::NONE)].concat();
    snapshot("texto", &mut app, [W, H], frames);
    assert!(!app.finished());
    assert_eq!(app.tool, shot_editor::Tool::Text);
    snapshot("texto2", &mut app, [W, H], key(Key::Enter, Modifiers::CTRL));
    let texts: Vec<_> = app.scene.shapes().map(|s| s.kind.clone()).collect();
    assert_eq!(texts, [shot_editor::Kind::Text(shot_editor::p(200.0, 200.0), "rábñ\n".into())]);
}

#[test]
fn una_figura_dibujada_se_puede_mover_y_borrar() {
    let base = [
        select(),
        draw_with(Key::L, pos2(200.0, 200.0), pos2(400.0, 200.0)),
        key(Key::V, Modifiers::NONE),
        drag(pos2(300.0, 200.0), pos2(300.0, 300.0)),
    ]
    .concat();
    let copy = key(Key::C, Modifiers::CTRL);
    let Outcome::Copy(shot) = finish("mover-figura", [base.clone(), copy.clone()].concat()) else { panic!() };
    assert_eq!((pixel(&shot, 200, 200), pixel(&shot, 200, 100) == RED), (RED, false));
    let Outcome::Copy(shot) = finish("borrar-figura", [base, key(Key::Delete, Modifiers::NONE), copy].concat()) else {
        panic!()
    };
    assert_ne!(pixel(&shot, 200, 200), RED);
}

#[test]
fn la_barra_siempre_queda_a_la_vista() {
    let area = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1080.0));
    for sel in [
        area,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(20.0, 20.0)),
        Rect::from_min_max(pos2(1900.0, 1060.0), pos2(1920.0, 1080.0)),
        Rect::from_min_max(pos2(500.0, 10.0), pos2(900.0, 1075.0)),
    ] {
        assert!(area.contains_rect(toolbar::place(sel, area)), "{sel:?}");
    }
}

#[test]
fn todas_las_herramientas_a_la_vez() {
    let line = |x: f32, y: f32, x2: f32, y2: f32| (pos2(x, y), pos2(x2, y2));
    let mut frames = select();
    for (tool, (a, b)) in [
        (Key::P, line(130.0, 130.0, 260.0, 180.0)),
        (Key::M, line(130.0, 220.0, 400.0, 220.0)),
        (Key::A, line(300.0, 130.0, 420.0, 190.0)),
        (Key::R, line(450.0, 120.0, 560.0, 190.0)),
        (Key::E, line(580.0, 120.0, 680.0, 190.0)),
        (Key::B, line(130.0, 270.0, 380.0, 340.0)),
        (Key::N, line(450.0, 250.0, 450.0, 250.0)),
        (Key::N, line(520.0, 250.0, 520.0, 250.0)),
        (Key::T, line(420.0, 320.0, 420.0, 320.0)),
    ] {
        frames.extend(draw_with(tool, a, b));
    }
    frames.push(vec![Event::Text("Revisar esto: añadir más".into())]);
    let mut app = overlay();
    snapshot("editor", &mut app, [W, H], frames);
    assert_eq!(app.scene.shapes().count(), 8, "el texto sigue en edición");
}

#[test]
fn lupa_y_ajustes_se_dibujan() {
    let mut app = overlay();
    snapshot("lupa", &mut app, [W, H], drag(pos2(300.0, 300.0), pos2(500.0, 420.0))[..3].to_vec());
    let mut settings = Settings::new(Config::default());
    let size = [Settings::SIZE.0 as usize, Settings::SIZE.1 as usize];
    let px = snapshot("ajustes", &mut settings, size, vec![]);
    assert!(px.iter().all(|c| c.a() == 255));
}

#[test]
fn el_tamano_de_letra_se_escribe_o_se_cambia_con_flechas() {
    let mut app = overlay();
    let up = key(Key::ArrowUp, Modifiers::NONE);
    snapshot("letra", &mut app, [W, H], [select(), key(Key::T, Modifiers::NONE), up.clone(), up.clone()].concat());
    assert_eq!(app.style.text_size, 26.0);
    // Con las flechas no se mueve la selección.
    assert_eq!(app.selection.unwrap().min, pos2(100.0, 100.0));

    // Escrito en el campo, con un texto a medias: no debe acabar en la captura.
    let click = drag(pos2(200.0, 200.0), pos2(200.0, 200.0));
    let bar = toolbar::place(app.selection.unwrap(), Rect::from_min_size(Pos2::ZERO, vec2(W as f32, H as f32)));
    let field = bar.min + toolbar::SIZE_FIELD;
    let typed = vec![vec![Event::Text("7".into())], vec![Event::Text("2".into())]];
    let frames = [click, vec![vec![Event::Text("hola".into())]], drag(field, field), typed, up, vec![vec![]]].concat();
    snapshot("letra2", &mut app, [W, H], frames);
    assert_eq!((app.style.text_size, app.number.as_str()), (73.0, "73"));
    assert_eq!(app.selection.unwrap().min, pos2(100.0, 100.0));
    snapshot("letra3", &mut app, [W, H], drag(pos2(600.0, 400.0), pos2(600.0, 400.0)));
    let s = app.scene.shapes().next().unwrap();
    assert_eq!(
        (&s.kind, s.style.text_size),
        (&shot_editor::Kind::Text(shot_editor::p(200.0, 200.0), "hola".into()), 73.0)
    );
}

#[test]
fn ajustes_desde_la_barra_conservan_la_seleccion() {
    let mut app = overlay();
    let point = pos2(660.0, 568.0);
    let frames = [select(), vec![vec![], vec![]], drag(point, point)].concat();
    snapshot("barra-ajustes", &mut app, [W, H], frames);
    assert!(app.settings.is_some());
    let selected = app.selection.unwrap();
    snapshot("volver", &mut app, [W, H], key(Key::Escape, Modifiers::NONE));
    assert!(app.settings.is_none() && !app.finished());
    assert_eq!(app.selection, Some(selected));
}

#[test]
fn guardar_conserva_el_atajo_al_reabrir() {
    use std::{env, fs, process::Command};

    // El subproceso permite aislar HOME y XDG sin alterar los demás tests.
    if env::var_os("SHOT_TEST_GUARDAR").is_some() {
        return guardar_en_carpeta_aislada();
    }
    let root = env::temp_dir().join(format!("shot-settings-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let result = Command::new(env::current_exe().unwrap())
        .args(["--exact", "tests::guardar_conserva_el_atajo_al_reabrir"])
        .env("SHOT_TEST_GUARDAR", "1")
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", &root)
        .env("XDG_CURRENT_DESKTOP", "COSMIC")
        .env_remove("SNAPSHOT_DIR")
        .status();
    let saved = root.join("cosmic/com.system76.CosmicSettings.Shortcuts/custom.bak").is_file();
    fs::remove_dir_all(root).unwrap();
    assert!(result.unwrap().success() && saved);
}

fn guardar_en_carpeta_aislada() {
    use std::{env, fs};
    let root = std::path::PathBuf::from(env::var_os("XDG_CONFIG_HOME").unwrap());
    assert_eq!(root.parent(), Some(env::temp_dir().as_path()));
    assert!(root.file_name().unwrap().to_string_lossy().starts_with("shot-settings-"));
    let dir = root.join("cosmic/com.system76.CosmicSettings.Shortcuts");
    fs::create_dir_all(dir.join("v1")).unwrap();
    let custom = dir.join("v1/custom");
    let old = r#"{
        (modifiers: [Ctrl], key: "p"): Spawn("shot-rs region"),
        (modifiers: [Ctrl, Alt], key: "p"): Spawn("otra"),
        (modifiers: [Super], key: "v"): Spawn("clip-rs toggle"),
    }"#;
    fs::write(&custom, old).unwrap();
    let size = [Settings::SIZE.0 as usize, Settings::SIZE.1 as usize];
    let click = |x, y| drag(pos2(x, y), pos2(x, y));
    let mut settings = Settings::new(Config::default());
    // Añadir Alt a Ctrl+P, cambiar de pestaña y guardar desde Ventana.
    let frames = [click(340.0, 62.0), click(149.0, 171.0), click(265.0, 134.0), click(47.0, 555.0)].concat();
    snapshot("conflicto", &mut settings, size, frames);
    assert_eq!(fs::read_to_string(&custom).unwrap(), old);
    assert!(!dir.join("custom.bak").exists());
    snapshot("confirmar", &mut settings, size, click(47.0, 555.0));
    assert_eq!(fs::read_to_string(dir.join("custom.bak")).unwrap(), old);
    let new = fs::read_to_string(&custom).unwrap();
    assert!(new.contains("modifiers: [Ctrl, Alt]") && new.contains("clip-rs toggle"));
    assert!(!new.contains("otra") && !new.contains("modifiers: [Ctrl]"));
    let mut reopened = Settings::new(Config::load().unwrap());
    snapshot("reabrir", &mut reopened, size, click(47.0, 555.0));
    assert_eq!(fs::read_to_string(&custom).unwrap(), new);
    assert_eq!(fs::read_to_string(dir.join("custom.bak")).unwrap(), old);
    // Quitar Alt tras reabrir debe devolver exactamente Ctrl+P.
    let frames = [click(340.0, 62.0), click(149.0, 171.0), click(47.0, 555.0)].concat();
    snapshot("restaurar", &mut reopened, size, frames);
    let restored = fs::read_to_string(&custom).unwrap();
    assert!(restored.contains("modifiers: [Ctrl],") && restored.contains("key: \"p\""));
    assert_eq!(fs::read_to_string(dir.join("custom.bak")).unwrap(), new);
}

#[test]
fn pulsar_en_otro_monitor_no_borra_las_figuras() {
    let mut app = overlay();
    let frames = [select(), draw_with(Key::R, pos2(200.0, 200.0), pos2(300.0, 300.0))].concat();
    snapshot("otro-monitor", &mut app, [W, H], frames);
    app.opened(1, &Default::default());
    app.press(1, pos2(10.0, 10.0));
    assert!(!app.scene.is_empty() && app.selection.is_some());
}

#[test]
fn la_captura_fijada_sigue_al_raton_sin_adelantarse() {
    let shot =
        Shot { width: 50, height: 50, rgba: vec![9; 10_000], output: String::new(), x: 100, y: 100, logical: (50, 50) };
    let mut pin = Pin::new(shot);
    let moves = [12.0, 14.0, 16.0].map(|x| Event::PointerMoved(pos2(x, 10.0))).to_vec();
    render_offscreen(&mut pin, [50, 50], vec![vec![button(pos2(10.0, 10.0), true)], moves]);
    assert_eq!(pin.position(), (106, 100));
}

#[test]
fn los_ajustes_rellenan_una_ventana_mayor() {
    let px = snapshot("ajustes-grande", &mut Settings::new(Config::default()), [900, 800], vec![]);
    assert!(px.iter().all(|c| c.a() == 255));
}

#[test]
fn una_figura_a_medias_se_ve_recortada_por_la_seleccion() {
    let from = pos2(600.0, 300.0);
    let start =
        vec![vec![Event::PointerMoved(from), button(from, true)], vec![Event::PointerMoved(pos2(900.0, 300.0))]];
    let mut app = overlay();
    let plain = snapshot("sin-figura", &mut app, [W, H], select());
    let mut app = overlay();
    let px = snapshot("a-medias", &mut app, [W, H], [select(), key(Key::L, Modifiers::NONE), start].concat());
    let at = |v: &[Color32], x: usize, y: usize| v[y * W + x].to_array();
    assert_eq!(at(&px, 650, 300), [240, 62, 62, 255]);
    assert_eq!(at(&px, 800, 300), at(&plain, 800, 300));
}

#[test]
fn temas_en_ajustes_y_barra() {
    for i in 0..2 {
        ui_kit::Theme::preset(i).activate().unwrap();
        let mut app = overlay();
        snapshot(&format!("tema-{i}"), &mut app, [W, H], [select(), vec![vec![], vec![], vec![]]].concat());
        for tab in 0..4 {
            let mut settings = Settings::new(Config::default());
            settings.panel.tab = tab;
            snapshot(&format!("tema-{i}-{tab}"), &mut settings, [560, 640], vec![vec![]]);
        }
    }
}

#[test]
fn cambiar_tema_no_altera_los_pixeles_ni_la_anotacion() {
    let render = |i| {
        ui_kit::Theme::preset(i).activate().unwrap();
        let events =
            [select(), draw_with(Key::R, pos2(170., 170.), pos2(360., 350.)), key(Key::C, Modifiers::CTRL)].concat();
        let Outcome::Copy(shot) = finish(&format!("anotacion-{i}"), events) else { panic!("faltan los píxeles") };
        shot.rgba
    };
    assert_eq!(render(0), render(1));
}
