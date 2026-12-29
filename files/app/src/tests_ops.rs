//! Lo que modifica archivos: siempre en la carpeta temporal de cada prueba y
//! con una papelera propia dentro de ella.

use super::*;
use files_ops::Decision;
use std::os::unix::fs::PermissionsExt;

const NONE: Modifiers = Modifiers::NONE;
const CTRL: Modifiers = Modifiers::CTRL;
const SHIFT: Modifiers = Modifiers::SHIFT;
const ALL: &str = "1.txt=1 2.txt=2 3.txt=3 4.txt=4";

impl Screen {
    /// Una carpeta «a» y los archivos 1.txt a 4.txt, con su número dentro.
    fn with_files(name: &str) -> Self {
        let mut s = Self::new(name);
        fs::rename(s.root.join("nota.txt"), s.root.join("1.txt")).unwrap();
        for i in 1..=4 {
            fs::write(s.root.join(format!("{i}.txt")), i.to_string()).unwrap();
        }
        s.key(CTRL, Key::R);
        s
    }

    fn click_with(&mut self, modifiers: Modifiers, pos: Pos2) {
        self.frame(vec![Event::ModifiersChanged(modifiers)]);
        self.click(pos);
        self.frame(vec![Event::ModifiersChanged(NONE)]);
    }

    fn write(&mut self, text: &str) {
        self.frame(vec![]);
        self.frame(vec![Event::Text(text.into())]);
        self.settle();
    }

    fn chosen(&mut self) -> Vec<String> {
        self.app.tab().active().selection().map(|e| e.name.clone()).collect()
    }

    /// Los archivos de la carpeta de prueba, menos lo que empieza por punto.
    fn tree(&self) -> String {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
            for e in fs::read_dir(dir).unwrap().flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')) {
                if e.file_type().unwrap().is_dir() {
                    walk(&e.path(), root, out);
                } else {
                    let path = e.path();
                    out.push(format!("{}={}", path.strip_prefix(root).unwrap().display(), fs::read_to_string(&path).unwrap()));
                }
            }
        }
        let mut out = vec![];
        walk(&self.root, &self.root, &mut out);
        out.sort();
        out.join(" ")
    }

    /// Elementos y fichas de la papelera de la prueba.
    fn trashed(&self) -> (usize, usize) {
        let count = |d: &str| fs::read_dir(self.root.join(".papelera").join(d)).map_or(0, |d| d.count());
        (count("files"), count("info"))
    }

    fn pick(&mut self, name: &str) {
        let path = self.root.join(name);
        self.app.tab().active().pick(path);
        self.settle();
    }

    fn visit(&mut self, name: &str) {
        self.app.apply(Action::Go(self.root.join(name)), 0.0);
        self.settle();
    }

    /// Pulsa un botón del diálogo que mide `size`, saltando los de su derecha.
    fn press_button(&mut self, size: egui::Vec2, skipped: f32) {
        let corner = (WINDOW + size) / 2.0;
        self.click(pos2(corner.x - 20.0 - skipped - 20.0, corner.y - 39.0));
    }

    fn notice(&self) -> &str {
        self.app.notice.as_deref().unwrap_or("")
    }
}

#[test]
fn seleccion_con_raton_y_teclado() {
    let mut s = Screen::with_files("seleccion");
    let row = |n: f32| FIRST + vec2(0.0, view::ROW * n);
    s.click(row(1.0));
    s.click_with(CTRL, row(3.0));
    assert_eq!(s.chosen(), ["1.txt", "3.txt"]);
    // Ctrl sobre una carpeta la elige, no la abre.
    s.click_with(CTRL, row(0.0));
    s.expect("", "-");
    s.click_with(CTRL, row(1.0));
    assert_eq!(s.chosen(), ["a", "3.txt"]);
    s.click(row(2.0));
    s.click_with(SHIFT, row(4.0));
    assert_eq!(s.chosen(), ["2.txt", "3.txt", "4.txt"]);
    s.click_with(SHIFT, row(1.0));
    assert_eq!(s.chosen(), ["1.txt", "2.txt"]);
    s.key(SHIFT, Key::ArrowUp);
    assert_eq!(s.chosen(), ["a", "1.txt", "2.txt"]);
    s.key(NONE, Key::ArrowDown);
    assert_eq!(s.chosen(), ["1.txt"]);
    // Lo que deja de verse deja de contar.
    fs::write(s.root.join(".oculto"), "x").unwrap();
    s.key(CTRL, Key::R);
    s.key(CTRL, Key::H);
    s.key(CTRL, Key::A);
    assert!(s.chosen().contains(&".oculto".into()));
    s.key(CTRL, Key::H);
    assert_eq!(s.chosen().len(), 5);
    // El menú sobre algo elegido vale para todos; en lo vacío se suelta todo.
    s.press(row(2.0), PointerButton::Secondary);
    s.settle();
    assert_eq!(s.chosen().len(), 5);
    s.key(NONE, Key::Escape);
    s.click(row(8.0));
    assert!(s.chosen().is_empty());
}

#[test]
fn copiar_cortar_y_pegar() {
    let mut s = Screen::with_files("pegar");
    s.pick("1.txt");
    s.key(SHIFT, Key::ArrowDown);
    s.key(CTRL, Key::C);
    // En la misma carpeta, otro igual sin preguntar.
    s.key(CTRL, Key::V);
    assert_eq!(s.tree(), "1 (2).txt=1 1.txt=1 2 (2).txt=2 2.txt=2 3.txt=3 4.txt=4");
    assert_eq!(s.chosen(), ["1 (2).txt", "2 (2).txt"]);
    s.key(CTRL, Key::Z);
    assert_eq!(s.tree(), ALL);

    // Cortar y pegar en la de al lado, que tiene el teclado.
    s.pick("3.txt");
    s.key(CTRL, Key::X);
    assert!(s.notice().contains("para mover"));
    s.click(FIRST);
    s.click(FIRST_SIDE + vec2(0.0, 300.0));
    assert!(s.app.tab().on_side);
    s.key(CTRL, Key::V);
    assert_eq!(s.tree(), "1.txt=1 2.txt=2 4.txt=4 a/3.txt=3");
    assert_eq!(s.chosen(), ["3.txt"]);
    assert!(s.kept.is_empty());
    s.key(CTRL, Key::V);
    assert_eq!(s.notice(), "No hay archivos copiados.");
    s.key(CTRL, Key::Z);
    assert_eq!(s.tree(), ALL);
    s.key(CTRL, Key::Z);
    assert_eq!(s.notice(), "No hay nada que deshacer.");
}

#[test]
fn una_carpeta_no_se_pega_dentro_de_si_misma() {
    let mut s = Screen::with_files("dentro");
    s.click(FIRST);
    s.key(CTRL, Key::C);
    s.app.look_at(true);
    s.key(CTRL, Key::V);
    assert_eq!(s.app.jobs.list[0].failure.as_ref().unwrap().left, 0);
    s.key(NONE, Key::Escape);
    assert!(s.app.jobs.list.is_empty() && !s.app.is_asking());
    assert_eq!(s.tree(), ALL);
}

#[test]
fn crear_y_cambiar_nombres() {
    let mut s = Screen::with_files("nombres");
    s.key(CTRL | SHIFT, Key::N);
    s.write("Viaje");
    s.key(NONE, Key::Enter);
    assert!(s.root.join("Viaje").is_dir());
    assert_eq!(s.picked(), "Viaje");
    // Lo elegido al abrir es el nombre sin la extensión.
    s.pick("1.txt");
    s.key(NONE, Key::F2);
    s.write("uno");
    s.key(NONE, Key::Enter);
    assert_eq!((s.tree().as_str(), s.picked().as_str()), ("2.txt=2 3.txt=3 4.txt=4 uno.txt=1", "uno.txt"));
    // Nunca pisa otro: lo dice y sigue preguntando.
    for (name, why) in [("2", "Ya hay"), ("a/b", "«/»")] {
        s.key(NONE, Key::F2);
        s.write(name);
        s.key(NONE, Key::Enter);
        assert!(matches!(&s.app.dialog, Some(Dialog::Name { error, .. }) if error.contains(why)), "{name}");
        s.key(NONE, Key::Escape);
        assert!(s.app.dialog.is_none());
    }
    // Mientras se escribe, Supr es del texto.
    s.key(NONE, Key::F2);
    s.key(NONE, Key::Delete);
    s.key(NONE, Key::Escape);
    assert_eq!(s.trashed(), (0, 0));
    s.key(CTRL, Key::Z);
    s.key(CTRL, Key::Z);
    assert_eq!(s.tree(), ALL);
    assert!(!s.root.join("Viaje").exists());
}

#[test]
fn papelera_restaurar_y_borrar_para_siempre() {
    let mut s = Screen::with_files("papelera");
    s.pick("2.txt");
    s.key(SHIFT, Key::ArrowDown);
    s.key(NONE, Key::Delete);
    assert_eq!((s.tree().as_str(), s.trashed()), ("1.txt=1 4.txt=4", (2, 2)));
    // El teclado sigue por el siguiente.
    assert_eq!(s.picked(), "4.txt");
    s.key(CTRL, Key::Z);
    assert_eq!((s.tree().as_str(), s.trashed()), (ALL, (0, 0)));

    // La carpeta abierta al lado se cierra al tirarla.
    s.click(FIRST);
    s.key(NONE, Key::Delete);
    s.expect("", "-");
    s.pick("1.txt");
    s.key(NONE, Key::Delete);
    assert_eq!(s.trashed(), (2, 2));
    s.visit(".papelera/files");
    // Dentro no se crea ni se pega nada.
    s.key(CTRL | SHIFT, Key::N);
    assert!(s.app.dialog.is_none() && s.notice().contains("papelera"));
    s.pick(".papelera/files/1.txt");
    s.app.apply(Action::Restore, 0.0);
    s.settle();
    assert_eq!((s.tree().as_str(), s.trashed()), (ALL, (1, 1)));
    // Ahí, Supr es para siempre: pregunta y se lleva también la ficha.
    s.pick(".papelera/files/a");
    s.key(NONE, Key::Delete);
    assert!(matches!(&s.app.dialog, Some(Dialog::Delete { paths, .. }) if paths.len() == 1));
    s.key(NONE, Key::Enter);
    assert_eq!((s.trashed(), s.notice()), ((0, 0), "1 elemento borrado"));

    // Fuera, solo con Mayús y nunca sin confirmar.
    s.visit("");
    s.pick("4.txt");
    s.key(SHIFT, Key::Delete);
    s.key(NONE, Key::Escape);
    assert_eq!(s.tree(), ALL);
    s.key(SHIFT, Key::Delete);
    s.key(NONE, Key::Enter);
    assert_eq!((s.tree().as_str(), s.trashed()), ("1.txt=1 2.txt=2 3.txt=3", (0, 0)));
}

#[test]
fn lo_borrado_de_la_papelera_no_se_retiene() {
    let mut s = Screen::with_files("retener");
    s.pick("1.txt");
    s.key(NONE, Key::Delete);
    assert!(s.app.jobs.can_undo());
    // Otro programa la vacía.
    fs::remove_file(s.root.join(".papelera/files/1.txt")).unwrap();
    let limit = Instant::now() + Duration::from_secs(5);
    while s.app.jobs.can_undo() && Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(10));
        s.frame(vec![]);
    }
    assert!(!s.app.jobs.can_undo());
}

/// Copia 1, 2 y 3 en «a», donde ya hay otros con esos nombres.
fn conflicts(name: &str) -> Screen {
    let mut s = Screen::with_files(name);
    for i in 1..=3 {
        fs::write(s.root.join(format!("a/{i}.txt")), "viejo").unwrap();
    }
    let paths = (1..=3).map(|i| s.root.join(format!("{i}.txt"))).collect();
    s.app.paste(s.root.join("a"), paths, false);
    s.settle();
    s
}

#[test]
fn los_conflictos_se_preguntan_uno_a_uno() {
    let mut s = conflicts("conflictos");
    for choice in [Decision::Skip, Decision::KeepBoth, Decision::Replace] {
        assert!(s.app.is_asking() && s.app.jobs.list[0].conflict.is_some());
        s.app.jobs.list[0].resolve(choice, false);
        s.settle();
    }
    assert!(!s.app.is_asking() && s.app.jobs.list.is_empty());
    assert_eq!(s.tree(), format!("{ALL} a/1.txt=viejo a/2 (2).txt=2 a/2.txt=viejo a/3.txt=3"));
    assert_eq!(s.notice(), "2 elementos copiados, 1 sin tocar · Ctrl+Z lo deshace");
    s.key(CTRL, Key::Z);
    assert_eq!(s.tree(), format!("{ALL} a/1.txt=viejo a/2.txt=viejo a/3.txt=viejo"));
}

#[test]
fn los_botones_del_conflicto_hacen_lo_que_dicen() {
    let old = "a/1.txt=viejo a/2.txt=viejo a/3.txt=viejo";
    let new = "a/1.txt=1 a/2.txt=2 a/3.txt=3";
    let both = "a/1 (2).txt=1 a/1.txt=viejo a/2 (2).txt=2 a/2.txt=viejo a/3 (2).txt=3 a/3.txt=viejo";
    // De derecha a izquierda, con «lo mismo con los demás» marcado.
    for (skipped, expected) in [(0.0, both), (168.0, new), (272.0, old), (364.0, old)] {
        let mut s = conflicts(&format!("botones{skipped}"));
        s.app.same_for_all = true;
        s.press_button(vec2(600.0, 296.0), skipped);
        assert!(!s.app.is_asking(), "{skipped}");
        assert_eq!((skipped, s.tree()), (skipped, format!("{ALL} {expected}")));
    }
}

#[test]
fn tras_un_fallo_se_puede_seguir_con_el_resto() {
    let mut s = Screen::with_files("fallo");
    let closed = s.root.join("2.txt");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    let paths = (1..=4).map(|i| s.root.join(format!("{i}.txt"))).collect();
    s.app.paste(s.root.join("a"), paths, false);
    s.settle();
    let failure = s.app.jobs.list[0].failure.as_ref().unwrap();
    assert_eq!((failure.why.as_str(), failure.left), ("no tienes permiso", 2));
    assert!(failure.path.ends_with("2.txt"));
    s.app.jobs.go_on(0).unwrap();
    s.settle();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(s.tree(), format!("{ALL} a/1.txt=1 a/3.txt=3 a/4.txt=4"));
    // Las dos partes se deshacen juntas.
    s.key(CTRL, Key::Z);
    assert_eq!(s.tree(), ALL);
}

#[test]
fn cerrar_con_algo_en_marcha_pregunta() {
    let size = vec2(520.0, 216.0);
    let mut s = conflicts("cerrar");
    assert!(!s.app.close());
    s.settle();
    assert!(matches!(s.app.dialog, Some(Dialog::Closing { leaving: None })));
    s.press_button(size, 0.0);
    assert!(s.app.dialog.is_none() && !s.app.finished() && s.app.jobs.list[0].conflict.is_some());
    s.app.apply(Action::CloseTab(0), 0.0);
    s.settle();
    s.press_button(size, 92.0);
    assert!(s.app.finished());
    let names = fs::read_dir(s.root.join("a")).unwrap().flatten().map(|e| e.file_name());
    assert!(names.into_iter().all(|n| !n.to_string_lossy().starts_with('.')));
    assert!(Screen::with_files("cerrar-sin-nada").app.close());
}

#[test]
fn buscar_encuentra_parecidos_y_lleva_a_ellos() {
    let mut s = Screen::new("buscar");
    for name in ["a/b/Factura luz.pdf", "a/b/c/factura agua.pdf", "a/otra.txt"] {
        fs::write(s.root.join(name), "x").unwrap();
    }
    s.key(CTRL, Key::F);
    s.write("facutra");
    let mut found = s.app.tab().active().entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
    found.sort();
    assert_eq!(found, ["Factura luz.pdf", "factura agua.pdf"]);
    // Con las flechas se recorren sin dejar de escribir.
    let first = s.picked();
    s.key(NONE, Key::ArrowDown);
    assert_ne!(s.picked(), first);
    s.write(" agua");
    assert_eq!((s.picked().as_str(), s.app.tab().active().len()), ("factura agua.pdf", 1));
    // Supr es del texto mientras se escribe en él.
    s.key(NONE, Key::Delete);
    assert_eq!(s.trashed(), (0, 0));
    // Tras pulsar un resultado, las teclas ya son de los archivos.
    s.click(pos2(600.0, FIRST.y + 38.0));
    s.key(NONE, Key::Delete);
    assert_eq!((s.trashed(), s.app.tab().active().len()), ((1, 1), 0));
    s.key(CTRL, Key::Z);
    assert_eq!(s.trashed(), (0, 0));
    s.app.apply(Action::Reveal(s.root.join("a/b/Factura luz.pdf")), 0.0);
    s.settle();
    s.expect("a/b", "-");
    assert_eq!(s.picked(), "Factura luz.pdf");
    // Esc cierra la búsqueda, e Intro entra en la carpeta encontrada.
    s.visit("");
    s.key(CTRL, Key::F);
    s.key(NONE, Key::Escape);
    assert!(s.app.tab().search.is_none());
    s.key(CTRL, Key::F);
    s.write("d");
    s.key(NONE, Key::Enter);
    s.expect("a/b/c/d", "-");
}

#[test]
fn buscar_por_tipo_y_con_expresiones() {
    let mut s = Screen::new("buscar-tipo");
    for name in ["a/IMG_1.jpg", "a/b/img_22.PNG", "a/b/imagen.txt", "a/b/c/tema.mp3", "a/lista.pdf"] {
        fs::write(s.root.join(name), "x").unwrap();
    }
    let found = |s: &mut Screen| {
        let mut names: Vec<_> = s.app.tab().active().entries.iter().map(|e| e.name.clone()).collect();
        names.sort();
        names.join(" ")
    };
    // Los botones están bajo el campo, en el orden de `FILTERS`.
    let filter = |s: &mut Screen, name: &str| {
        let i = FILTERS.iter().position(|(n, _)| *n == name).unwrap();
        let at = s.ctx.read_response(egui::Id::unique(("tipo", i))).unwrap().rect.center();
        s.click(at);
        s.settle();
    };
    s.key(CTRL, Key::F);
    // Sin escribir nada, todo lo de ese tipo.
    filter(&mut s, "Imágenes");
    assert_eq!(found(&mut s), "IMG_1.jpg img_22.PNG");
    // Se puede seguir escribiendo sin volver al campo.
    s.write("22");
    assert_eq!(found(&mut s), "img_22.PNG");
    filter(&mut s, "Música");
    assert_eq!(found(&mut s), "");
    s.key(CTRL | Modifiers::COMMAND, Key::A);
    s.write("tmea");
    assert_eq!(found(&mut s), "tema.mp3");
    // Pulsar el mismo lo quita.
    filter(&mut s, "Música");
    s.key(CTRL | Modifiers::COMMAND, Key::A);
    s.key(Modifiers::ALT, Key::R);
    s.write(r"^img_\d+\.");
    assert_eq!(found(&mut s), "IMG_1.jpg img_22.PNG");
    s.write("(");
    assert_eq!(found(&mut s), "");
    assert_eq!(s.app.tab().active().empty, "La expresión está a medias o mal escrita.");
    s.write("jpg)$");
    assert_eq!(found(&mut s), "IMG_1.jpg");
    // Sin el modo, es texto normal.
    s.key(Modifiers::ALT, Key::R);
    assert_eq!(found(&mut s), "");
    s.key(CTRL | Modifiers::COMMAND, Key::A);
    s.key(NONE, Key::Backspace);
    filter(&mut s, "Documentos");
    assert_eq!(found(&mut s), "imagen.txt lista.pdf nota.txt");
    filter(&mut s, "Carpetas");
    assert_eq!(found(&mut s), "a b c d");
}

/// Lee todos los discos: `--ignored buscar_en_todo`.
#[test]
#[ignore]
fn buscar_en_todo_el_equipo_y_volver() {
    let mut s = Screen::with_files("buscar-todo");
    let ready = |s: &mut Screen| {
        let start = Instant::now();
        while s.app.busy && start.elapsed() < Duration::from_secs(40) {
            s.frame(vec![]);
            std::thread::sleep(Duration::from_millis(10));
        }
        s.settle();
    };
    s.key(CTRL, Key::F);
    s.write("passwd");
    assert_eq!(s.app.tab().active().len(), 0);
    // Sin soltar el texto, en todo el equipo; y otra vez, solo aquí.
    let keys = CTRL | SHIFT;
    let press = Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: keys };
    s.frame(vec![Event::ModifiersChanged(keys), press.clone()]);
    s.frame(vec![Event::ModifiersChanged(NONE)]);
    ready(&mut s);
    let found: Vec<_> = s.app.tab().active().entries.iter().map(|e| e.path.clone()).collect();
    assert!(found.contains(&"/etc/passwd".into()), "{found:?}");
    assert!(!found.iter().any(|p| ["/proc", "/sys", "/run"].iter().any(|up| p.starts_with(up))));
    if let Ok(out) = std::env::var("SALIDA") {
        s.painter = Some(ui_kit::Painter::default());
        s.ctx = egui::Context::default();
        ui_kit::dark_theme(&s.ctx);
        s.save(&format!("{out}/todo.png"));
    }
    s.frame(vec![Event::ModifiersChanged(keys), press]);
    s.frame(vec![Event::ModifiersChanged(NONE)]);
    ready(&mut s);
    let root = s.root.clone();
    let search = s.app.tab().search.as_ref().unwrap();
    assert_eq!((search.whole, search.query.text.as_str(), search.pane.len()), (false, "passwd", 0));
    assert_eq!(search.pane.dir, root.canonicalize().unwrap());
}

/// Guarda en `SALIDA` cómo se ve lo que pregunta la ventana.
#[test]
#[ignore]
fn capturas_de_operaciones() {
    let Ok(out) = std::env::var("SALIDA") else { return };
    ui_kit::Theme::preset(4).activate().unwrap();
    let mut s = conflicts("capturas-operaciones");
    s.ctx = egui::Context::default();
    ui_kit::dark_theme(&s.ctx);
    s.painter = Some(ui_kit::Painter::default());
    let save = |s: &mut Screen, name: &str| s.save(&format!("{out}/{name}.png"));
    std::thread::sleep(Duration::from_millis(350));
    save(&mut s, "conflicto");
    s.app.close();
    save(&mut s, "cerrar");
    s.key(NONE, Key::Escape);
    s.key(NONE, Key::Escape);
    fs::set_permissions(s.root.join("2.txt"), fs::Permissions::from_mode(0o000)).unwrap();
    let paths = [2, 4].map(|i| s.root.join(format!("{i}.txt"))).to_vec();
    s.app.paste(s.root.join("a/b"), paths, false);
    save(&mut s, "fallo");
    s.key(NONE, Key::Escape);
    s.pick("1.txt");
    s.key(SHIFT, Key::PageDown);
    s.app.apply(Action::Clip { cut: false }, 0.0);
    save(&mut s, "varios");
    let row = |n: f32| FIRST + vec2(0.0, view::ROW * n);
    let drag = s.pull(row(2.0));
    s.app.clipboard.carry(Some(s.over(&drag, row(0.0) + vec2(60.0, 4.0))));
    s.frame(vec![]);
    s.frame(vec![]);
    save(&mut s, "soltar");
    s.app.clipboard.carry(None);
    let (w, h) = (drag.size.x as usize, drag.size.y as usize);
    let ctx = egui::Context::default();
    ui_kit::dark_theme(&ctx);
    let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, drag.size)), ..Default::default() };
    let drawn = ctx.run_ui(input, |ui| (drag.paint)(ui));
    let prims = ctx.tessellate(drawn.shapes, drawn.pixels_per_point);
    let mut pixels = vec![Color32::TRANSPARENT; w * h];
    ui_kit::Painter::default().paint(&mut ui_kit::Canvas { width: w, height: h, pixels: &mut pixels }, &prims, drawn.textures_delta, 1.0);
    let bytes: Vec<u8> = pixels.iter().flat_map(|p| p.to_array()).collect();
    image::save_buffer(format!("{out}/chip.png"), &bytes, w as u32, h as u32, image::ColorType::Rgba8).unwrap();
    s.key(SHIFT, Key::Delete);
    save(&mut s, "borrar");
    s.key(NONE, Key::Escape);
    s.pick("1.txt");
    s.key(NONE, Key::F2);
    save(&mut s, "nombre");
    s.key(NONE, Key::Escape);
    s.app.apply(Action::Properties, 0.0);
    save(&mut s, "propiedades");
    s.key(NONE, Key::Escape);
    s.app.apply(Action::Compress, 0.0);
    save(&mut s, "comprimir");
    s.key(NONE, Key::Escape);
    let item = Item { path: s.root.join("1.txt"), kind: Kind::Text, side: false };
    s.app.apply(Action::Menu(item, pos2(560.0, 300.0)), 0.0);
    save(&mut s, "menu-archivo");
    s.app.apply(Action::MenuHere { side: false, at: pos2(560.0, 500.0) }, 0.0);
    save(&mut s, "menu-carpeta");
    s.key(NONE, Key::Escape);
    s.app.apply(Action::OpenWith(s.root.join("1.txt")), 0.0);
    save(&mut s, "abrir-con");
    s.frame(vec![Event::PointerMoved(pos2(640.0, 440.0))]);
    for _ in 0..12 {
        let delta = vec2(0.0, -60.0);
        let (unit, phase, source) = (MouseWheelUnit::Point, TouchPhase::Move, MouseWheelSource::Unknown);
        s.frame(vec![Event::MouseWheel { unit, delta, phase, source, modifiers: NONE }]);
    }
    save(&mut s, "abrir-con-abajo");
    s.key(NONE, Key::Escape);
    s.key(CTRL, Key::F);
    s.write("txt");
    save(&mut s, "buscar");
    s.app.apply(Action::SearchFilter(5), 0.0);
    s.app.apply(Action::SearchRegex, 0.0);
    s.key(CTRL | Modifiers::COMMAND, Key::A);
    s.write(r"^\d\.txt$");
    save(&mut s, "buscar-filtro");
    s.key(NONE, Key::Escape);
    let (w, h) = s.app.min_size().unwrap();
    s.size = vec2(w as f32, h as f32);
    s.key(CTRL, Key::F);
    s.write("txt");
    save(&mut s, "estrecha-buscar");
    s.key(NONE, Key::Escape);
    s.app.jobs.list.clear();
    let paths = [1, 3].map(|i| s.root.join(format!("{i}.txt"))).to_vec();
    s.app.paste(s.root.join("a"), paths, false);
    s.settle();
    std::thread::sleep(Duration::from_millis(350));
    save(&mut s, "estrecha-conflicto");
}

/// Con algo abierto en él, un USB no se puede expulsar. `USB` es un disco
/// montado bajo /run/media, por ejemplo con `bwrap --tmpfs`.
#[test]
#[ignore]
fn no_deja_nada_abierto_en_un_usb() {
    let Some(usb) = std::env::var_os("USB").map(PathBuf::from) else { return };
    assert!(places::disks().contains(&usb));
    let mut s = Screen::with_files("usb");
    let open = || {
        let links = fs::read_dir("/proc/self/fd").unwrap().flatten().filter_map(|e| fs::read_link(e.path()).ok());
        links.filter(|p| p.starts_with(&usb)).count()
    };
    let from = [1, 2].map(|i| s.root.join(format!("{i}.txt"))).to_vec();
    s.app.paste(usb.clone(), from.clone(), false);
    s.settle();
    assert_eq!((s.app.jobs.can_undo(), open()), (true, 0));
    s.key(CTRL, Key::Z);
    assert!(!usb.join("1.txt").exists());
    s.app.paste(usb.clone(), from, true);
    s.settle();
    assert!(usb.join("1.txt").exists() && !s.root.join("1.txt").exists());
    assert_eq!((s.app.jobs.can_undo(), open()), (false, 0));
    // Su papelera está en el propio disco.
    s.app.start(What::Trash, vec![Operation::Trash(usb.join("1.txt"))]);
    s.settle();
    assert!(!usb.join("1.txt").exists() && !s.root.join(".papelera/files/1.txt").exists());
    assert_eq!((s.app.jobs.can_undo(), open()), (false, 0));
}

#[test]
fn el_progreso_avanza_y_la_pausa_lo_detiene() {
    let mut s = Screen::with_files("progreso");
    fs::write(s.root.join("grande.bin"), vec![7u8; 200 << 20]).unwrap();
    s.app.paste(s.root.join("a"), vec![s.root.join("grande.bin")], false);
    let (mut seen, mut paused) = (vec![0.0], false);
    while s.app.jobs.running().next().is_some() {
        s.frame(vec![]);
        let Some(job) = s.app.jobs.list.first_mut() else { break };
        seen.push(job.fraction());
        if !paused && job.fraction() > 0.0 {
            paused = true;
            job.toggle_pause();
            // El bloque que tuviera entre manos sí lo termina.
            std::thread::sleep(Duration::from_millis(150));
            s.frame(vec![]);
            let (before, title) = (s.app.jobs.list[0].fraction(), s.app.jobs.list[0].title());
            std::thread::sleep(Duration::from_millis(150));
            s.frame(vec![]);
            assert_eq!((s.app.jobs.list[0].fraction(), title.as_str()), (before, "En pausa «grande.bin»"));
            assert!(before < 1.0 && !s.app.jobs.is_moving());
            s.app.jobs.list[0].toggle_pause();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    s.settle();
    assert!(paused && seen.is_sorted(), "{seen:?}");
    assert_eq!(fs::metadata(s.root.join("a/grande.bin")).unwrap().len(), 200 << 20);
}

/// Lo que hace el escritorio mientras se arrastra algo.
impl Screen {
    /// Tira de lo que hay en `from` hasta que se empieza a arrastrar.
    fn pull(&mut self, from: Pos2) -> ui_kit::Drag {
        let button = |pressed| Event::PointerButton { pos: from, button: PointerButton::Primary, pressed, modifiers: NONE };
        self.time += 1.0;
        self.frame(vec![Event::PointerMoved(from), button(true)]);
        self.frame(vec![Event::PointerMoved(from + vec2(5.0, 0.0))]);
        assert!(self.app.clipboard.told().0.is_none(), "un temblor no arrastra");
        self.frame(vec![Event::PointerMoved(from + vec2(30.0, 4.0))]);
        let drag = self.app.clipboard.told().0.expect("no se arrastra nada");
        self.frame(vec![button(false), Event::PointerGone]);
        self.settle();
        drag
    }

    fn over(&self, drag: &ui_kit::Drag, pos: Pos2) -> ui_kit::Over {
        let data = drag.formats.iter().find(|(mime, _)| mime == jobs::LISTS[1]).cloned().map(Arc::new);
        ui_kit::Over { pos, can_copy: true, can_move: drag.can_move, data, dropped: None }
    }

    /// Lo lleva a `to` y lo suelta. Devuelve lo que decía el pie al pasar.
    fn drop_at(&mut self, drag: &ui_kit::Drag, to: Pos2, keys: Modifiers) -> String {
        self.frame(vec![Event::ModifiersChanged(keys)]);
        let mut over = self.over(drag, to);
        self.app.clipboard.carry(Some(over.clone()));
        self.frame(vec![]);
        let said = self.app.landing.clone().unwrap_or_default();
        if let (_, Some(answer), _) = self.app.clipboard.told() {
            over.dropped = Some(answer.act);
            self.app.clipboard.carry(Some(over));
            self.frame(vec![]);
            assert_eq!(self.app.clipboard.told().2, Some(true));
        } else {
            self.app.clipboard.carry(None);
        }
        self.frame(vec![Event::ModifiersChanged(NONE)]);
        self.settle();
        assert_eq!(self.app.landing, None);
        said
    }
}

#[test]
fn arrastrar_mueve_copia_y_se_deshace() {
    let mut s = Screen::with_files("arrastrar");
    let row = |n: f32| FIRST + vec2(0.0, view::ROW * n);
    // A una carpeta de la lista, sin abrirla ni cambiar lo elegido.
    let drag = s.pull(row(2.0));
    s.expect("", "-");
    assert_eq!(s.drop_at(&drag, row(0.0), NONE), "Suelta para mover 1 elemento a «a»");
    assert_eq!(s.tree(), "1.txt=1 3.txt=3 4.txt=4 a/2.txt=2");
    s.key(CTRL, Key::Z);
    assert_eq!(s.tree(), ALL);

    // Con Ctrl se copia, y la de al lado sigue abierta al tirar de otra cosa.
    s.click(row(0.0));
    s.expect("", "a");
    let drag = s.pull(row(1.0));
    s.expect("", "a");
    let empty = FIRST_SIDE + vec2(0.0, 400.0);
    assert_eq!(s.drop_at(&drag, empty, CTRL), "Suelta para copiar 1 elemento en «a»");
    assert_eq!(s.tree(), "1.txt=1 2.txt=2 3.txt=3 4.txt=4 a/1.txt=1");
    // De la de al lado a la principal: ya hay uno igual y pregunta.
    let drag = s.pull(FIRST_SIDE + vec2(0.0, view::ROW));
    s.drop_at(&drag, row(8.0), NONE);
    assert!(s.app.jobs.list.iter().any(|j| j.conflict.is_some()));
    s.app.jobs.list[0].resolve(Decision::Skip, false);
    s.settle();
    assert_eq!(s.tree(), "1.txt=1 2.txt=2 3.txt=3 4.txt=4 a/1.txt=1");
    s.key(NONE, Key::Escape);

    // Varios elegidos van juntos; sobre un archivo cuenta la carpeta en la que está.
    s.click(row(2.0));
    s.click_with(SHIFT, row(4.0));
    let drag = s.pull(row(3.0));
    assert_eq!(s.chosen().len(), 3);
    assert_eq!(s.drop_at(&drag, row(1.0), NONE), "Aquí no se puede soltar.");
    assert_eq!(s.drop_at(&drag, row(1.0), CTRL), format!("Suelta para copiar 3 elementos en «{}»", s.root.file_name().unwrap().display()));
    assert_eq!(fs::read_dir(&s.root).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("(2)")).count(), 3);
}

#[test]
fn arrastrar_no_hace_disparates() {
    let mut s = Screen::with_files("arrastrar-mal");
    let row = |n: f32| FIRST + vec2(0.0, view::ROW * n);
    // Una carpeta, ni sobre sí misma ni dentro de ella.
    let drag = s.pull(row(0.0));
    s.expect("", "-");
    s.click(row(0.0));
    for to in [row(0.0), FIRST_SIDE, FIRST_SIDE + vec2(0.0, 300.0)] {
        assert_eq!(s.drop_at(&drag, to, CTRL), "Aquí no se puede soltar.");
    }
    // Lo que no son archivos, y con una pregunta a la vista.
    let web = ui_kit::Drag { formats: vec![(jobs::LISTS[1].into(), "https://a.b/c\r\n".into())], ..s.pull(row(1.0)) };
    assert_eq!(s.drop_at(&web, row(0.0), NONE), "Solo se pueden soltar archivos.");
    s.key(NONE, Key::Escape);
    let drag = s.pull(row(1.0));
    s.app.apply(Action::NewFolder, 0.0);
    s.settle();
    assert_eq!(s.drop_at(&drag, row(0.0), NONE), "Aquí no se puede soltar.");
    s.key(NONE, Key::Escape);
    assert_eq!(s.tree(), ALL);

    // Lo que se empieza a arrastrar con Ctrl no se mueve, vaya donde vaya.
    s.frame(vec![Event::ModifiersChanged(CTRL)]);
    assert!(!s.pull(row(1.0)).can_move);
    s.frame(vec![Event::ModifiersChanged(NONE)]);
    assert!(s.pull(row(1.0)).can_move);
    // Lo que solo se deja copiar no se mueve, ni se repite donde ya está.
    let only = ui_kit::Drag { can_move: false, ..s.pull(row(1.0)) };
    assert_eq!(s.drop_at(&only, row(8.0), NONE), "Aquí no se puede soltar.");
    assert_eq!(s.drop_at(&only, row(0.0), SHIFT), "Suelta para copiar 1 elemento en «a»");
    assert_eq!(s.tree(), format!("{ALL} a/1.txt=1"));
}

#[test]
fn arrastrar_a_la_papelera_y_a_la_ruta() {
    let mut s = Screen::with_files("arrastrar-tirar");
    let row = |n: f32| FIRST + vec2(0.0, view::ROW * n);
    let files = s.root.join(".papelera/files");
    // La papelera, como si fuera el primer sitio de la barra lateral.
    s.app.places[0].path = files.clone();
    let drag = s.pull(row(1.0));
    let place = pos2(80.0, BAR + 10.0 + 22.0);
    assert_eq!(s.drop_at(&drag, place, NONE), "Suelta para tirar 1 elemento a la papelera");
    assert_eq!((s.tree().contains("1.txt"), s.trashed()), (false, (1, 1)));
    // De la papelera solo se saca una copia: la ficha sigue sirviendo.
    s.app.apply(Action::Go(files), 0.0);
    s.settle();
    let drag = s.pull(row(0.0));
    assert!(!drag.can_move);
    s.app.places[0].path = s.root.join("a");
    s.drop_at(&drag, place, NONE);
    assert_eq!((s.tree(), s.trashed()), ("2.txt=2 3.txt=3 4.txt=4 a/1.txt=1".into(), (1, 1)));

    // A una carpeta de más arriba, por la ruta de la cabecera.
    s.visit("a");
    let name = s.root.file_name().unwrap().to_string_lossy().into_owned();
    let drag = s.pull(row(1.0));
    let y = BAR + HEAD / 2.0;
    let found = (240..700).step_by(6).map(|x| pos2(x as f32, y)).find(|at| {
        s.app.clipboard.carry(Some(s.over(&drag, *at)));
        s.frame(vec![]);
        s.app.landing.as_ref().is_some_and(|l| l.ends_with(&format!("a «{name}»")))
    });
    s.app.clipboard.carry(None);
    s.drop_at(&drag, found.expect("la ruta no acepta nada"), NONE);
    assert_eq!(s.tree(), "1.txt=1 2.txt=2 3.txt=3 4.txt=4");
}

#[test]
fn arrastrando_al_borde_la_lista_avanza_y_se_para() {
    let mut s = Screen::with_files("arrastrar-borde");
    for i in 0..80 {
        fs::create_dir(s.root.join(format!("d{i:02}"))).unwrap();
    }
    s.key(CTRL, Key::R);
    let drag = ui_kit::Drag { formats: jobs::to_drag(&[s.root.join("1.txt")]), ..s.pull(FIRST) };
    let bottom = pos2(300.0, WINDOW.y - BAR - 6.0);
    let top = pos2(300.0, BAR + HEAD + view::TITLES + 6.0);
    // Abajo del todo están los archivos; arriba, la primera carpeta.
    for (at, said) in [(bottom, "Aquí no se puede soltar."), (top, "Suelta para mover 1 elemento a «a»")] {
        s.app.clipboard.carry(Some(s.over(&drag, at)));
        s.frame(vec![]);
        assert_ne!(s.app.landing.as_deref(), Some(said));
        (0..3000).for_each(|_| s.frame(vec![]));
        // Llegada al final, deja de pedir fotogramas.
        assert!(!s.ctx.has_requested_repaint(), "no para: {said}");
        assert_eq!(s.app.landing.as_deref(), Some(said));
    }
}

#[test]
fn extraer_deja_elegido_lo_extraido() {
    let mut s = Screen::with_files("extraer");
    fs::write(s.root.join("a/x"), "x").unwrap();
    let run = |args: &[&str]| assert!(std::process::Command::new("7z").args(args).current_dir(&s.root).status().unwrap().success());
    run(&["a", "-bso0", "dos.zip", "a", "1.txt"]);
    run(&["a", "-bso0", "uno.7z", "a"]);
    s.key(CTRL, Key::R);
    let item = |s: &Screen, name: &str| Item { path: s.root.join(name), kind: Kind::Archive, side: false };
    let has = |s: &mut Screen, name: &str| {
        let item = item(s, name);
        s.app.options(Some(item)).iter().any(|(name, ..)| *name == "Extraer aquí")
    };
    s.pick("1.txt");
    assert!(!has(&mut s, "1.txt"));
    s.pick("dos.zip");
    assert!(has(&mut s, "dos.zip"));
    s.app.apply(Action::Extract, 0.0);
    s.settle();
    assert_eq!(s.notice(), "Extraído en «dos».");
    assert_eq!(s.chosen(), ["dos"]);
    // Dentro de una carpeta que ya existe no se mezcla.
    s.pick("uno.7z");
    s.app.apply(Action::Extract, 0.0);
    assert!(!s.app.close(), "no se cierra a medias");
    s.key(NONE, Key::Escape);
    s.settle();
    assert_eq!(s.chosen(), ["a (2)"]);
    assert_eq!(fs::read_to_string(s.root.join("a (2)/x")).unwrap(), "x");
    // Un fallo se dice y no deja nada.
    fs::write(s.root.join("roto.zip"), "nada").unwrap();
    s.key(CTRL, Key::R);
    s.pick("roto.zip");
    s.app.apply(Action::Extract, 0.0);
    s.settle();
    assert!(s.notice().contains("dañado"), "{}", s.notice());
}

#[test]
fn comprimir_pregunta_el_nombre_y_deja_elegido_el_archivo() {
    let mut s = Screen::with_files("comprimir");
    fs::write(s.root.join("1.zip"), "ya estaba").unwrap();
    s.key(CTRL, Key::R);
    s.pick("1.txt");
    let item = Item { path: s.root.join("1.txt"), kind: Kind::Text, side: false };
    assert!(s.app.options(Some(item)).iter().any(|(name, ..)| *name == "Comprimir…"));
    s.app.apply(Action::Compress, 0.0);
    s.settle();
    // El nombre propuesto está libre; uno cogido no se acepta.
    assert!(matches!(&s.app.dialog, Some(Dialog::Pack { text, .. }) if text == "1 (2)"));
    s.write("1");
    s.key(NONE, Key::Enter);
    assert!(matches!(&s.app.dialog, Some(Dialog::Pack { error, .. }) if error.contains("Ya hay algo")));
    s.write("copia.zip");
    s.key(NONE, Key::Enter);
    s.settle();
    assert_eq!(s.notice(), "Comprimido en «copia.zip».");
    assert_eq!(s.chosen(), ["copia.zip"]);
    // Varios a la vez, con otro formato, y vuelven a salir.
    s.key(SHIFT, Key::PageUp);
    let many = s.chosen().len();
    assert!(many > 2);
    s.app.apply(Action::Compress, 0.0);
    s.settle();
    let Some(Dialog::Pack { format, .. }) = &mut s.app.dialog else { panic!() };
    *format = crate::pack::Format::TarGz;
    s.write("todo");
    s.key(NONE, Key::Enter);
    s.settle();
    s.expect("", "-");
    assert_eq!(s.chosen(), ["todo.tar.gz"]);
    s.app.apply(Action::Extract, 0.0);
    s.settle();
    assert_eq!(s.chosen(), ["todo"]);
    assert_eq!(fs::read_dir(s.root.join("todo")).unwrap().count(), many);
    assert_eq!(fs::read_to_string(s.root.join("1.zip")).unwrap(), "ya estaba");
    // Lo que no se puede leer se dice y no deja nada a medias.
    fs::set_permissions(s.root.join("2.txt"), fs::Permissions::from_mode(0o000)).unwrap();
    s.pick("2.txt");
    s.app.apply(Action::Compress, 0.0);
    s.settle();
    s.key(NONE, Key::Enter);
    s.settle();
    assert_eq!(s.notice(), "No se puede leer «2.txt».");
    assert!(!s.root.join("2.zip").exists());
    s.app.apply(Action::Compress, 0.0);
    s.settle();
    s.key(NONE, Key::Escape);
    assert!(s.app.dialog.is_none() && s.app.extracting.is_empty());
}

#[test]
fn expulsar_espera_a_las_copias_y_sale_del_disco() {
    let mut s = Screen::with_files("expulsar");
    let disk = s.root.join("a");
    fs::write(s.root.join("grande.bin"), vec![7u8; 100 << 20]).unwrap();
    s.app.apply(Action::NewTab(disk.join("b")), 0.0);
    s.app.apply(Action::Tab(0), 0.0);
    s.app.apply(Action::Enter(disk.clone()), 0.0);
    s.app.paste(disk.join("b"), vec![s.root.join("grande.bin")], false);
    s.app.jobs.list[0].toggle_pause();
    s.app.ejecting.push(Ejecting::disks(vec![Volume::fake("MI USB", Some(disk.clone()))]));
    for _ in 0..5 {
        s.frame(vec![]);
    }
    assert_eq!(s.notice(), "«MI USB» se expulsará al terminar lo que está en marcha.");
    assert!(s.app.ejecting[0].result.is_none() && s.app.tab().side.is_some());
    s.app.jobs.list[0].toggle_pause();
    s.settle();
    // La copia ha llegado entera, y ya no se mira nada de ese disco.
    assert_eq!(fs::metadata(disk.join("b/grande.bin")).unwrap().len(), 100 << 20);
    assert!(s.app.tabs.iter_mut().flat_map(Tab::panes).all(|p| !p.dir.starts_with(&disk)));
    assert_eq!((s.app.current, s.app.ejecting.len()), (0, 0));
    // Para UDisks2 no existe: se dice, y no que ya se pueda quitar.
    assert!(s.notice().starts_with("No se ha podido expulsar «MI USB»: "), "{}", s.notice());
}

fn show_disks(s: &mut Screen) {
    let usb = Volume::fake("Fotos de la boda de Ana", Some("/run/media/ana/x".into()));
    let place = |volume: Volume, first| Location {
        name: volume.name.clone(),
        icon: look::DISK,
        path: volume.mount.clone().unwrap_or_default(),
        first,
        volume: Some(volume),
        share: None,
    };
    s.app.places = vec![place(usb, false), place(Volume::fake("Disco de 29,8 GB", None), false)];
    s.settle();
}

#[test]
fn los_discos_se_abren_y_se_expulsan_con_un_clic() {
    let mut s = Screen::with_files("clic-discos");
    let start = s.app.tab().main.dir.clone();
    show_disks(&mut s);
    // El botón está dentro de la fila: pulsarlo no abre el disco.
    s.click(pos2(166.0, 88.0));
    assert_eq!(s.notice(), "«Fotos de la boda de Ana» ya no está conectado.");
    assert_eq!(s.app.tab().main.dir, start);
    show_disks(&mut s);
    s.click(pos2(100.0, 134.0));
    assert!(s.notice().starts_with("No se ha podido abrir: "), "{}", s.notice());
    assert_eq!(s.app.tab().main.dir, start);
    show_disks(&mut s);
    s.click(pos2(100.0, 88.0));
    assert_eq!(s.app.tab().main.dir, Path::new("/run/media/ana/x"));
}

/// Guarda en `SALIDA` los discos en la barra lateral y las miniaturas de `MEDIR`.
#[test]
#[ignore]
fn capturas_de_discos() {
    let (Ok(dir), Ok(out)) = (std::env::var("MEDIR"), std::env::var("SALIDA")) else { return };
    let mut s = Screen::with_files("discos");
    s.painter = Some(ui_kit::Painter::default());
    s.ctx = egui::Context::default();
    ui_kit::dark_theme(&s.ctx);
    s.app.apply(Action::Go(dir.clone().into()), 0.0);
    s.settle();
    show_disks(&mut s);
    s.app.notice = Some("Ya puedes quitar «Fotos de la boda de Ana».".into());
    let start = Instant::now();
    while s.app.busy && start.elapsed() < Duration::from_secs(30) {
        s.frame(vec![]);
        std::thread::sleep(Duration::from_millis(5));
    }
    s.save(&format!("{out}/discos.png"));
    for name in ["pagina.pdf", "video.mp4"] {
        s.app.pick(&Item { path: Path::new(&dir).join(name), kind: Kind::of(name), side: false });
        s.key(NONE, Key::Space);
        s.save(&format!("{out}/previa-{name}.png"));
        s.key(NONE, Key::Escape);
    }
}

/// Con una carpeta SFTP conectada en un GVfs aparte: `RED` es dónde está, y
/// `SERVIDOR`, el proceso que la sirve, que aquí se congela a ratos. Sirve los
/// archivos de este mismo equipo, así que solo se toca la carpeta de la prueba.
#[test]
#[ignore]
fn una_red_caida_no_para_la_ventana() {
    let (Ok(red), Ok(server)) = (std::env::var("RED"), std::env::var("SERVIDOR")) else { return };
    let signal = |what: &str| assert!(std::process::Command::new("kill").arg(what).args(server.split_whitespace()).status().unwrap().success());
    // Fotogramas durante un rato, hasta que se cumpla; devuelve si se cumplió y lo que tardó el peor.
    let run = |s: &mut Screen, seconds: f64, until: &dyn Fn(&mut Files) -> bool| {
        let (start, mut worst) = (Instant::now(), 0.0f64);
        while start.elapsed().as_secs_f64() < seconds {
            let t = Instant::now();
            s.frame(vec![]);
            worst = worst.max(t.elapsed().as_secs_f64());
            if until(&mut s.app) {
                return (true, worst);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        (false, worst)
    };
    let mut s = Screen::with_files("red");
    let place = s.app.places.iter().position(|l| l.icon == look::NETWORK).expect("sale en la barra lateral");
    assert_eq!((s.app.places[place].name.as_str(), s.app.places[place].path.as_path()), ("prueba (ana)", Path::new(&red)));
    image::RgbImage::from_pixel(900, 600, image::Rgb([200, 30, 30])).save(s.root.join("a/foto.jpg")).unwrap();
    image::RgbImage::from_pixel(900, 600, image::Rgb([200, 30, 30])).save(s.root.join("local.jpg")).unwrap();
    let there = PathBuf::from(format!("{red}{}", s.root.display()));

    // Con la red bien, como cualquier carpeta.
    s.app.apply(Action::Go(there.clone()), 0.0);
    s.settle();
    let names = |app: &mut Files| app.tab().main.entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
    assert!(s.app.tab().main.remote && names(&mut s.app).contains(&"1.txt".to_string()));
    s.app.paste(there.join("a"), vec![there.join("1.txt"), s.root.join("2.txt")], false);
    s.settle();
    assert!(s.root.join("a/1.txt").exists() && s.root.join("a/2.txt").exists(), "{}", s.notice());
    s.app.paste(there.clone(), vec![there.join("a/1.txt")], false);
    s.settle();
    println!("pegar donde ya hay: conflicto={}", s.app.jobs.list.iter().any(|j| j.conflict.is_some()));
    s.key(NONE, Key::Escape);
    s.app.start(What::Move, vec![Operation::Move { from: there.join("a/2.txt"), to: there.join("a/b/2.txt") }]);
    s.settle();
    println!("mover: {:?}", s.app.jobs.list.iter().find_map(|j| j.failure.as_ref().map(|f| f.why.clone())));
    assert!(s.root.join("a/b/2.txt").exists() && !s.root.join("a/2.txt").exists());
    s.app.start(What::Rename, vec![Operation::Rename { from: there.join("3.txt"), to: there.join("tres.txt") }]);
    s.app.start(What::Create, vec![Operation::CreateDir(there.join("nueva"))]);
    s.settle();
    println!("crear y cambiar nombre: {:?}", s.app.jobs.list.iter().map(|j| j.failure.as_ref().map(|f| f.why.clone())).collect::<Vec<_>>());
    // Aunque la red no avise, lo hecho desde aquí se ve.
    assert!(run(&mut s, 5.0, &|app| names(app).contains(&"tres.txt".into()) && names(app).contains(&"nueva".into())).0, "{:?}", names(&mut s.app));
    s.app.start(What::Trash, vec![Operation::Trash(there.join("tres.txt"))]);
    run(&mut s, 2.0, &|app| app.jobs.list.iter().any(|j| j.failure.is_some()));
    println!("papelera: {:?}", s.app.jobs.list.iter().find_map(|j| j.failure.as_ref().map(|f| f.why.clone())));
    s.key(NONE, Key::Escape);
    s.app.start(What::Delete, vec![Operation::Delete(there.join("tres.txt"))]);
    s.settle();
    assert!(!s.root.join("tres.txt").exists());
    s.key(CTRL, Key::F);
    s.write("fotto");
    assert_eq!(s.picked(), "foto.jpg");
    s.key(NONE, Key::Escape);
    s.app.apply(Action::Go(there.join("a")), 0.0);
    let photo = there.join("a/foto.jpg");
    let made = |app: &mut Files, path: &Path| app.thumbs.has(path);
    assert!(run(&mut s, 5.0, &|app| made(app, &photo)).0, "miniatura de red");

    // El servidor deja de contestar.
    s.app.apply(Action::NewTab(there.clone()), 0.0);
    s.settle();
    signal("-STOP");
    let mut worst = vec![];
    let mut act = |s: &mut Screen, what: &'static str, action: Action| {
        let t = Instant::now();
        s.app.apply(action, 0.0);
        let took = t.elapsed().as_secs_f64();
        worst.push((what, took.max(run(s, 0.3, &|_| false).1)));
    };
    act(&mut s, "recargar", Action::Reload);
    act(&mut s, "entrar", Action::Enter(there.join("a")));
    act(&mut s, "nueva pestaña", Action::NewTab(there.join("a/b")));
    act(&mut s, "carpeta nueva", Action::NewFolder);
    s.app.dialog = None;
    act(&mut s, "buscar", Action::Search);
    act(&mut s, "cerrar búsqueda", Action::CloseSearch);
    act(&mut s, "abrir con", Action::OpenWith(there.join("1.txt")));
    s.app.choice = None;
    act(&mut s, "ir", Action::Go(there.join("a/b/c")));
    s.app.dialog = Some(Dialog::properties(vec![there.join("1.txt")], &s.app.waker));
    act(&mut s, "propiedades", Action::Reload);
    s.app.dialog = None;
    s.app.paste(there.clone(), vec![s.root.join("local.jpg")], false);
    act(&mut s, "pegar", Action::Reload);
    println!("peor fotograma con la red caída: {worst:.3?}");
    assert!(worst.iter().all(|(_, t)| *t < 0.45));
    assert!(worst.iter().filter(|(_, t)| *t > 0.25).count() <= 2, "solo se espera una vez");
    // Lo local sigue como siempre, con sus miniaturas.
    s.app.apply(Action::NewTab(s.root.clone()), 0.0);
    let local = s.root.join("local.jpg");
    assert!(run(&mut s, 3.0, &|app| made(app, &local)).0, "miniatura local");
    // Y se dice qué pasa.
    s.app.apply(Action::Tab(1), 0.0);
    s.app.apply(Action::Go(there.join("a/b")), 0.0);
    run(&mut s, 5.5, &|_| false);
    if let Ok(out) = std::env::var("SALIDA") {
        s.painter = Some(ui_kit::Painter::default());
        s.ctx = egui::Context::default();
        ui_kit::dark_theme(&s.ctx);
        run(&mut s, 0.1, &|_| false);
        let bytes: Vec<u8> = s.pixels.iter().flat_map(|p| p.to_array()).collect();
        image::save_buffer(format!("{out}/caida.png"), &bytes, s.size.x as u32, s.size.y as u32, image::ColorType::Rgba8).unwrap();
    }
    assert!(!s.app.tab().main.listed);
    // Al volver, se abre sola y la copia acaba.
    signal("-CONT");
    let copied = s.root.join("local.jpg");
    assert!(run(&mut s, 10.0, &|app| app.tab().main.listed).0, "se abre sola");
    println!("tras volver: {:?}, copia intacta {}", names(&mut s.app), copied.exists());
    s.key(NONE, Key::Escape);
    s.app.jobs.list.clear();

    // Caída otra vez, se puede desconectar.
    signal("-STOP");
    let share = s.app.places[place].share.clone().unwrap();
    s.app.apply(Action::Disconnect(share), 0.0);
    let start = Instant::now();
    let (done, worst) = run(&mut s, 40.0, &|app| app.ejecting.is_empty());
    println!("desconectar caída: {done} en {:.1?}, peor {worst:.3}: {}", start.elapsed(), s.notice());
    assert!(done && worst < 0.45);
    assert!(run(&mut s, 5.0, &|app| !app.places.iter().any(|l| l.icon == look::NETWORK)).0, "ya no sale");
    signal("-CONT");
}

#[test]
fn mostrar_en_la_carpeta() {
    let root = crate::test_dir("ventana-mostrar");
    fs::create_dir_all(root.join("a/b")).unwrap();
    for name in ["1.txt", "2.txt", "a/3.txt"] {
        fs::write(root.join(name), "x").unwrap();
    }
    let open = |paths: &[&str], how| {
        let mut s = Screen::at(root.clone(), root.clone());
        let paths = paths.iter().map(|p| root.join(p)).collect();
        s.app = Files::new(paths, how, Config::default(), root.join(".cache"), root.join(".papelera"));
        s.settle();
        s
    };
    let seen = |s: &mut Screen| {
        let mut out = vec![];
        for i in (0..s.app.tabs.len()).rev() {
            s.app.select(i);
            s.settle();
            let tab = s.app.tab();
            let mut names: Vec<_> = tab.active().selection().map(|e| e.name.clone()).collect();
            names.sort();
            out.push((tab.main.dir.strip_prefix(&root).unwrap().to_string_lossy().into_owned(), names.join(" ")));
        }
        out.reverse();
        out
    };
    let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
    // Varias cosas: una pestaña por carpeta, con todo lo suyo elegido.
    let mut s = open(&["1.txt", "a/3.txt", "2.txt", "a"], Some(crate::SELECT));
    assert_eq!(s.app.current, 0);
    assert_eq!(seen(&mut s), vec![pair("", "1.txt 2.txt a"), pair("a", "3.txt")]);
    std::mem::forget(s);
    // Una carpeta se elige en la suya, o se abre.
    let mut s = open(&["a"], Some(crate::SELECT));
    assert_eq!(s.app.current, 0);
    assert_eq!(seen(&mut s), vec![pair("", "a")]);
    std::mem::forget(s);
    let mut s = open(&["a", "a/b"], None);
    assert_eq!(s.app.current, 0);
    assert_eq!(seen(&mut s), vec![pair("a", ""), pair("a/b", "")]);
    std::mem::forget(s);
    let s = open(&["1.txt"], Some(crate::PROPERTIES));
    assert!(s.app.dialog.is_some());
}

/// Cambia de verdad el gestor predeterminado: solo con una carpeta personal y
/// un systemd de prueba, y `ESCRITORIO` con dónde dejar la captura.
#[test]
#[ignore]
fn ajustes_de_sistema() {
    let Ok(out) = std::env::var("ESCRITORIO") else { return };
    assert!(crate::places::home().starts_with("/tmp"));
    let mut s = Screen::new("sistema");
    let ours = || crate::desktop::opens_folders().0;
    for (i, on) in [true, false].into_iter().enumerate() {
        s.app.settings = Some(Settings::new(Config::default()));
        s.settle();
        let click = |s: &mut Screen, text: &str| {
            // Se busca dónde está escrito.
            let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, s.size));
            let input = egui::RawInput { screen_rect, time: Some(s.time), focused: true, ..Default::default() };
            let mut out = s.ctx.run_ui(input, |ui| s.app.ui(0, ui));
            if let Some(p) = &mut s.painter {
                let prims = s.ctx.tessellate(vec![], 1.0);
                p.paint(&mut ui_kit::Canvas { width: 1, height: 1, pixels: &mut [Color32::BLACK] }, &prims, std::mem::take(&mut out.textures_delta), 1.0);
            }
            out.textures_delta.clear();
            let at = out.shapes.iter().rev().find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with(text) => Some(t.visual_bounding_rect().center()),
                _ => None,
            });
            s.click(at.unwrap_or_else(|| panic!("no se ve «{text}»")));
            s.settle();
        };
        click(&mut s, "Sistema");
        click(&mut s, "Abrir aquí las carpetas");
        assert_eq!(ours(), !on, "hasta guardar no cambia nada");
        s.painter = Some(ui_kit::Painter::default());
        s.ctx = egui::Context::default();
        ui_kit::dark_theme(&s.ctx);
        s.settle();
        let t = Instant::now();
        click(&mut s, "Guardar");
        println!("ajustes: guardar {on} en {:.0?}", t.elapsed());
        assert_eq!(ours(), on);
        let bytes: Vec<u8> = s.pixels.iter().flat_map(|p| p.to_array()).collect();
        image::save_buffer(format!("{out}/ajustes-{i}.png"), &bytes, s.size.x as u32, s.size.y as u32, image::ColorType::Rgba8).unwrap();
        s.painter = None;
        s.app.settings = None;
        s.settle();
    }
}

#[test]
fn en_una_carpeta_llena_tambien_se_puede_crear_otra() {
    let mut s = Screen::new("llena");
    (0..60).for_each(|i| fs::write(s.root.join(format!("{i:02}.txt")), "x").unwrap());
    s.key(CTRL, Key::R);
    s.painter = Some(ui_kit::Painter::default());
    let shots = std::env::var("SNAPSHOT_DIR").ok();
    let save = |s: &mut Screen, name: &str| {
        if let Some(dir) = &shots {
            s.save(&format!("{dir}/llena-{name}.png"));
        }
    };
    // El botón de la cabecera, a la izquierda del número de elementos.
    let button = (0..40).map(|n| pos2(WINDOW.x - 60.0 - 10.0 * n as f32, UP.y)).find(|at| {
        s.click(*at);
        s.app.dialog.is_some()
    });
    assert!(button.is_some());
    s.key(NONE, Key::Enter);
    assert!(s.root.join("Carpeta nueva").is_dir());
    // Con el botón derecho en la cabecera y en los títulos sale el menú de la carpeta.
    for at in [pos2(700.0, UP.y), pos2(700.0, FIRST.y - 36.0), pos2(300.0, FIRST.y - 36.0)] {
        s.press(at, PointerButton::Secondary);
        assert!(matches!(s.app.menu, Some((None, _))), "{at:?}");
        s.key(NONE, Key::Escape);
    }
    // Y sobre un archivo están las dos cosas, y se crea aquí.
    s.press(pos2(FIRST.x, FIRST.y + 200.0), PointerButton::Secondary);
    let item = s.app.menu.clone().unwrap().0;
    assert!(item.is_some());
    let names: Vec<_> = s.app.options(item).into_iter().map(|o| o.0).collect();
    assert!(names.contains(&"Carpeta nueva aquí") && names.contains(&"Pegar aquí"), "{names:?}");
    save(&mut s, "menu");
    s.key(NONE, Key::Escape);
    // Con una al lado, cada botón crea en la suya.
    s.app.apply(Action::Enter(s.root.join("a")), 0.0);
    s.app.apply(Action::NewFolderIn { side: true }, 0.0);
    s.settle();
    s.key(NONE, Key::Enter);
    assert!(s.root.join("a/Carpeta nueva").is_dir());
    s.app.apply(Action::NewFolderIn { side: false }, 0.0);
    s.settle();
    s.key(NONE, Key::Enter);
    assert!(s.root.join("Carpeta nueva 2").is_dir());
    save(&mut s, "lado");
}

#[test]
fn la_terminal_se_ofrece_donde_tiene_sentido() {
    let mut s = Screen::new("terminal");
    fs::write(s.root.join("nota.txt"), "x").unwrap();
    s.key(CTRL, Key::R);
    let offered = |s: &mut Screen, item: Option<Item>| {
        let found = s.app.options(item).into_iter().find_map(|o| match o.2 {
            Action::Terminal(dir) => Some(dir),
            _ => None,
        });
        found.map(|dir| dir.strip_prefix(&s.root).unwrap().to_path_buf())
    };
    let item = |name: &str, kind| Some(Item { path: s.root.join(name), kind, side: false });
    let (file, folder) = (item("nota.txt", Kind::Text), item("a", Kind::Folder));
    // En la carpeta que se ve o, sobre otra carpeta, en esa.
    assert_eq!(offered(&mut s, None), Some("".into()));
    assert_eq!(offered(&mut s, file.clone()), Some("".into()));
    assert_eq!(offered(&mut s, folder), Some("a".into()));
    // Buscando no hay una carpeta en la que se esté.
    s.key(CTRL, Key::F);
    assert_eq!(s.app.terminal_here(), None);
    assert_eq!(offered(&mut s, file), None);
}
