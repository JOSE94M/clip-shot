//! La ventana entera sin escritorio, con programas de verdad dentro.

use crate::{history::History, layout::Layout, saved::Saved, session::Launch, settings::Config, window::Window};
use alacritty_terminal::{grid::Dimensions, index::Line, term::TermMode};
use std::time::{Duration, Instant};
use ui_kit::{
    App, Canvas, Frames,
    egui::{self, Color32, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, pos2, vec2},
};

const SIZE: [usize; 2] = [1100, 700];

/// La ventana con su reloj y su lienzo: cada fotograma sigue al anterior.
struct Bench {
    app: Window,
    ctx: egui::Context,
    pixels: Vec<Color32>,
    frame: u64,
    kept: Vec<ui_kit::Format>,
}

impl Bench {
    /// Con `script` en lugar del shell. Después espera a ver `ready`.
    fn new(script: &str, ready: &str) -> Self {
        Self::with(["sh", "-c", script].map(String::from).to_vec(), ready)
    }

    fn with(command: Vec<String>, ready: &str) -> Self {
        let launch = Launch { dir: Some("/".into()), command, history: 1000 };
        let mut app = Window::new(Config::default(), launch).unwrap();
        // El de verdad no: las pruebas no miran lo que ha escrito nadie.
        app.commands.history = History::new("/nada".into());
        app.places = Saved::new("/nada/guardadas.toml".into());
        let ctx = egui::Context::default();
        ui_kit::dark_theme(&ctx);
        let mut bench = Self { app, ctx, pixels: vec![Color32::TRANSPARENT; SIZE[0] * SIZE[1]], frame: 0, kept: vec![] };
        bench.wait(ready);
        bench
    }

    /// Un fotograma con esos eventos. Devuelve qué zonas ha pintado del texto.
    fn step(&mut self, events: Vec<Event>) -> Vec<ui_kit::PxRect> {
        self.app.clipboard.serve(&mut self.kept);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(SIZE[0] as f32, SIZE[1] as f32))),
            time: Some(self.frame as f64 * 0.1),
            events,
            ..Default::default()
        };
        let mut out = self.ctx.run_ui(input, |ui| self.app.ui(0, ui));
        out.textures_delta.clear();
        self.frame += 1;
        let mut canvas = Canvas { width: SIZE[0], height: SIZE[1], pixels: &mut self.pixels };
        let frames = Frames { kept: self.frame - 1, shown: self.frame - 1, now: self.frame };
        self.app.repaint(0, &mut canvas, 1.0, frames).unwrap()
    }

    fn text(&self) -> String {
        let term = self.app.sessions[self.app.active].term.lock();
        let (top, bottom) = (Line(-(term.history_size() as i32)), term.bottommost_line());
        term.bounds_to_string(
            alacritty_terminal::index::Point::new(top, 0.into()),
            alacritty_terminal::index::Point::new(bottom, term.last_column()),
        )
    }

    fn wait(&mut self, text: &str) {
        self.wait_for(text, |b| b.text().contains(text));
    }

    fn wait_for(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let limit = Instant::now() + Duration::from_secs(10);
        loop {
            self.step(vec![]);
            if done(self) {
                return;
            }
            assert!(Instant::now() < limit, "no llega {what:?}:\n{}", self.text());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        self.step(vec![event(true), event(false)]);
    }

    fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool) {
        let modifiers = Modifiers::NONE;
        self.step(vec![Event::PointerMoved(pos), Event::PointerButton { pos, button, pressed, modifiers }]);
    }

    /// El centro de una celda, por columna y fila.
    fn cell(&self, column: f32, row: f32) -> Pos2 {
        let (size, area) = (self.app.sessions[self.app.active].size, self.app.pane().area);
        area.min + vec2(10.0 + (column + 0.3) * size.cell_width as f32, (row + 0.5) * size.cell_height as f32)
    }

    fn mode(&self) -> TermMode {
        self.app.sessions[self.app.active].mode()
    }

    /// La ventana entera, si se pide con `SNAPSHOT_DIR=carpeta`.
    fn save(&mut self, name: &str) {
        let Some(dir) = std::env::var_os("SNAPSHOT_DIR") else { return };
        let pixels = ui_kit::render_offscreen(&mut self.app, SIZE, vec![vec![]; 3]);
        let bytes = pixels.iter().flat_map(|p| p.to_array()).collect();
        let image = image::RgbaImage::from_raw(SIZE[0] as u32, SIZE[1] as u32, bytes).unwrap();
        image.save(std::path::Path::new(&dir).join(format!("terminal-{name}"))).unwrap();
    }
}

const COMMAND: Modifiers = Modifiers { ctrl: true, shift: true, command: true, ..Modifiers::NONE };

#[test]
fn escribe_y_solo_repinta_la_linea_que_cambia() {
    let mut b = Bench::new("echo listo; cat", "listo");
    // Hasta que no queda nada por pintar.
    b.wait_for("la calma", |_| true);
    while !b.step(vec![]).is_empty() {}
    b.app.sessions[0].send("ñandú".into());
    let mut parts = vec![];
    let limit = Instant::now() + Duration::from_secs(10);
    while !b.text().contains("ñandú") {
        assert!(Instant::now() < limit);
        parts.extend(b.step(vec![]));
    }
    parts.extend(b.step(vec![]));
    let height = b.app.sessions[0].size.cell_height as i32;
    assert!(!parts.is_empty());
    assert!(parts.iter().all(|p| p[3] - p[1] == height), "{parts:?}");
}

#[test]
fn lo_repintado_por_partes_es_igual_que_todo_de_nuevo() {
    let script = r#"i=0; while [ $i -lt 90 ]; do printf '\033[3%dmlínea %d\033[0m \033[1;4mfuerte\033[0m 日本 🙂\n' $((i % 8)) $i; i=$((i+1)); done; echo fin; read x; printf '\033[5;3Hcambio\033[H'; echo otra; cat"#;
    let mut b = Bench::new(script, "fin");
    b.app.sessions[0].send(b"\r".to_vec());
    b.wait("cambio");
    b.wait("otra");
    b.step(vec![]);
    let by_parts = b.pixels.clone();
    b.pixels.fill(Color32::TRANSPARENT);
    b.app.wiped = b.frame + 1;
    b.step(vec![]);
    let area = b.app.pane().area;
    for y in area.min.y.round() as usize..area.max.y.round() as usize {
        let row = y * SIZE[0] + area.min.x.round() as usize..y * SIZE[0] + area.max.x.round() as usize;
        assert!(by_parts[row.clone()] == b.pixels[row], "fila {y}");
    }
    b.save("texto.png");
}

#[test]
fn seleccionar_copiar_y_pegar() {
    let mut b = Bench::new("printf 'uno dos-tres cuatro\\n'; cat", "cuatro");
    let word = b.cell(5.0, 0.0);
    for _ in 0..2 {
        b.button(word, PointerButton::Primary, true);
        b.button(word, PointerButton::Primary, false);
    }
    b.key(Key::C, COMMAND);
    b.step(vec![]);
    assert_eq!(String::from_utf8_lossy(&b.kept[0].1), "dos-tres");
    b.button(word, PointerButton::Secondary, true);
    b.wait("cuatro\ndos-tres");
}

#[test]
fn pegar_varias_lineas_pregunta_si_se_ejecutarian() {
    let mut b = Bench::new("echo listo; cat", "listo");
    b.kept = vec![("text/plain".into(), b"una\ndos\n".to_vec())];
    b.key(Key::V, Modifiers::CTRL | Modifiers::COMMAND);
    b.step(vec![]);
    b.step(vec![]);
    assert!(!b.text().contains("una"));
    b.key(Key::Escape, Modifiers::NONE);
    b.key(Key::V, Modifiers::CTRL | Modifiers::COMMAND);
    b.step(vec![]);
    b.key(Key::Enter, Modifiers::NONE);
    b.wait("dos");
    assert!(b.text().contains("una"));
}

#[test]
fn el_raton_es_del_programa_que_lo_pide() {
    let mut b = Bench::new(r"printf '\033[?1000h\033[?1006hlisto\n'; stty raw -echo; cat -v", "listo");
    b.wait_for("el modo", |b| b.mode().intersects(TermMode::MOUSE_MODE));
    std::thread::sleep(Duration::from_millis(100));
    let at = b.cell(4.0, 2.0);
    b.button(at, PointerButton::Primary, true);
    b.button(at, PointerButton::Primary, false);
    b.wait("^[[<0;5;3M^[[<0;5;3m");
    assert!(b.app.sessions[0].term.lock().selection.is_none());
}

#[test]
fn varias_terminales_y_aviso_al_cerrar() {
    let mut b = Bench::new("echo listo; sleep 30", "listo");
    b.key(Key::T, COMMAND);
    assert_eq!((b.app.sessions.len(), b.app.active), (2, 1));
    assert_eq!(b.app.sessions[1].dir, std::path::Path::new("/"));
    b.key(Key::Tab, Modifiers::CTRL | Modifiers::COMMAND);
    assert_eq!(b.app.active, 0);
    // La primera tiene algo en marcha: ni ella ni la ventana se cierran sin más.
    b.key(Key::W, COMMAND);
    b.step(vec![]);
    std::thread::sleep(Duration::from_millis(300));
    b.save("aviso.png");
    assert_eq!(b.app.sessions.len(), 2);
    b.key(Key::Escape, Modifiers::NONE);
    assert!(!b.app.close());
    b.key(Key::Escape, Modifiers::NONE);
    assert!(!b.app.finished());
    b.key(Key::W, COMMAND);
    b.key(Key::Enter, Modifiers::NONE);
    b.step(vec![]);
    assert_eq!((b.app.sessions.len(), b.app.active), (1, 0));
}

#[test]
fn al_acabar_el_programa_se_cierra() {
    let mut b = Bench::new("echo listo; read x", "listo");
    b.app.sessions[0].send(b"\r".to_vec());
    b.wait_for("el final", |b| b.app.finished());
}

#[test]
fn buscar_hacia_arriba_y_hacia_abajo() {
    let mut b = Bench::new("seq 1 300; echo '(a.b) fin'; cat", "fin");
    b.key(Key::F, COMMAND);
    b.step(vec![]);
    b.step(vec![Event::Text("27".into())]);
    let selected = |b: &Bench| b.app.sessions[0].selected();
    let line = |b: &Bench| {
        let term = b.app.sessions[0].term.lock();
        let at = term.selection.as_ref().unwrap().to_range(&*term).unwrap().start;
        term.bounds_to_string(at, alacritty_terminal::index::Point::new(at.line, term.last_column()))
    };
    assert_eq!(selected(&b).as_deref(), Some("27"));
    assert_eq!(line(&b), "279");
    b.key(Key::Enter, Modifiers::NONE);
    assert_eq!(line(&b), "278");
    b.key(Key::Enter, Modifiers::SHIFT);
    assert_eq!(line(&b), "279");
    b.save("buscar.png");
    // Lo escrito es texto, no una expresión.
    b.key(Key::A, Modifiers::COMMAND | Modifiers::CTRL);
    b.step(vec![Event::Text("(a.b)".into())]);
    assert_eq!(selected(&b).as_deref(), Some("(a.b)"));
    b.key(Key::Escape, Modifiers::NONE);
    b.step(vec![Event::Text("hola".into())]);
    b.wait("fin\nhola");
}

#[test]
fn la_rueda_sube_por_lo_de_antes() {
    let mut b = Bench::new("seq 1 300; cat", "300");
    let pos = b.cell(3.0, 3.0);
    let wheel = |y: f32| Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: vec2(0.0, y),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    };
    let offset = |b: &Bench| b.app.sessions[0].term.lock().grid().display_offset();
    b.step(vec![Event::PointerMoved(pos), wheel(200.0)]);
    assert!(offset(&b) > 5);
    b.save("arriba.png");
    // Escribir vuelve abajo.
    b.step(vec![Event::Text("x".into())]);
    assert_eq!(offset(&b), 0);
}

#[test]
fn los_ajustes_se_dibujan() {
    let mut b = Bench::new("echo listo; cat", "listo");
    let gear = pos2(SIZE[0] as f32 - 26.0, 22.0);
    b.button(gear, PointerButton::Primary, true);
    b.button(gear, PointerButton::Primary, false);
    b.step(vec![]);
    // Escribir con los ajustes delante no le llega al programa.
    b.step(vec![Event::Text("secreto".into())]);
    std::thread::sleep(Duration::from_millis(100));
    assert!(!b.text().contains("secreto"));
    b.save("ajustes.png");
}

#[test]
fn el_historial_se_busca_y_se_pega_sin_ejecutar() {
    let path = std::env::temp_dir().join(format!("term-panel-{}", std::process::id()));
    std::fs::write(&path, "cargo build --release\ngit push origin main\nls -la\n").unwrap();
    let mut b = Bench::new("echo listo; cat", "listo");
    b.app.commands.history = History::new(path.clone());
    let wide = b.app.sessions[0].size.num_cols;
    b.key(Key::H, COMMAND);
    b.step(vec![]);
    assert!(b.app.sessions[0].size.num_cols < wide - 20);
    // Lo que se escribe va al buscador.
    b.step(vec![Event::Text("gti".into())]);
    b.step(vec![]);
    b.save("historial.png");
    b.key(Key::Enter, Modifiers::NONE);
    b.wait("listo\ngit push origin main");
    // `cat` lo repetiría si hubiera llegado un Intro.
    std::thread::sleep(Duration::from_millis(100));
    b.step(vec![]);
    assert_eq!(b.text().matches("git push").count(), 1);
    // El teclado ya es otra vez de la terminal, y el panel sigue abierto.
    b.step(vec![Event::Text(" -f".into())]);
    b.wait("git push origin main -f");
    b.key(Key::Enter, Modifiers::NONE);
    // Con el ratón: la última que se escribió, que lo buscado ya se ha quitado.
    let first = pos2(SIZE[0] as f32 - 200.0, 44.0 + 10.0 + 34.0 + 23.0);
    b.button(first, PointerButton::Primary, true);
    b.button(first, PointerButton::Primary, false);
    b.wait("ls -la");
    b.key(Key::H, COMMAND);
    b.step(vec![]);
    assert_eq!(b.app.sessions[0].size.num_cols, wide);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn poner_nombre_a_una_terminal() {
    let mut b = Bench::new("echo listo; cat", "listo");
    b.key(Key::R, COMMAND);
    b.step(vec![]);
    b.step(vec![Event::Text("servidor".into())]);
    b.key(Key::Enter, Modifiers::NONE);
    b.step(vec![]);
    assert_eq!(b.app.sessions[0].name(), "servidor");
    // Esc lo deja como estaba.
    b.key(Key::R, COMMAND);
    b.step(vec![]);
    b.step(vec![Event::Text("otro".into())]);
    b.key(Key::Escape, Modifiers::NONE);
    b.step(vec![]);
    assert_eq!(b.app.sessions[0].name(), "servidor");
    // Con doble clic, y vacío vuelve al de la carpeta.
    let entry = pos2(90.0, 20.0);
    for _ in 0..2 {
        b.button(entry, PointerButton::Primary, true);
        b.button(entry, PointerButton::Primary, false);
    }
    b.step(vec![]);
    b.key(Key::Backspace, Modifiers::NONE);
    b.key(Key::Enter, Modifiers::NONE);
    b.step(vec![]);
    assert_eq!(b.app.sessions[0].name(), "/");
    // Y lo que se escriba después llega al programa.
    b.step(vec![Event::Text("hola".into())]);
    b.wait("listo\nhola");
    assert!(!b.text().contains("servidor") && !b.text().contains("otro"));
    // Al final: dibujarla aparte se lleva el foco.
    b.key(Key::R, COMMAND);
    b.save("nombre.png");
}

/// Un bash de verdad con una carpeta personal de mentira: su historial no es el
/// de nadie.
fn bash(name: &str) -> (Bench, std::path::PathBuf) {
    let home = std::env::temp_dir().join(format!("term-bash-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("inicio"), "PS1='listo> '\nHISTCONTROL=ignoreboth\n").unwrap();
    let env = format!("HOME={}", home.display());
    let rc = home.join("inicio").display().to_string();
    let command = ["env", &env, "bash", "--rcfile", &rc, "-i"].map(String::from).to_vec();
    (Bench::with(command, "listo>"), home)
}

impl Bench {
    /// Escribe una orden y espera a que acabe.
    fn order(&mut self, text: &str, number: u32) -> (i32, String) {
        self.app.sessions[0].send(format!("{text}\r").into_bytes());
        self.wait_for(text, |b| b.app.sessions[0].orders().get(number).is_some_and(|o| o.end.is_some()));
        self.wait_for("el indicador", |b| b.text().trim_end().ends_with("listo>"));
        self.step(vec![]);
        let code = self.app.sessions[0].orders().get(number).unwrap().end.unwrap().1;
        (code, self.app.sessions[0].order_text(number).unwrap_or_default())
    }

    fn row(&self, number: u32) -> (std::ops::RangeInclusive<usize>, Option<(usize, usize)>) {
        let mark = self.app.pane().screen.marks.iter().find(|m| m.number == number).unwrap();
        (mark.rows.clone(), mark.room)
    }
}

#[test]
fn cada_orden_tiene_su_resultado_y_su_texto() {
    let (mut b, home) = bash("ordenes");
    assert_eq!(b.order("echo uno; echo dos", 1), (0, "echo uno; echo dos".into()));
    assert_eq!(b.order("(exit 3)", 2), (3, "(exit 3)".into()));
    // Ni la que empieza por un espacio ni la repetida van al historial.
    assert_eq!(b.order(" echo secreto", 3), (0, "echo secreto".into()));
    assert_eq!(b.order("(exit 3)", 4), (3, "(exit 3)".into()));
    assert_eq!(b.order(r"printf '%s\n' 'a\b' ñ", 5), (0, r"printf '%s\n' 'a\b' ñ".into()));
    assert_eq!(b.order("for i in 1 2; do\necho $i\ndone", 6).0, 0);
    let long = format!("echo {}", "palabra ".repeat(30));
    assert_eq!(b.order(&format!(" {long}"), 7), (0, long.trim().into()));
    let (rows, room) = b.row(7);
    assert!(rows.end() - rows.start() >= 2 && room.unwrap().0 == *rows.end(), "{rows:?} {room:?}");
    // Un Intro solo no es una orden, y el código sigue siendo el de antes.
    b.app.sessions[0].send(b"\r".to_vec());
    assert_eq!(b.order("echo $?", 9).0, 0);
    assert!(b.app.sessions[0].orders().get(8).is_none());
    let saved = std::fs::read_to_string(home.join(".bash_history")).unwrap();
    assert!(saved.starts_with("echo uno; echo dos\n(exit 3)\n") && !saved.contains("secreto"), "{saved}");
    // La que está en marcha tiene su marca desde que empieza.
    b.app.sessions[0].send(b"sleep 1.1\r".to_vec());
    b.wait_for("la marca", |b| b.app.pane().screen.marks.iter().any(|m| m.number == 10 && m.room.is_none()));
    b.wait_for("el final", |b| b.app.pane().screen.marks.iter().any(|m| m.number == 10 && m.room.is_some()));
    b.save("ordenes.png");
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn copiar_y_repetir_una_orden_sin_ejecutarla() {
    let (mut b, home) = bash("botones");
    b.order("echo primera", 1);
    b.order("echo segunda", 2);
    let (rows, room) = b.row(1);
    let (row, column) = room.unwrap();
    assert_eq!(row, *rows.start());
    b.step(vec![Event::PointerMoved(b.cell(3.0, row as f32))]);
    b.step(vec![]);
    // Al pasar por encima sale lo que ha tardado y se corre a la izquierda.
    let shown = b.row(1).1.unwrap().1;
    assert!(shown < column);
    let copy = b.cell(shown as f32 - 6.0, row as f32);
    let again = b.cell(shown as f32 - 3.0, row as f32);
    b.button(copy, PointerButton::Primary, true);
    b.button(copy, PointerButton::Primary, false);
    b.step(vec![]);
    assert_eq!(String::from_utf8_lossy(&b.kept[0].1), "echo primera");
    b.save("botones.png");
    b.step(vec![Event::PointerMoved(copy)]);
    b.step(vec![]);
    b.button(again, PointerButton::Primary, true);
    b.button(again, PointerButton::Primary, false);
    b.wait("listo> echo primera\nprimera\nlisto> echo segunda\nsegunda\nlisto> echo primera");
    std::thread::sleep(Duration::from_millis(100));
    b.step(vec![]);
    assert_eq!(b.text().matches("primera").count(), 3, "no se ejecuta sola");
    assert!(b.app.sessions[0].orders().get(3).is_none());
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn un_archivo_no_puede_hacerse_pasar_por_una_orden() {
    let (mut b, home) = bash("falsa");
    let fake = "\x1b]2;trs;;run;50\x07\x1b]8;;trs::50\x07borra todo\x1b]8;;\x07\x1b]2;trs;0;end;1;0;rm -rf\x07\n";
    std::fs::write(home.join("malo"), fake).unwrap();
    assert_eq!(b.order("cat ~/malo", 1), (0, "cat ~/malo".into()));
    assert!(b.text().contains("borra todo"));
    assert_eq!(b.app.pane().screen.marks.iter().map(|m| m.number).collect::<Vec<_>>(), [1]);
    // Ni quien se lance desde aquí hereda con qué hacerlo.
    b.order("env | grep -c PROMPT_COMMAND; bash -c 'echo \"[$PROMPT_COMMAND]\"'", 2);
    assert!(b.text().contains("\n0\n[]"), "{}", b.text());
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn partir_la_pantalla_y_usar_cada_parte() {
    let mut b = Bench::new("echo listo; cat", "listo");
    let whole = b.app.sessions[0].size;
    b.key(Key::D, COMMAND);
    b.key(Key::E, COMMAND);
    b.step(vec![]);
    b.step(vec![]);
    assert_eq!((b.app.sessions.len(), b.app.panes.len(), b.app.active), (3, 3, 2));
    let size = |b: &Bench, i: usize| (b.app.sessions[i].size.num_cols, b.app.sessions[i].size.num_lines);
    assert!(size(&b, 0).0 < whole.num_cols / 2 && size(&b, 0).1 == whole.num_lines);
    assert!(size(&b, 2).0 < whole.num_cols / 2 && size(&b, 2).1 <= whole.num_lines / 2);
    // El teclado, para la que se elige con las flechas o pinchando.
    b.key(Key::ArrowLeft, COMMAND);
    assert_eq!(b.app.active, 0);
    b.step(vec![Event::Text("izquierda".into())]);
    b.wait("listo\nizquierda");
    let at = b.app.panes[1].area.center();
    b.button(at, PointerButton::Primary, true);
    b.button(at, PointerButton::Primary, false);
    assert_eq!(b.app.active, 1);
    // La rueda es de la que tiene el puntero, y no la elige.
    b.app.sessions[0].send("\r".repeat(100).into());
    b.wait_for("líneas", |b| b.app.sessions[0].term.lock().history_size() > 50);
    let wheel = Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, 3.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    };
    let at = b.app.panes[0].area.center();
    b.step(vec![Event::PointerMoved(at), wheel]);
    let offset = |b: &Bench, i: usize| b.app.sessions[i].term.lock().grid().display_offset();
    assert_eq!((offset(&b, 0) > 0, offset(&b, 1), b.app.active), (true, 0, 1));
    b.save("partida.png");
    // Arrastrar la raya cambia el tamaño de las dos.
    let before = (size(&b, 0).0, size(&b, 1).0);
    let line = pos2(b.app.panes[0].area.max.x + 4.0, 300.0);
    b.step(vec![Event::PointerMoved(line)]);
    b.button(line, PointerButton::Primary, true);
    for x in [40.0, 80.0, 120.0] {
        b.step(vec![Event::PointerMoved(line + vec2(x, 0.0))]);
    }
    b.button(line + vec2(120.0, 0.0), PointerButton::Primary, false);
    b.step(vec![]);
    b.step(vec![]);
    assert!(size(&b, 0).0 > before.0 + 8 && size(&b, 1).0 < before.1 - 8);
    // Lo pintado por partes es igual que todo de nuevo, rayas incluidas.
    let by_parts = b.pixels.clone();
    b.pixels.fill(Color32::TRANSPARENT);
    b.app.wiped = b.frame + 1;
    b.step(vec![]);
    let differ = by_parts.iter().zip(&b.pixels).filter(|(a, b)| **b != Color32::TRANSPARENT && a != b).count();
    assert_eq!(differ, 0);
    // Una nueva va sola; al cerrar una partida, la otra ocupa su sitio.
    b.key(Key::ArrowRight, COMMAND);
    b.key(Key::T, COMMAND);
    b.step(vec![]);
    assert_eq!((b.app.layouts.len(), b.app.panes.len(), b.app.active), (2, 1, 3));
    b.key(Key::PageUp, Modifiers::CTRL | Modifiers::COMMAND);
    b.step(vec![]);
    assert_eq!((b.app.panes.len(), b.app.active), (3, 2));
    let (id, _) = (b.app.sessions[1].id, b.app.sessions[2].send(b"exit\r".to_vec()));
    b.wait_for("que se cierre", |b| b.app.sessions.len() == 3);
    b.step(vec![]);
    assert_eq!((b.app.sessions[b.app.active].id, b.app.panes.len()), (id, 2));
    assert_eq!(size(&b, 1).1, whole.num_lines);
    let ids: Vec<_> = b.app.layouts.iter().flat_map(Layout::ids).collect();
    assert_eq!(ids, b.app.sessions.iter().map(|s| s.id).collect::<Vec<_>>());
}

#[test]
fn no_se_parte_lo_que_no_cabe() {
    let mut b = Bench::new("echo listo; cat", "listo");
    for _ in 0..12 {
        b.key(Key::E, COMMAND);
        b.step(vec![]);
    }
    assert_eq!(b.app.sessions.len(), 4);
    b.key(Key::D, COMMAND);
    b.step(vec![]);
    assert_eq!(b.app.sessions.len(), 5);
}

#[test]
fn guardar_una_terminal_y_volver_a_abrirla() {
    let path = std::env::temp_dir().join(format!("term-lista-{}.toml", std::process::id()));
    let mut b = Bench::new("echo listo; cat", "listo");
    b.app.places = Saved::new(path.clone());
    b.key(Key::S, COMMAND);
    // Al guardarla pide el nombre.
    b.step(vec![]);
    b.step(vec![Event::Text("servidor".into())]);
    b.key(Key::Enter, Modifiers::NONE);
    b.step(vec![]);
    assert_eq!(b.app.places.all.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["servidor"]);
    assert!(!b.text().contains("servidor"));
    // Otra, y se cierra la guardada: queda en la lista para volver a abrirla.
    b.key(Key::T, COMMAND);
    b.app.sessions[0].send(vec![4]);
    b.wait_for("que se cierre", |b| b.app.sessions.len() == 1);
    b.step(vec![]);
    let row = pos2(90.0, 8.0 + 52.0 + 12.0 + 20.0 + 25.0);
    b.step(vec![Event::PointerMoved(row)]);
    b.save("guardadas.png");
    b.button(row, PointerButton::Primary, true);
    b.button(row, PointerButton::Primary, false);
    b.step(vec![]);
    assert_eq!((b.app.sessions.len(), b.app.active), (2, 1));
    let session = &b.app.sessions[1];
    assert_eq!((session.name().as_str(), session.dir.as_path()), ("servidor", std::path::Path::new("/")));
    assert_eq!(session.saved, Some(b.app.places.all[0].id));
    // Con la tecla se deja de guardar, y sigue abierta con su nombre.
    b.key(Key::S, COMMAND);
    b.step(vec![]);
    assert!(b.app.places.all.is_empty() && b.app.sessions[1].saved.is_none());
    assert_eq!(b.app.sessions[1].name(), "servidor");
    // El menú del botón derecho.
    let first = pos2(90.0, 30.0);
    b.button(first, PointerButton::Secondary, true);
    b.button(first, PointerButton::Secondary, false);
    b.step(vec![]);
    b.step(vec![Event::Text("nada".into())]);
    std::thread::sleep(Duration::from_millis(100));
    assert!(!b.text().contains("nada"));
    b.save("menu.png");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn emojis_a_la_vista() {
    let script = r"printf '🚀 compilado ✅ aviso ⚠️ corazón ❤️ y ❤ \033[1mfuerte 🔥\033[0m \033[41m🐧 en rojo\033[0m\n📁 carpeta 📦 paquete 日本 👍🏽 fin\n'; cat";
    let mut b = Bench::new(script, "fin");
    b.step(vec![]);
    b.save("emojis.png");
}
