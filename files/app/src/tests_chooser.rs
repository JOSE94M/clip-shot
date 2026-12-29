use super::*;
use crate::{
    portal::{Answer, Choice, Filter, Mode, Request},
    thumbs::uri,
};

impl Screen {
    /// La ventana de elegir, en la carpeta de siempre: `a/` y `nota.txt`.
    fn choosing(name: &str, request: Request) -> Self {
        let mut s = Self::new(name);
        s.start(request);
        s
    }

    fn start(&mut self, request: Request) {
        let request = Request { folder: request.folder.or(Some(uri(&self.root))), ..request };
        self.app = Files::choosing(request, Config::default(), self.root.join(".cache"), self.root.join(".papelera")).0;
        self.settle();
    }

    fn type_in(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.into())]);
        self.settle();
    }

    /// Lo que se devuelve, desde la carpeta de la prueba. Nada si sigue abierta.
    fn answer(&mut self) -> Option<Vec<String>> {
        let answer = self.app.answer()?;
        assert!(self.app.finished());
        let start = uri(&self.root) + "/";
        Some(answer.uris.iter().map(|u| u.strip_prefix(&start).unwrap_or("").to_string()).collect())
    }

    fn names(&mut self) -> Vec<String> {
        self.settle();
        let pane = &self.app.tab().main;
        (0..pane.len()).filter_map(|i| pane.at(i)).map(|e| e.name.clone()).collect()
    }
}

const NOTE: Pos2 = pos2(FIRST.x, FIRST.y + view::ROW);

fn list(names: &[&str]) -> Option<Vec<String>> {
    Some(names.iter().map(|n| n.to_string()).collect())
}

fn filter(name: &str, globs: &[&str], mimes: &[&str]) -> Filter {
    let all = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
    Filter { name: name.into(), globs: all(globs), mimes: all(mimes) }
}

#[test]
fn doble_clic_e_intro_devuelven_el_archivo_en_vez_de_abrirlo() {
    let mut s = Screen::choosing("elegir", Request::default());
    s.double(NOTE);
    assert!(s.app.opening.is_empty());
    assert_eq!(s.answer(), list(&["nota.txt"]));

    s.start(Request::default());
    s.key(Modifiers::NONE, Key::End);
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(s.answer(), list(&["nota.txt"]));

    // En una carpeta se entra; sin nada elegido, se dice.
    s.start(Request::default());
    s.key(Modifiers::NONE, Key::ArrowDown);
    s.key(Modifiers::NONE, Key::Enter);
    s.expect("a", "-");
    s.key(Modifiers::CTRL, Key::Enter);
    assert!(s.answer().is_none() && s.app.notice.is_some() && !s.app.finished());
    // Esc cancela.
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.answer().is_none() && s.app.finished());
}

#[test]
fn varios_solo_si_la_aplicacion_los_admite() {
    let mut s = Screen::choosing("varios", Request::default());
    fs::write(s.root.join("otra.txt"), "x").unwrap();
    for (multiple, expected) in [(false, list(&["otra.txt"])), (true, list(&["nota.txt", "otra.txt"]))] {
        s.start(Request { multiple, ..Default::default() });
        s.key(Modifiers::CTRL, Key::A);
        assert_eq!(s.app.tab().main.chosen.len(), if multiple { 3 } else { 0 });
        s.key(Modifiers::NONE, Key::End);
        s.key(Modifiers::SHIFT, Key::ArrowUp);
        if !multiple {
            s.key(Modifiers::NONE, Key::ArrowDown);
        }
        s.key(Modifiers::CTRL, Key::Enter);
        assert_eq!(s.answer(), expected);
    }
}

#[test]
fn elegir_una_carpeta() {
    let mut s = Screen::choosing("carpeta", Request { mode: Mode::Folders, ..Default::default() });
    // Los archivos no salen, y sin elegir nada vale la que se ve.
    assert_eq!(s.names(), ["a"]);
    s.key(Modifiers::CTRL, Key::Enter);
    let answer = s.app.answer().unwrap();
    assert_eq!(answer.uris, [uri(&s.root)]);

    s.start(Request { mode: Mode::Folders, ..Default::default() });
    s.click(FIRST);
    s.click(FIRST_SIDE);
    s.expect("a", "a/b");
    s.key(Modifiers::CTRL, Key::Enter);
    assert_eq!(s.answer(), list(&["a/b"]));
}

#[test]
fn el_filtro_esconde_lo_demas_tambien_al_buscar() {
    let filters = vec![filter("Imágenes", &["*.[pP][nN][gG]", "*.jpg"], &[]), filter("Notas", &["nota*"], &[])];
    let mut s = Screen::choosing("filtro", Request::default());
    for name in ["una.PNG", "dos.jpg", "nota.png.txt"] {
        fs::write(s.root.join(name), "x").unwrap();
    }
    s.app.config.tiles = false;
    s.start(Request { filters: filters.clone(), ..Default::default() });
    let mut names = s.names();
    names.sort();
    assert_eq!(names, ["a", "dos.jpg", "una.PNG"]);
    s.key(Modifiers::CTRL, Key::F);
    s.type_in("nota");
    assert_eq!(s.app.tab().search.as_ref().unwrap().pane.len(), 0);

    s.start(Request { filters, filter: 1, ..Default::default() });
    assert_eq!(s.names(), ["a", "nota.png.txt", "nota.txt"]);
    s.key(Modifiers::NONE, Key::End);
    s.key(Modifiers::NONE, Key::Enter);
    // Se dice con cuál se ha elegido.
    assert_eq!(s.app.answer().unwrap().filter, Some(1));
}

#[test]
fn guardar_escribe_el_nombre_y_avisa_antes_de_sustituir() {
    let save = |name: &str| Request { mode: Mode::Save, name: name.into(), ..Default::default() };
    let none = Modifiers::NONE;
    let mut s = Screen::choosing("guardar", save("informe.pdf"));
    // El nombre ya tiene el teclado, y se cambia sin tocar la terminación.
    s.type_in("mayo");
    s.key(none, Key::Enter);
    assert_eq!(s.answer(), list(&["mayo.pdf"]));

    s.start(save("nota.txt"));
    // Tener pulsado Intro lo pregunta, pero no lo confirma.
    let enter = |pressed| Event::Key { key: Key::Enter, physical_key: None, pressed, repeat: false, modifiers: none };
    (0..5).for_each(|_| s.frame(vec![enter(true)]));
    s.frame(vec![enter(false)]);
    assert!(matches!(s.app.dialog, Some(Dialog::Replace { .. })) && !s.app.finished());
    s.key(none, Key::Escape);
    assert!(s.app.dialog.is_none() && !s.app.finished());
    s.key(Modifiers::CTRL, Key::Enter);
    s.key(none, Key::Enter);
    assert_eq!(s.answer(), list(&["nota.txt"]));
    assert_eq!(fs::read_to_string(s.root.join("nota.txt")).unwrap(), "x", "aquí no se toca");

    // Al pulsar en un archivo se toma su nombre; al abrir una carpeta, se guarda en ella.
    s.start(save("x.txt"));
    s.click(NOTE);
    assert_eq!(s.app.chooser.as_ref().unwrap().name, "nota.txt");
    s.click(FIRST);
    s.key(Modifiers::CTRL, Key::Enter);
    assert_eq!(s.answer(), list(&["a/nota.txt"]));

    // Lo que no puede ser no sale de la ventana.
    for name in ["", "a", "x/y", ".."] {
        s.start(save(name));
        s.key(Modifiers::CTRL, Key::Enter);
        assert!(s.answer().is_none() && s.app.notice.is_some() && s.app.dialog.is_none(), "{name}");
    }
}

#[test]
fn guardar_varios_no_pisa_nada_y_una_carpeta_nueva_se_usa() {
    let names = ["nota.txt", "nota.txt", "b"].map(String::from).to_vec();
    let mut s = Screen::choosing("guardar-varios", Request { mode: Mode::SaveAll, names, ..Default::default() });
    s.key(Modifiers::CTRL, Key::Enter);
    assert_eq!(s.answer(), list(&["nota%20(2).txt", "nota%20(3).txt", "b"]).map(|v| v.into_iter().map(|n| n.replace("%28", "(").replace("%29", ")")).collect()));

    s.start(Request { mode: Mode::Save, name: "x".into(), ..Default::default() });
    s.app.apply(Action::NewFolder, 0.0);
    s.settle();
    s.key(Modifiers::NONE, Key::Enter);
    let limit = Instant::now() + Duration::from_secs(5);
    while s.places().0 != "Carpeta nueva" && Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(5));
        s.settle();
    }
    s.key(Modifiers::CTRL, Key::Enter);
    assert_eq!(s.answer(), list(&["Carpeta%20nueva/x"]));
}

#[test]
fn al_elegir_no_se_puede_tocar_nada() {
    let mut s = Screen::choosing("sin-tocar", Request { multiple: true, ..Default::default() });
    s.key(Modifiers::NONE, Key::End);
    for (modifiers, key) in [(Modifiers::NONE, Key::Delete), (Modifiers::SHIFT, Key::Delete), (Modifiers::NONE, Key::F2), (Modifiers::CTRL, Key::X), (Modifiers::CTRL, Key::V)] {
        s.key(modifiers, key);
        assert!(s.app.dialog.is_none() && s.app.jobs.list.is_empty() && s.app.paste_to.is_none(), "{key:?}");
    }
    assert!(s.root.join("nota.txt").is_file());
    let item = Item { path: s.root.join("nota.txt"), kind: Kind::Text, side: false };
    for item in [None, Some(item)] {
        assert!(s.app.options(item).iter().all(|(_, _, action)| !chooser::is_forbidden(action)));
    }
}

#[test]
fn lo_que_pregunta_la_aplicacion_se_contesta() {
    let options = vec![("u".into(), "UTF-8".into()), ("l".into(), "Latin-1".into())];
    let choices = vec![
        Choice { id: "cod".into(), name: "Codificación".into(), value: String::new(), options },
        Choice { id: "copia".into(), name: "Hacer una copia".into(), value: "true".into(), options: vec![] },
    ];
    let mut s = Screen::choosing("preguntas", Request { mode: Mode::Save, name: "x".into(), choices, ..Default::default() });
    s.key(Modifiers::CTRL, Key::Enter);
    let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
    let expected = Answer { uris: vec![uri(&s.root.join("x"))], filter: None, choices: vec![pair("cod", "u"), pair("copia", "true")] };
    assert_eq!(s.app.answer(), Some(expected));
}

/// Para mirarlas: `SALIDA=<carpeta> cargo test capturas_de_elegir -- --ignored`.
#[test]
#[ignore]
fn capturas_de_elegir() {
    let out = std::env::var("SALIDA").unwrap();
    let filters = vec![filter("Imágenes", &["*.png", "*.jpg"], &[]), filter("Documentos", &["*.pdf", "*.txt"], &[])];
    let options = vec![("u".into(), "UTF-8".into()), ("l".into(), "Latin-1".into())];
    let choices = vec![
        Choice { id: "c".into(), name: "Codificación".into(), value: "u".into(), options },
        Choice { id: "b".into(), name: "Hacer una copia".into(), value: "true".into(), options: vec![] },
    ];
    let mut s = Screen::new("capturas-elegir");
    for (i, name) in ["playa", "monte", "gato"].iter().enumerate() {
        image::RgbImage::from_fn(300, 200, |x, y| image::Rgb([x as u8, y as u8, 70 * i as u8])).save(s.root.join(format!("{name}.png"))).unwrap();
    }
    fs::write(s.root.join("informe.pdf"), "x").unwrap();
    let requests = [
        ("abrir", Request { filters: filters.clone(), filter: 2, multiple: true, accept: "Subir".into(), ..Default::default() }),
        ("carpeta", Request { mode: Mode::Folders, ..Default::default() }),
        ("guardar", Request { mode: Mode::Save, name: "informe de mayo.pdf".into(), filters, filter: 1, choices, ..Default::default() }),
    ];
    s.size = vec2(CHOOSER_SIZE.0 as f32, CHOOSER_SIZE.1 as f32);
    for (name, request) in requests {
        s.start(request);
        s.ctx = egui::Context::default();
        ui_kit::dark_theme(&s.ctx);
        s.painter = Some(ui_kit::Painter::default());
        s.settle();
        s.key(Modifiers::NONE, Key::End);
        s.save(&format!("{out}/{name}.png"));
    }
    s.app.chooser.as_mut().unwrap().name = "informe.pdf".into();
    s.key(Modifiers::CTRL, Key::Enter);
    s.save(&format!("{out}/sustituir.png"));
}
