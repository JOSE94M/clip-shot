//! La ventana: la lista de terminales, el texto y lo que se pregunta.

use crate::{
    grid::{self, Letters, Look, PAD, SCHEMES, Screen, WORKING},
    history::History,
    keys,
    layout::{self, Edge, LEAST, Layout, Way, beside, share_at},
    saved::Saved,
    session::{Asked, Launch, Session, literal, term_config},
    settings::{APP, Config, Outcome, SIZES, Settings},
};
use alacritty_terminal::{
    event::WindowSize,
    grid::Scroll,
    index::{Column, Point, Side},
    selection::{Selection, SelectionType},
    term::{TermMode, search::RegexSearch, viewport_to_point},
    vte::ansi::Rgb,
};
use anyhow::Result;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use ui_kit::{
    App, Canvas, Clipboard, Frames, PxRect, Waker,
    egui::{
        self, Align2, Color32, CursorIcon, Event, FontId, Id, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, Sense,
        Stroke, pos2, text::LayoutJob, vec2,
    },
    icons::{self, Icon},
    palette,
};

pub const SIZE: (u32, u32) = (1100, 700);
const LIST: f32 = 212.0;
const BAR: f32 = 44.0;
const COMMANDS: f32 = 320.0;
/// Lo que ocupa cada orden: dos líneas.
const ROW: f32 = 46.0;
const TEXT: [&str; 4] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING"];

const FOLDER: Icon = &[&[(0.02, 0.88), (0.02, 0.14), (0.36, 0.14), (0.48, 0.3), (0.98, 0.3), (0.98, 0.88), (0.02, 0.88)]];
const BRANCH: Icon = &[
    &[(0.24, 0.3), (0.24, 0.7)],
    &[(0.24, 0.3), (0.13, 0.19), (0.24, 0.08), (0.35, 0.19), (0.24, 0.3)],
    &[(0.24, 0.92), (0.13, 0.81), (0.24, 0.7), (0.35, 0.81), (0.24, 0.92)],
    &[(0.76, 0.42), (0.65, 0.31), (0.76, 0.2), (0.87, 0.31), (0.76, 0.42), (0.7, 0.56), (0.24, 0.66)],
];
const PLUS: Icon = &[&[(0.5, 0.1), (0.5, 0.9)], &[(0.1, 0.5), (0.9, 0.5)]];
const PANEL: Icon = &[&[(0.02, 0.1), (0.98, 0.1), (0.98, 0.9), (0.02, 0.9), (0.02, 0.1)], &[(0.36, 0.1), (0.36, 0.9)]];
const SPLIT: Icon = &[&[(0.02, 0.1), (0.98, 0.1), (0.98, 0.9), (0.02, 0.9), (0.02, 0.1)], &[(0.5, 0.1), (0.5, 0.9)]];
const SPLIT_DOWN: Icon = &[&[(0.02, 0.1), (0.98, 0.1), (0.98, 0.9), (0.02, 0.9), (0.02, 0.1)], &[(0.02, 0.5), (0.98, 0.5)]];
const CLOCK: Icon = &[
    &[
        (0.5, 0.04), (0.73, 0.1), (0.9, 0.27), (0.96, 0.5), (0.9, 0.73), (0.73, 0.9), (0.5, 0.96), (0.27, 0.9),
        (0.1, 0.73), (0.04, 0.5), (0.1, 0.27), (0.27, 0.1), (0.5, 0.04),
    ],
    &[(0.5, 0.24), (0.5, 0.52), (0.7, 0.64)],
];
const CHECK: Icon = &[&[(0.1, 0.55), (0.38, 0.82), (0.9, 0.2)]];
/// Un círculo sin cerrar: hay algo en marcha.
const BUSY: Icon = &[&[
    (0.62, 0.12), (0.8, 0.22), (0.9, 0.42), (0.88, 0.64), (0.75, 0.82), (0.54, 0.9), (0.32, 0.86), (0.16, 0.72),
    (0.1, 0.5), (0.16, 0.28), (0.3, 0.14),
]];
const PROMPT: Icon = &[&[(0.15, 0.2), (0.45, 0.5), (0.15, 0.8)], &[(0.55, 0.8), (0.9, 0.8)]];
const COPY: Icon = &[
    &[(0.34, 0.34), (0.94, 0.34), (0.94, 0.94), (0.34, 0.94), (0.34, 0.34)],
    &[(0.2, 0.66), (0.06, 0.66), (0.06, 0.06), (0.66, 0.06), (0.66, 0.2)],
];
const AGAIN: Icon = &[
    &[
        (0.84, 0.34), (0.68, 0.16), (0.46, 0.1), (0.25, 0.18), (0.11, 0.36), (0.1, 0.58), (0.2, 0.78), (0.4, 0.9),
        (0.62, 0.89), (0.8, 0.77), (0.89, 0.6),
    ],
    &[(0.88, 0.08), (0.86, 0.36), (0.58, 0.34)],
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    New,
    /// Partir la que se usa: a la derecha o, con `true`, abajo.
    Split(bool),
    Go(Way),
    Save,
    Close,
    Next,
    Previous,
    List,
    Commands,
    Rename,
    Find,
    Copy,
    Paste,
    Zoom(f32),
    Scroll(Scroll2),
}

/// `Scroll` no se puede comparar.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Scroll2 {
    PageUp,
    PageDown,
    Top,
    Bottom,
}

enum Dialog {
    /// La terminal con ese número, y lo que hay en marcha.
    Close(u64, String),
    Quit(Vec<String>),
    Paste(String),
}

struct Find {
    text: String,
    regex: Option<RegexSearch>,
    missing: bool,
}

/// El panel de la derecha.
pub struct Commands {
    pub history: History,
    text: String,
    selected: usize,
    /// Que se vea la elegida, aunque la lista esté en otro sitio.
    reveal: bool,
    /// Lo que se escribe va al buscador y no a la terminal.
    typing: bool,
}

/// Una de las terminales que se ven.
pub struct Pane {
    id: u64,
    /// Dónde va su texto, en puntos.
    pub area: Rect,
    pub screen: Screen,
}

impl Default for Pane {
    fn default() -> Self {
        Self { id: 0, area: Rect::ZERO, screen: Screen::default() }
    }
}

pub struct Window {
    pub config: Config,
    /// Los ajustes tal como están guardados.
    pub saved: Config,
    pub sessions: Vec<Session>,
    pub active: usize,
    /// Las que se ven juntas. Cada terminal está en uno, y en el mismo orden.
    pub layouts: Vec<Layout>,
    /// Las que se ven ahora. Nunca está vacío.
    pub panes: Vec<Pane>,
    pub places: Saved,
    waker: Arc<OnceLock<Waker>>,
    ctx: Option<egui::Context>,
    next_id: u64,
    pub clipboard: Clipboard,
    letters: Option<Letters>,
    /// Donde van los textos, dónde se pintaron la última vez y desde qué
    /// fotograma hay que volver a pintarlo todo.
    text: Rect,
    painted: Vec<PxRect>,
    pub wiped: u64,
    focused: bool,
    dialog: Option<Dialog>,
    find: Option<Find>,
    pub commands: Commands,
    /// La terminal a la que se le está poniendo nombre, y si acaba de empezar.
    rename: Option<(u64, String, bool)>,
    settings: Option<Box<Settings>>,
    /// Última pulsación, cuántas seguidas van y si se está seleccionando.
    press: (Instant, Point, u8, bool),
    /// Botón pulsado que se le está contando al programa, y la última celda.
    told: Option<(u8, (usize, usize))>,
    pointer: Pos2,
    /// La terminal y la fila que tienen el puntero.
    pointed: Option<(u64, usize)>,
    /// Hay un menú abierto.
    menu: bool,
    /// Los botones de esa orden, y cuándo se copió la última.
    buttons: Option<Rect>,
    copied: Option<(u64, u32, Instant)>,
    /// Lo que falta de rueda para otra línea.
    wheel: f32,
    message: Option<String>,
    quit: bool,
}

impl Window {
    pub fn new(config: Config, launch: Launch) -> Result<Self> {
        let waker = Arc::default();
        let size = WindowSize { num_lines: 24, num_cols: 80, cell_width: 9, cell_height: 18 };
        let first = Session::start(0, &launch, size, Arc::clone(&waker))?;
        Ok(Self {
            saved: config.clone(),
            config,
            sessions: vec![first],
            active: 0,
            layouts: vec![Layout::One(0)],
            panes: vec![Pane::default()],
            places: Saved::new(ui_kit::config_path(APP, "guardadas.toml")),
            waker,
            ctx: None,
            next_id: 1,
            clipboard: Clipboard::default(),
            letters: None,
            text: Rect::ZERO,
            painted: vec![],
            wiped: 0,
            focused: true,
            dialog: None,
            find: None,
            commands: Commands { history: History::of_bash(), text: String::new(), selected: 0, reveal: false, typing: false },
            rename: None,
            settings: None,
            press: (Instant::now(), Point::default(), 0, false),
            told: None,
            pointer: Pos2::ZERO,
            pointed: None,
            menu: false,
            buttons: None,
            copied: None,
            wheel: 0.0,
            message: None,
            quit: false,
        })
    }

    fn session(&self) -> &Session {
        &self.sessions[self.active]
    }

    /// La que se usa.
    pub fn pane(&self) -> &Pane {
        let id = self.session().id;
        self.panes.iter().find(|p| p.id == id).unwrap_or(&self.panes[0])
    }

    /// La que hay ahí, por su sitio en la lista.
    fn at(&self, pos: Pos2) -> Option<(usize, &Pane)> {
        let pane = self.panes.iter().find(|p| p.area.contains(pos))?;
        Some((self.index(pane.id)?, pane))
    }

    fn index(&self, id: u64) -> Option<usize> {
        self.sessions.iter().position(|s| s.id == id)
    }

    /// El reparto en el que está la que se usa.
    fn layout(&self) -> usize {
        let id = self.session().id;
        self.layouts.iter().position(|l| l.ids().contains(&id)).expect("cada terminal está en uno")
    }

    /// Abre otra en esa carpeta. Si no puede, lo dice.
    fn start(&mut self, dir: PathBuf) -> Option<Session> {
        let launch = Launch { dir: Some(dir), command: vec![], history: self.config.history };
        match Session::start(self.next_id, &launch, self.session().size, self.waker.clone()) {
            Ok(session) => {
                self.next_id += 1;
                Some(session)
            }
            Err(e) => {
                self.message = Some(format!("{e:#}"));
                None
            }
        }
    }

    /// Sola en la ventana, detrás de las que se ven ahora.
    fn open(&mut self, dir: PathBuf) -> bool {
        let Some(session) = self.start(dir) else { return false };
        let layout = self.layout();
        let last = self.layouts[layout].ids().last().and_then(|id| self.index(*id)).unwrap_or(self.active);
        self.layouts.insert(layout + 1, Layout::One(session.id));
        self.sessions.insert(last + 1, session);
        self.show(last + 1);
        true
    }

    fn split(&mut self, down: bool) {
        let half = layout::half(self.pane().area, down);
        if half.x < LEAST.x || half.y < LEAST.y {
            self.message = Some("Aquí no cabe otra terminal".into());
            return;
        }
        let (id, layout) = (self.session().id, self.layout());
        let Some(session) = self.start(self.session().dir.clone()) else { return };
        self.layouts[layout].split(id, session.id, down);
        self.sessions.insert(self.active + 1, session);
        self.show(self.active + 1);
    }

    /// Guardar la que se usa o, si ya lo está, dejar de guardarla.
    fn save(&mut self) {
        let session = self.session();
        let (named, name, dir) = (!session.title.is_empty(), session.name(), session.dir.clone());
        let result = match session.saved {
            Some(id) => self.places.remove(id).map(|()| None),
            None => self.places.add(name.clone(), dir).map(Some),
        };
        match result {
            Ok(saved) => {
                let session = &mut self.sessions[self.active];
                session.saved = saved;
                if saved.is_some() {
                    session.title = name;
                    if !named {
                        self.act(Act::Rename);
                    }
                }
            }
            Err(e) => self.message = Some(format!("{e:#}")),
        }
    }

    fn open_saved(&mut self, id: u64) {
        let Some(place) = self.places.all.iter().find(|p| p.id == id).cloned() else { return };
        self.message = None;
        if !place.dir.is_dir() {
            self.message = Some(format!("Ya no está la carpeta {}", short(&place.dir)));
        } else if self.open(place.dir) {
            let session = &mut self.sessions[self.active];
            (session.title, session.saved) = (place.name, Some(id));
        }
    }

    fn tell_focus(&self, focused: bool) {
        let session = self.session();
        if self.focused && session.mode().contains(TermMode::FOCUS_IN_OUT) {
            session.send(if focused { b"\x1b[I" } else { b"\x1b[O" }.to_vec());
        }
    }

    pub fn show(&mut self, index: usize) {
        if self.active != index {
            if self.active < self.sessions.len() {
                self.tell_focus(false);
            }
            self.active = index;
            self.tell_focus(true);
        }
        self.told = None;
        // Lo que se pulse ahora no sigue a lo que se pulsó en otra.
        (self.press.2, self.press.3) = (0, false);
        if let (Some(open), Some(ctx)) = (self.settings.take(), &self.ctx) {
            open.cancel(ctx);
        }
        if let Some(find) = &mut self.find {
            find.missing = false;
        }
    }

    fn ask_close(&mut self, index: usize) {
        let id = self.sessions[index].id;
        match self.sessions[index].check_busy() {
            Some(name) => self.dialog = Some(Dialog::Close(id, name)),
            None => self.drop_session(id),
        }
    }

    fn drop_session(&mut self, id: u64) {
        let Some(index) = self.index(id) else { return };
        if self.sessions.len() == 1 {
            self.quit = true;
            return;
        }
        let Some(layout) = self.layouts.iter().position(|l| l.ids().contains(&id)) else { return };
        let heir = self.layouts[layout].heir(id);
        if let Some(rest) = self.layouts.remove(layout).without(id) {
            self.layouts.insert(layout, rest);
        }
        self.sessions.remove(index);
        self.rename = None;
        if index == self.active {
            // Que nadie reciba el aviso de que se deja la que ya no está.
            self.active = usize::MAX;
            let next = heir.and_then(|id| self.index(id)).unwrap_or(index.min(self.sessions.len() - 1));
            self.show(next);
        } else if self.active > index {
            self.active -= 1;
        }
        if matches!(self.dialog, Some(Dialog::Close(closing, _)) if closing == id) {
            self.dialog = None;
        }
    }

    fn act(&mut self, act: Act) {
        let count = self.sessions.len();
        self.message = None;
        match act {
            Act::New => drop(self.open(self.session().dir.clone())),
            Act::Split(down) => self.split(down),
            Act::Go(way) => {
                let places: Vec<_> = self.panes.iter().map(|p| (p.id, p.area)).collect();
                if let Some(index) = beside(&places, self.session().id, way).and_then(|id| self.index(id)) {
                    self.show(index);
                }
            }
            Act::Save => self.save(),
            Act::Close => self.ask_close(self.active),
            Act::Next => self.show((self.active + 1) % count),
            Act::Previous => self.show((self.active + count - 1) % count),
            Act::List => self.config.list = !self.config.list,
            Act::Commands => {
                self.config.commands = !self.config.commands;
                self.commands.typing = self.config.commands;
                (self.commands.selected, self.commands.reveal) = (0, true);
                self.find = None;
            }
            Act::Rename => {
                self.config.list = true;
                self.rename = Some((self.session().id, self.session().name(), true));
            }
            Act::Find if self.find.is_some() => self.find = None,
            Act::Find => {
                self.commands.typing = false;
                self.find = Some(Find { text: String::new(), regex: None, missing: false });
            }
            Act::Copy => {
                if let Some(text) = self.session().selected() {
                    self.copy(text);
                }
            }
            Act::Paste => self.clipboard.request(&TEXT),
            Act::Zoom(step) => {
                let size = if step == 0.0 { Config::default().size } else { self.config.size + step };
                self.config.size = size.clamp(*SIZES.start(), *SIZES.end());
            }
            Act::Scroll(to) => self.session().term.lock().scroll_display(match to {
                Scroll2::PageUp => Scroll::PageUp,
                Scroll2::PageDown => Scroll::PageDown,
                Scroll2::Top => Scroll::Top,
                Scroll2::Bottom => Scroll::Bottom,
            }),
        }
    }

    fn copy(&mut self, text: String) {
        self.clipboard.copy(TEXT.map(|mime| (mime.into(), text.clone().into_bytes())).into());
    }

    fn paste(&mut self, text: String) {
        let mode = self.session().mode();
        // Sin esas marcas, cada salto de línea es un Intro.
        if !mode.contains(TermMode::BRACKETED_PASTE) && text.trim_end_matches(['\n', '\r']).contains('\n') {
            self.dialog = Some(Dialog::Paste(text));
        } else {
            self.session().type_in(keys::paste(&text, mode));
        }
    }

    /// Lo que han pedido los programas.
    fn answer(&mut self) {
        let mut copied = None;
        for (i, session) in self.sessions.iter().enumerate() {
            while let Ok(asked) = session.asked.try_recv() {
                match asked {
                    // La que no se ve no puede cambiar lo copiado.
                    Asked::Copy(text) if i == self.active => copied = Some(text),
                    Asked::Copy(_) => {}
                    Asked::Color(index, answer) if index < alacritty_terminal::term::color::COUNT => {
                        let c = grid::indexed(index, session.term.lock().colors(), &SCHEMES[self.config.scheme].1);
                        session.send(answer(Rgb { r: c.r(), g: c.g(), b: c.b() }).into_bytes());
                    }
                    Asked::Color(..) => {}
                    Asked::Size(answer) => session.send(answer(session.size).into_bytes()),
                }
            }
        }
        if let Some(text) = copied {
            self.copy(text);
        }
    }

    /// La celda de esa terminal que hay ahí, y en qué mitad.
    fn cell_at(&self, pane: &Pane, pos: Pos2) -> ((usize, usize), Side) {
        let Some(letters) = &self.letters else { return ((0, 0), Side::Left) };
        let scale = letters.made.2;
        let cell = |v: f32, size: usize, count: usize| (v * scale / size as f32).clamp(0.0, count.max(1) as f32 - 0.01);
        let x = cell(pos.x - pane.area.min.x - PAD, letters.cell.0, pane.screen.size.0);
        let y = cell(pos.y - pane.area.min.y, letters.cell.1, pane.screen.size.1);
        ((x as usize, y as usize), if x.fract() < 0.5 { Side::Left } else { Side::Right })
    }

    fn point_at(&self, pos: Pos2) -> (Point, Side) {
        let ((column, row), side) = self.cell_at(self.pane(), pos);
        let offset = self.session().term.lock().grid().display_offset();
        (viewport_to_point(offset, Point::new(row, Column(column))), side)
    }

    /// Un clic marca letras; dos, palabras; tres, líneas.
    fn select(&mut self, pos: Pos2, extend: bool) {
        let (point, side) = self.point_at(pos);
        if extend && let Some(selection) = &mut self.session().term.lock().selection {
            selection.update(point, side);
            return;
        }
        let again = self.press.1 == point && self.press.0.elapsed().as_millis() < 400;
        let count = if again { self.press.2 % 3 + 1 } else { 1 };
        self.press = (Instant::now(), point, count, true);
        let kind = [SelectionType::Simple, SelectionType::Semantic, SelectionType::Lines][count as usize - 1];
        self.session().term.lock().selection = Some(Selection::new(kind, point, side));
    }

    /// Sigue seleccionando; al salirse por arriba o por abajo, el texto se mueve.
    fn drag_select(&mut self, ctx: &egui::Context) {
        if !self.press.3 {
            return;
        }
        let Pane { area, screen, .. } = self.pane();
        let bottom = area.min.y + self.letters.as_ref().map_or(0.0, |l| (l.cell.1 * screen.size.1) as f32 / l.made.2);
        let step = if self.pointer.y < area.min.y { 1 } else { -((self.pointer.y > bottom) as i32) };
        if step != 0 {
            self.session().term.lock().scroll_display(Scroll::Delta(step));
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        let (point, side) = self.point_at(self.pointer);
        if let Some(selection) = &mut self.session().term.lock().selection {
            selection.update(point, side);
        }
    }

    fn tell_mouse(&self, (index, pane): (usize, &Pane), button: u8, pressed: bool, m: Modifiers, mode: TermMode) {
        if let Some(bytes) = keys::mouse(button, pressed, self.cell_at(pane, self.pointer).0, m, mode) {
            self.sessions[index].send(bytes);
        }
    }

    fn button(&mut self, button: PointerButton, pressed: bool, m: Modifiers) {
        let free = self.dialog.is_none() && self.settings.is_none() && !self.menu;
        if !pressed {
            if let Some((code, _)) = self.told.take() {
                self.tell_mouse((self.active, self.pane()), code, false, m, self.session().mode());
            }
            self.press.3 &= button != PointerButton::Primary;
            return;
        }
        let Some((index, _)) = self.at(self.pointer).filter(|_| free) else { return };
        if self.buttons.is_some_and(|b| b.contains(self.pointer)) {
            return;
        }
        self.commands.typing = false;
        if index != self.active {
            self.show(index);
        }
        let mode = self.session().mode();
        // Con Mayús, el ratón es de la terminal aunque el programa lo use.
        if mode.intersects(TermMode::MOUSE_MODE) && !m.shift {
            let code = match button {
                PointerButton::Primary => 0,
                PointerButton::Middle => 1,
                PointerButton::Secondary => 2,
                _ => return,
            };
            self.tell_mouse((self.active, self.pane()), code, true, m, mode);
            self.told = Some((code, self.cell_at(self.pane(), self.pointer).0));
            return;
        }
        match button {
            PointerButton::Primary => self.select(self.pointer, m.shift),
            PointerButton::Secondary => self.act(Act::Paste),
            _ => {}
        }
    }

    fn moved(&mut self, pos: Pos2, m: Modifiers) {
        self.pointer = pos;
        let mode = self.session().mode();
        let cell = self.cell_at(self.pane(), pos).0;
        match &mut self.told {
            Some((_, last)) if *last == cell => {}
            Some((code, last)) if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => {
                *last = cell;
                let code = *code + 32;
                self.tell_mouse((self.active, self.pane()), code, true, m, mode);
            }
            _ => {}
        }
    }

    fn roll(&mut self, unit: MouseWheelUnit, delta: f32, m: Modifiers) {
        if m.ctrl {
            self.act(Act::Zoom(delta.signum()));
            return;
        }
        let height = self.letters.as_ref().map_or(18.0, |l| l.cell.1 as f32 / l.made.2);
        self.wheel += if unit == MouseWheelUnit::Point { delta / height } else { delta * 3.0 };
        let lines = self.wheel.trunc();
        self.wheel -= lines;
        let (lines, up) = (lines.abs() as usize, lines > 0.0);
        if lines == 0 {
            return;
        }
        // La que tiene el puntero, aunque no sea la que se usa.
        let Some(over) = self.at(self.pointer) else { return };
        let session = &self.sessions[over.0];
        let mode = session.mode();
        if mode.intersects(TermMode::MOUSE_MODE) && !m.shift {
            for _ in 0..lines {
                self.tell_mouse(over, if up { 64 } else { 65 }, true, m, mode);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && !m.shift {
            // `less` y los demás a pantalla completa no tienen líneas de antes.
            let arrow = keys::key(if up { Key::ArrowUp } else { Key::ArrowDown }, Modifiers::NONE, mode);
            session.send(arrow.unwrap_or_default().repeat(lines));
        } else {
            let lines = if up { lines as i32 } else { -(lines as i32) };
            session.term.lock().scroll_display(Scroll::Delta(lines));
        }
    }

    /// Lo que se escribe es para el programa y no para un campo de la ventana.
    fn ours(&self) -> bool {
        self.find.is_none() && self.rename.is_none() && !self.commands.typing && !self.menu
    }

    fn events(&mut self, ui: &egui::Ui) {
        let events = ui.input(|i| i.events.clone());
        self.menu = egui::Popup::is_any_open(ui.ctx());
        for event in events {
            // Lo que se escribe es del texto, salvo que haya algo delante.
            let ours = self.dialog.is_none() && self.settings.is_none() && self.ours();
            match event {
                Event::Key { key, pressed: true, modifiers, repeat, .. } => {
                    if self.dialog.is_none()
                        && self.settings.is_none()
                        && let Some(act) = shortcut(key, modifiers, self.config.ctrl_v && ours)
                        // Sin otra al lado, esas flechas son del programa.
                        && !(matches!(act, Act::Go(_)) && self.panes.len() == 1)
                    {
                        // Dejar pulsado no abre ni cierra terminales sin parar.
                        if !repeat || matches!(act, Act::Zoom(_) | Act::Scroll(_) | Act::Next | Act::Previous) {
                            self.act(act);
                        }
                    } else if ours && let Some(bytes) = keys::key(key, modifiers, self.session().mode()) {
                        self.session().type_in(bytes);
                    }
                }
                Event::Text(text) if ours => self.session().type_in(text.into_bytes()),
                Event::PointerMoved(pos) => self.moved(pos, ui.input(|i| i.modifiers)),
                Event::PointerButton { pos, button, pressed, modifiers } => {
                    self.pointer = pos;
                    self.button(button, pressed, modifiers);
                }
                Event::MouseWheel { unit, delta, modifiers, .. }
                    if self.text.contains(self.pointer) && self.dialog.is_none() && self.settings.is_none() && !self.menu =>
                {
                    self.roll(unit, delta.y, modifiers | ui.input(|i| i.modifiers));
                }
                Event::WindowFocused(focused) => {
                    self.focused = true;
                    self.tell_focus(focused);
                    self.focused = focused;
                }
                _ => {}
            }
        }
    }

    fn list(&mut self, ui: &mut egui::Ui, area: Rect) {
        let p = palette();
        ui.painter().rect_filled(area, 0.0, p.field);
        let button = Rect::from_min_max(pos2(area.min.x + 8.0, area.max.y - 48.0), area.max - vec2(8.0, 8.0));
        let inner = Rect::from_min_max(area.min + vec2(8.0, 8.0), pos2(area.max.x - 4.0, button.min.y - 8.0));
        let (mut show, mut close, mut rename, mut edit) = (None, None, None, None);
        let (mut menu, mut open, mut forget) = (None, None, None);
        let seen = self.layouts[self.layout()].ids();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
        egui::ScrollArea::vertical().id_salt("terminales").auto_shrink([false, false]).show(&mut child, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, session) in self.sessions.iter().enumerate() {
                let (r, response) = ui.allocate_exact_size(vec2(ui.available_width() - 4.0, 50.0), Sense::click());
                let cross = Rect::from_center_size(r.right_center() - vec2(20.0, 0.0), vec2(28.0, 28.0));
                let on = i == self.active;
                let over = response.contains_pointer();
                let together = self.layouts.iter().map(Layout::ids).find(|l| l.contains(&session.id)).filter(|l| l.len() > 1);
                if on || over || (together.is_some() && seen.contains(&session.id)) {
                    ui.painter().rect_filled(r, 10.0, if on { p.card } else { p.card.gamma_multiply(0.5) });
                }
                // Una raya une las que se ven juntas.
                if let Some(ids) = together {
                    let top = if ids.first() == Some(&session.id) { r.min.y + 12.0 } else { r.min.y - 2.0 };
                    let bottom = if ids.last() == Some(&session.id) { r.max.y - 12.0 } else { r.max.y };
                    let color = if seen.contains(&session.id) { p.accent } else { p.border };
                    ui.painter().vline(r.min.x + 4.0, top..=bottom, Stroke::new(2.0, color));
                }
                let idle = if session.saved.is_some() { icons::PIN } else { PROMPT };
                let (icon, tint, detail) = match (&session.running, session.news) {
                    (Some((name, since)), _) => (BUSY, WORKING, format!("{name} · {}", spoken(since.elapsed()))),
                    (None, true) => (CHECK, p.highlight, "ha terminado".into()),
                    (None, false) if !session.title.is_empty() => (idle, p.muted, short(&session.dir)),
                    (None, false) => (idle, p.muted, parent(&session.dir)),
                };
                icons::paint(ui.painter(), Rect::from_center_size(r.left_center() + vec2(20.0, 0.0), vec2(14.0, 14.0)), icon, tint);
                let width = cross.min.x - r.min.x - 42.0;
                let top = if detail.is_empty() { 16.0 } else { 8.0 };
                if let Some((_, text, new)) = self.rename.as_mut().filter(|r| r.0 == session.id) {
                    let place = Rect::from_min_size(r.min + vec2(34.0, 5.0), vec2(width, 20.0));
                    match name_field(ui, place, text, new) {
                        Some(true) => rename = Some((i, std::mem::take(text))),
                        Some(false) => rename = Some((i, session.title.clone())),
                        None => {}
                    }
                } else {
                    line(ui, r.min + vec2(38.0, top), width, &session.name(), 14.0, if on { p.text } else { p.muted });
                }
                line(ui, r.min + vec2(38.0, 27.0), width, &detail, 12.0, p.muted);
                // Tiene su sitio aunque no se vea: nunca tapa el nombre.
                if on || over {
                    let x = ui.interact(cross, Id::unique(("cerrar", session.id)), Sense::click());
                    if x.hovered() {
                        ui.painter().rect_filled(cross, 7.0, p.hover);
                    }
                    icons::paint(ui.painter(), cross.shrink(9.5), icons::CLOSE, p.muted);
                    if x.on_hover_text("Cerrar").clicked() {
                        close = Some(i);
                        continue;
                    }
                }
                if response.clicked() {
                    show = Some(i);
                }
                response.context_menu(|ui| {
                    ui.set_min_width(260.0);
                    ui.spacing_mut().button_padding = vec2(12.0, 7.0);
                    let save = if session.saved.is_some() { "Dejar de guardarla" } else { "Guardarla" };
                    for (text, keys, act) in [
                        ("Cambiar el nombre", "Ctrl+Mayús+R", Act::Rename),
                        (save, "Ctrl+Mayús+S", Act::Save),
                        ("Partir a la derecha", "Ctrl+Mayús+D", Act::Split(false)),
                        ("Partir abajo", "Ctrl+Mayús+E", Act::Split(true)),
                        ("Cerrar", "Ctrl+Mayús+W", Act::Close),
                    ] {
                        if ui.add(egui::Button::new(text).shortcut_text(keys).wrap_mode(egui::TextWrapMode::Extend)).clicked() {
                            menu = Some((i, act));
                            ui.close();
                        }
                    }
                });
                if response.on_hover_text("Doble clic para cambiarle el nombre").double_clicked() {
                    edit = Some((session.id, session.name(), true));
                }
            }
            // Las guardadas que no están abiertas.
            let closed = self.places.all.iter().filter(|p| !self.sessions.iter().any(|s| s.saved == Some(p.id)));
            for (n, place) in closed.enumerate() {
                if n == 0 {
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.label(egui::RichText::new("Guardadas").size(12.0).color(p.muted));
                    });
                }
                let (r, response) = ui.allocate_exact_size(vec2(ui.available_width() - 4.0, 50.0), Sense::click());
                let bin = Rect::from_center_size(r.right_center() - vec2(20.0, 0.0), vec2(28.0, 28.0));
                icons::paint(ui.painter(), Rect::from_center_size(r.left_center() + vec2(20.0, 0.0), vec2(14.0, 14.0)), icons::PIN, p.muted);
                if response.contains_pointer() {
                    ui.painter().rect_filled(r, 10.0, p.card.gamma_multiply(0.5));
                    let x = ui.interact(bin, Id::unique(("olvidar", place.id)), Sense::click());
                    if x.hovered() {
                        ui.painter().rect_filled(bin, 7.0, p.hover);
                    }
                    icons::paint(ui.painter(), bin.shrink(7.5), icons::TRASH, p.muted);
                    if x.on_hover_text("Quitar de guardadas").clicked() {
                        forget = Some(place.id);
                        continue;
                    }
                }
                let width = bin.min.x - r.min.x - 42.0;
                line(ui, r.min + vec2(38.0, 8.0), width, &place.name, 14.0, p.muted);
                line(ui, r.min + vec2(38.0, 27.0), width, &short(&place.dir), 12.0, p.muted);
                if response.on_hover_text(format!("Abrir en {}", short(&place.dir))).clicked() {
                    open = Some(place.id);
                }
            }
        });
        if let Some((i, name)) = rename {
            let session = &mut self.sessions[i];
            session.title = name.trim().chars().take(60).collect();
            self.rename = None;
            if let Some(id) = session.saved
                && self.places.all.iter().any(|p| p.id == id && p.name != session.name())
                && let Err(e) = self.places.rename(id, session.name())
            {
                self.message = Some(format!("{e:#}"));
            }
        }
        if let Some((i, act)) = menu {
            self.show(i);
            self.act(act);
        }
        if let Some(id) = open {
            self.open_saved(id);
        }
        if let Some(Err(e)) = forget.map(|id| self.places.remove(id)) {
            self.message = Some(format!("{e:#}"));
        }
        if edit.is_some() {
            self.rename = edit;
        }
        let response = ui.interact(button, Id::unique("nueva"), Sense::click());
        ui.painter().rect_filled(button, 10.0, if response.hovered() { p.highlight } else { p.accent });
        let text = ui.painter().layout_no_wrap("Terminal nueva".into(), FontId::proportional(14.0), p.on_accent);
        let start = button.center() - vec2(text.size().x / 2.0 - 11.0, text.size().y / 2.0);
        icons::paint(ui.painter(), Rect::from_center_size(pos2(start.x - 15.0, button.center().y), vec2(11.0, 11.0)), PLUS, p.on_accent);
        ui.painter().galley(start, text, p.on_accent);
        if response.on_hover_text("Ctrl+Mayús+T").clicked() {
            self.act(Act::New);
        }
        if let Some(i) = show {
            self.show(i);
        }
        if let Some(i) = close {
            self.ask_close(i);
        }
    }

    fn bar(&mut self, ui: &mut egui::Ui, area: Rect) {
        let p = palette();
        let middle = area.center().y;
        ui.painter().hline(area.x_range(), area.max.y - 0.5, Stroke::new(1.0, p.card));
        let mut right = area.max.x - 10.0;
        let mut button = |ui: &mut egui::Ui, icon: Option<Icon>, name: &str, on: bool| {
            let r = Rect::from_min_max(pos2(right - 32.0, middle - 16.0), pos2(right, middle + 16.0));
            right -= 36.0;
            let response = ui.interact(r, Id::unique(name), Sense::click());
            if response.hovered() || on {
                ui.painter().rect_filled(r, 8.0, if on { p.card } else { p.hover });
            }
            match icon {
                Some(icon) => icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(15.0, 15.0)), icon, p.muted),
                None => drop(ui.painter().text(r.center(), Align2::CENTER_CENTER, "⚙", FontId::proportional(18.0), p.muted)),
            }
            response.on_hover_text(name).clicked()
        };
        if button(ui, None, "Ajustes", self.settings.is_some()) {
            self.settings = match self.settings.take() {
                Some(open) => {
                    open.cancel(ui.ctx());
                    None
                }
                None => Some(Box::new(Settings::new(self.config.clone()))),
            };
        }
        if button(ui, Some(icons::SEARCH), "Buscar (Ctrl+Mayús+F)", self.find.is_some()) {
            self.act(Act::Find);
        }
        if button(ui, Some(CLOCK), "Historial de órdenes (Ctrl+Mayús+H)", self.config.commands) {
            self.act(Act::Commands);
        }
        if button(ui, Some(PANEL), "Lista de terminales (Ctrl+Mayús+L)", self.config.list) {
            self.act(Act::List);
        }
        if !self.config.list && button(ui, Some(PLUS), "Terminal nueva (Ctrl+Mayús+T)", false) {
            self.act(Act::New);
        }
        // En una ventana estrecha manda la carpeta.
        if area.width() >= 620.0 {
            if button(ui, Some(SPLIT_DOWN), "Partir abajo (Ctrl+Mayús+E)", false) {
                self.act(Act::Split(true));
            }
            if button(ui, Some(SPLIT), "Partir a la derecha (Ctrl+Mayús+D)", false) {
                self.act(Act::Split(false));
            }
            if button(ui, Some(icons::PIN), "Guardar esta terminal (Ctrl+Mayús+S)", self.session().saved.is_some()) {
                self.act(Act::Save);
            }
        }
        let session = self.session();
        let room = right - area.min.x - 48.0;
        let icon = |x: f32, size: f32| Rect::from_center_size(pos2(x, middle), vec2(size, size));
        let branch = session.branch();
        icons::paint(ui.painter(), icon(area.min.x + 24.0, 15.0), FOLDER, p.highlight);
        let text = match &self.message {
            Some(message) => message.clone(),
            None => trail(&session.dir),
        };
        let kept = if branch.is_some() { room * 0.6 } else { room };
        let used = line(ui, pos2(area.min.x + 40.0, middle - 8.5), kept, &text, 14.0, p.highlight);
        if let Some(branch) = branch {
            let x = area.min.x + 40.0 + used + 22.0;
            icons::paint(ui.painter(), icon(x, 14.0), BRANCH, p.muted);
            line(ui, pos2(x + 13.0, middle - 7.5), right - x - 20.0, &branch, 13.0, p.muted);
        }
    }

    fn find_bar(&mut self, ui: &mut egui::Ui, area: Rect) {
        let p = palette();
        ui.painter().hline(area.x_range(), area.max.y - 0.5, Stroke::new(1.0, p.card));
        let Some(find) = &mut self.find else { return };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area.shrink2(vec2(16.0, 7.0))));
        let (mut older, mut newer, mut close) = (false, false, false);
        child.horizontal_centered(|ui| {
            let field = egui::TextEdit::singleline(&mut find.text).hint_text("Buscar en lo que ha salido").desired_width(280.0);
            let field = ui.add(field.id(Id::unique("buscar")));
            field.request_focus();
            if field.changed() {
                find.regex = literal(&find.text);
                find.missing = false;
                self.sessions[self.active].term.lock().selection = None;
                older = find.regex.is_some();
            }
            ui.input_mut(|i| {
                newer |= i.consume_key(Modifiers::SHIFT, Key::Enter);
                older |= i.consume_key(Modifiers::NONE, Key::Enter);
                close |= i.consume_key(Modifiers::NONE, Key::Escape);
            });
            older |= ui.button("Anterior").on_hover_text("Intro").clicked();
            newer |= ui.button("Siguiente").on_hover_text("Mayús+Intro").clicked();
            close |= ui.button("Cerrar").on_hover_text("Esc").clicked();
            if find.missing {
                ui.label(egui::RichText::new("No aparece").color(p.muted));
            }
        });
        if let Some(regex) = find.regex.as_mut().filter(|_| older || newer) {
            find.missing = !self.sessions[self.active].find(regex, !newer);
        }
        if close {
            self.find = None;
        }
    }

    /// Pone cada terminal en su sitio, con la raya que las separa: se arrastra
    /// para dar más a una, y con doble clic quedan iguales.
    fn arrange(&mut self, ui: &mut egui::Ui) {
        let p = palette();
        let layout = self.layout();
        let mut out: (Vec<(u64, Rect)>, Vec<Edge>) = Default::default();
        self.layouts[layout].places(self.text, &mut out);
        for (n, edge) in out.1.iter().enumerate() {
            let response = ui.interact(edge.rect, Id::unique(("raya", n)), Sense::click_and_drag());
            let cursor = if edge.down { CursorIcon::ResizeVertical } else { CursorIcon::ResizeHorizontal };
            let response = response.on_hover_and_drag_cursor(cursor);
            let share = match response.interact_pointer_pos() {
                _ if response.double_clicked() => Some(0.5),
                Some(at) if response.dragged() => Some(share_at(edge, at)),
                _ => None,
            };
            if let (Some(share), Some(now)) = (share, self.layouts[layout].share_mut(n)) {
                *now = share;
                ui.ctx().request_repaint();
            }
            let color = if response.hovered() || response.dragged() { p.accent } else { p.border };
            let (middle, stroke) = (edge.rect.center(), Stroke::new(1.0, color));
            if edge.down {
                ui.painter().hline(edge.rect.x_range(), middle.y.floor() + 0.5, stroke);
            } else {
                ui.painter().vline(middle.x.floor() + 0.5, edge.rect.y_range(), stroke);
            }
        }
        self.panes.truncate(out.0.len());
        self.panes.resize_with(out.0.len(), Pane::default);
        for (pane, (id, area)) in self.panes.iter_mut().zip(out.0) {
            (pane.id, pane.area) = (id, area);
        }
        if self.panes.len() > 1 {
            // En el hueco de encima: no tapa ninguna línea.
            let area = self.pane().area;
            let mark = Rect::from_min_max(pos2(area.min.x, area.min.y - 4.0), pos2(area.max.x, area.min.y - 2.0));
            ui.painter().rect_filled(mark, 0.0, p.accent);
        }
    }

    /// Al pasar por una orden, copiarla o volver a ponerla en la línea. Van
    /// junto al tiempo, donde no hay texto.
    fn order_buttons(&mut self, ui: &mut egui::Ui, over: bool) {
        let buttons = self.buttons.take();
        // Los botones están encima del texto y también cuentan.
        let over = over || ui.input(|i| i.pointer.hover_pos()).is_some_and(|at| buttons.is_some_and(|b| b.contains(at)));
        let over = self.at(self.pointer).filter(|_| over && self.dialog.is_none() && !self.press.3 && !self.menu);
        let pointed = over.map(|(_, pane)| (pane.id, self.cell_at(pane, self.pointer).0.1));
        if pointed != self.pointed {
            self.pointed = pointed;
            // Al pasar por encima, el tiempo puede ocupar otro sitio.
            ui.ctx().request_repaint();
        }
        let (Some((id, row)), Some((index, pane)), Some(letters)) = (pointed, self.at(self.pointer), &self.letters) else { return };
        let session = &self.sessions[index];
        let Some(mark) = pane.screen.marks.iter().find(|m| m.rows.contains(&row)) else { return };
        let (number, Some((row, column))) = (mark.number, mark.room) else { return };
        let p = palette();
        let cell = vec2(letters.cell.0 as f32, letters.cell.1 as f32) / letters.made.2;
        let size = vec2(cell.x * 3.5, cell.y);
        let end = pane.area.min + vec2(PAD + (column as f32 - 1.0) * cell.x, row as f32 * cell.y);
        // Con algo en marcha, lo que se pegue sería para ese programa.
        let idle = session.running.is_none();
        let copied = self.copied.filter(|(from, n, at)| (*from, *n) == (id, number) && at.elapsed().as_millis() < 1200);
        let (mut text, mut x) = (None, end.x);
        let buttons = [(AGAIN, "Ponerla otra vez en la línea, sin ejecutarla", idle), (COPY, "Copiar la orden", true)];
        for (icon, what, _) in buttons.into_iter().filter(|b| b.2) {
            let r = Rect::from_min_size(pos2(x - size.x, end.y), size);
            x -= size.x;
            let response = ui.interact(r, Id::unique(what), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            if response.hovered() {
                ui.painter().rect_filled(r, 5.0, p.card);
            }
            let icon = if what.starts_with("Copiar") && copied.is_some() { CHECK } else { icon };
            let color = if response.hovered() { p.text } else { p.muted };
            let side = (cell.y * 0.7).min(14.0);
            icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(side, side)), icon, color);
            if response.on_hover_text(what).clicked() {
                text = session.order_text(number).map(|t| (t, what.starts_with("Copiar")));
            }
        }
        self.buttons = Some(Rect::from_min_max(pos2(x, end.y), pos2(end.x, end.y + size.y)));
        match text {
            Some((text, true)) => {
                self.copied = Some((id, number, Instant::now()));
                ui.ctx().request_repaint_after(Duration::from_millis(1250));
                self.copy(text);
            }
            Some((text, false)) => {
                if index != self.active {
                    self.show(index);
                }
                self.paste(text);
            }
            None => {}
        }
    }

    /// Las órdenes de antes: al pinchar una se pega, y ejecutarla es cosa de
    /// quien la lee.
    fn commands_panel(&mut self, ui: &mut egui::Ui, area: Rect) {
        let p = palette();
        self.commands.history.refresh();
        ui.painter().rect_filled(area, 0.0, p.field);
        let Commands { history, text, selected, reveal, typing } = &mut self.commands;
        let free = self.dialog.is_none() && self.rename.is_none();
        let (mut chosen, mut close) = (None, false);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area.shrink2(vec2(10.0, 10.0))));
        let ui = &mut child;
        let field = egui::TextEdit::singleline(text).hint_text("Buscar en el historial").background_color(p.card).desired_width(f32::INFINITY);
        let field = ui.add(field.id(Id::unique("historial")).margin(vec2(8.0, 6.0)));
        *typing |= field.is_pointer_button_down_on() && free;
        if *typing && free {
            field.request_focus();
            ui.input_mut(|i| {
                close = i.consume_key(Modifiers::NONE, Key::Escape);
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    chosen = Some(*selected);
                }
                let (up, down) =
                    (i.count_and_consume_key(Modifiers::NONE, Key::ArrowUp), i.count_and_consume_key(Modifiers::NONE, Key::ArrowDown));
                *reveal |= up + down > 0;
                *selected = (*selected + down).saturating_sub(up);
            });
        }
        if field.changed() {
            history.search(text);
            (*selected, *reveal) = (0, true);
        }
        *selected = (*selected).min(history.len().saturating_sub(1));
        ui.add_space(4.0);
        if history.len() == 0 {
            let why = if text.trim().is_empty() { "Aún no hay órdenes guardadas" } else { "No aparece ninguna" };
            ui.label(egui::RichText::new(why).color(p.muted));
        }
        egui::ScrollArea::vertical().id_salt("órdenes").auto_shrink([false, false]).show_viewport(ui, |ui, view| {
            ui.set_height(history.len() as f32 * ROW);
            let origin = ui.max_rect().min;
            let width = ui.max_rect().width() - 4.0;
            let place = |i: usize| Rect::from_min_size(origin + vec2(0.0, i as f32 * ROW), vec2(width, ROW - 2.0));
            if std::mem::take(reveal) {
                ui.scroll_to_rect(place(*selected), None);
            }
            let first = (view.min.y / ROW).max(0.0) as usize;
            for i in first..((view.max.y / ROW).ceil() as usize).min(history.len()) {
                let (r, Some(command)) = (place(i), history.get(i)) else { continue };
                let response = ui.interact(r, Id::unique(("orden", i)), Sense::click());
                if response.hovered() || (*typing && i == *selected) {
                    ui.painter().rect_filled(r, 8.0, p.card);
                }
                let mut job = LayoutJob::simple(command.into(), FontId::monospace(13.0), p.text, width - 16.0);
                job.wrap.max_rows = 2;
                job.wrap.break_anywhere = true;
                let galley = ui.painter().layout_job(job);
                let cut = galley.elided;
                ui.painter().galley(pos2(r.min.x + 8.0, r.center().y - galley.size().y / 2.0), galley, p.text);
                if response.clicked() {
                    chosen = Some(i);
                }
                if cut {
                    response.on_hover_text(command);
                }
            }
        });
        let command = chosen.and_then(|i| self.commands.history.get(i)).map(String::from);
        if close {
            self.act(Act::Commands);
        }
        if let Some(command) = command {
            self.commands.typing = false;
            if !std::mem::take(&mut self.commands.text).is_empty() {
                self.commands.history.search("");
                (self.commands.selected, self.commands.reveal) = (0, true);
            }
            self.find = None;
            self.paste(command);
        }
    }

    fn ask(&mut self, ui: &mut egui::Ui) {
        let Some(dialog) = &self.dialog else { return };
        let p = palette();
        let (title, detail, yes) = match dialog {
            Dialog::Close(_, name) => {
                ("¿Cerrar esta terminal?".to_string(), format!("Se parará lo que tiene en marcha:\n{name}"), "Cerrar")
            }
            Dialog::Quit(names) => {
                let title = match names.len() {
                    1 => "Hay algo en marcha. ¿Cerrar la ventana?".into(),
                    n => format!("Hay {n} cosas en marcha. ¿Cerrar la ventana?"),
                };
                let more = if names.len() > 5 { "\n…" } else { "" };
                (title, format!("{}{more}", names[..names.len().min(5)].join("\n")), "Cerrar todo")
            }
            Dialog::Paste(text) => {
                let lines: Vec<_> = text.trim_end().lines().collect();
                let more = if lines.len() > 8 { "\n…" } else { "" };
                let shown = lines[..lines.len().min(8)].join("\n");
                (format!("¿Pegar {} líneas?", lines.len()), format!("Cada una se ejecutará al momento:\n{shown}{more}"), "Pegar")
            }
        };
        let (mut accept, mut cancel) = (false, false);
        // Lo de debajo no se puede pulsar mientras tanto.
        ui.interact(ui.ctx().content_rect(), Id::unique("tapa"), Sense::click_and_drag());
        let screen = ui.ctx().content_rect();
        let width = (screen.width() - 48.0).min(460.0);
        egui::Area::new(Id::unique("pregunta")).order(egui::Order::Foreground).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(
            ui.ctx(),
            |ui| {
                let frame = egui::Frame::new().fill(p.card).stroke(Stroke::new(1.0, p.border)).corner_radius(12.0);
                frame.inner_margin(20.0).show(ui, |ui| {
                    ui.set_width(width - 40.0);
                    ui.label(egui::RichText::new(title).size(16.0).color(p.text));
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(detail).size(13.0).color(p.muted));
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        let main = egui::Button::new(egui::RichText::new(yes).color(p.on_accent)).fill(p.accent);
                        accept = ui.add_sized([120.0, 34.0], main).clicked();
                        cancel = ui.add_sized([100.0, 34.0], egui::Button::new("Cancelar")).clicked();
                    });
                });
            },
        );
        ui.input(|i| {
            for event in &i.events {
                match event {
                    Event::Key { key: Key::Enter, pressed: true, repeat: false, .. } => accept = true,
                    Event::Key { key: Key::Escape, pressed: true, .. } => cancel = true,
                    _ => {}
                }
            }
        });
        if cancel {
            self.dialog = None;
        } else if accept {
            match self.dialog.take() {
                Some(Dialog::Close(id, _)) => self.drop_session(id),
                Some(Dialog::Quit(_)) => self.quit = true,
                Some(Dialog::Paste(text)) => {
                    let mode = self.session().mode();
                    self.session().type_in(keys::paste(&text, mode));
                }
                None => {}
            }
        }
    }

    fn show_settings(&mut self, ui: &mut egui::Ui, area: Rect) {
        let Some(settings) = &mut self.settings else { return };
        let inner = area.shrink2(vec2(24.0, 14.0));
        let inner = Rect::from_min_size(inner.min, vec2(inner.width().min(620.0), inner.height()));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
        match settings.show(&mut child) {
            Outcome::Open => {}
            Outcome::Closed => self.settings = None,
            Outcome::Saved => {
                let list = self.config.list;
                self.saved = settings.config.clone();
                self.config = Config { list, commands: self.config.commands, ..self.saved.clone() };
                for session in &self.sessions {
                    session.term.lock().set_options(term_config(self.config.history));
                }
            }
        }
    }
}

impl App for Window {
    fn repaint(&mut self, _: usize, canvas: &mut Canvas, scale: f32, Frames { kept, shown, now }: Frames) -> Option<Vec<PxRect>> {
        let px = |v: f32, max: usize| ((v * scale).round() as i32).clamp(0, max as i32);
        let (width, height) = (canvas.width, canvas.height);
        let pixels = |r: Rect| [px(r.min.x, width), px(r.min.y, height), px(r.max.x, width), px(r.max.y, height)];
        let areas: Vec<_> = self.panes.iter().map(|p| pixels(p.area)).collect();
        let mut ready = vec![false; areas.len()];
        if self.settings.is_none() {
            let made = (self.config.font.clone(), self.config.size, scale);
            if self.letters.as_ref().is_none_or(|l| l.made != made) {
                self.letters = Some(Letters::new(&made.0, made.1, made.2));
                self.wiped = now;
            }
            if self.painted != areas {
                self.painted.clone_from(&areas);
                self.wiped = now;
            }
            let (cw, ch) = self.letters.as_ref().expect("recién hechas").cell;
            let pad = (PAD * scale).round() as usize;
            let active = self.session().id;
            for ((pane, area), ready) in self.panes.iter_mut().zip(&areas).zip(&mut ready) {
                if self.wiped == now {
                    pane.screen.restart(now);
                }
                let room = ((area[2] - area[0]).max(0) as usize, (area[3] - area[1]).max(0) as usize);
                // Donde no cabe ni una fila no se pinta.
                *ready = room.1 >= ch.max(20) && room.0 >= 2 * pad + 2 * cw;
                let Some(session) = self.sessions.iter_mut().find(|s| s.id == pane.id).filter(|_| *ready) else { continue };
                pane.screen.size = ((room.0 - 2 * pad) / cw, room.1 / ch);
                let size = WindowSize {
                    num_lines: pane.screen.size.1 as u16,
                    num_cols: pane.screen.size.0 as u16,
                    cell_width: cw as u16,
                    cell_height: ch as u16,
                };
                let differs = |a: &WindowSize| (a.num_lines, a.num_cols, a.cell_width, a.cell_height);
                if differs(&session.size) != differs(&size) {
                    session.resize(size);
                }
                session.take_fresh();
                let used = pane.id == active;
                // En este orden: así los coge también quien lee del programa.
                let term = session.term.lock();
                let orders = session.orders();
                let look = Look {
                    scheme: &SCHEMES[self.config.scheme].1,
                    focused: used && self.focused && self.dialog.is_none() && self.rename.is_none() && !self.commands.typing,
                    search: self.find.as_mut().filter(|_| used).and_then(|f| f.regex.as_mut()),
                    orders: &orders,
                    pointed: self.pointed.filter(|p| p.0 == pane.id).map(|p| p.1),
                };
                pane.screen.collect(&term, look, now);
            }
        }
        let shows = || self.panes.iter().zip(&areas).zip(&ready).filter(|(_, ready)| **ready).map(|(pane, _)| pane);
        if shown > 0 && self.wiped <= shown && !shows().any(|(pane, _)| pane.screen.newer(shown)) {
            return Some(vec![]);
        }
        // Lo que queda entre unas y otras también.
        let whole = if kept == 0 { [0, 0, width as i32, height as i32] } else { pixels(self.text) };
        let wiped = kept == 0 || self.wiped > kept;
        if wiped {
            for y in whole[1]..whole[3] {
                canvas.pixels[y as usize * width..][whole[0] as usize..whole[2] as usize].fill(palette().bg);
            }
        }
        let mut parts = vec![];
        if let Some(letters) = &mut self.letters {
            for (pane, area) in self.panes.iter().zip(&areas).zip(&ready).filter(|(_, ready)| **ready).map(|(pane, _)| pane) {
                parts.extend(pane.screen.paint(canvas, *area, letters, kept));
            }
        }
        Some(if wiped { vec![whole] } else { parts })
    }

    fn ui(&mut self, _: usize, ui: &mut egui::Ui) {
        if self.ctx.is_none() {
            self.ctx = Some(ui.ctx().clone());
            if let Some(waker) = Waker::of(ui.ctx()) {
                let _ = self.waker.set(waker);
            }
        }
        if let Some(Some((_, text))) = self.clipboard.received() {
            self.paste(String::from_utf8_lossy(&text).into_owned());
        }
        self.answer();
        if self.places.refresh() {
            // Otra ventana puede haberla quitado.
            for session in &mut self.sessions {
                session.saved = session.saved.filter(|id| self.places.all.iter().any(|p| p.id == *id));
            }
        }
        self.events(ui);
        for id in self.sessions.iter().filter(|s| s.ended()).map(|s| s.id).collect::<Vec<_>>() {
            self.drop_session(id);
        }
        if self.quit {
            return;
        }
        let seen = self.layouts[self.layout()].ids();
        let mut again: Option<Duration> = None;
        for session in &mut self.sessions {
            session.take_fresh();
            if let Some(wait) = session.look(seen.contains(&session.id)) {
                again = Some(again.map_or(wait, |a| a.min(wait)));
            }
        }
        if let Some(wait) = again {
            ui.ctx().request_repaint_after(wait);
        }

        let whole = ui.ctx().content_rect();
        // En una ventana estrecha manda el texto.
        let commands = self.config.commands && self.settings.is_none();
        let commands = if commands { COMMANDS.min(whole.width() / 2.0) } else { 0.0 };
        self.commands.typing &= commands > 0.0;
        let list = if self.config.list && whole.width() - commands >= 480.0 { LIST } else { 0.0 };
        if list == 0.0 {
            self.rename = None;
        }
        let rest = Rect::from_min_max(pos2(whole.min.x + list, whole.min.y), whole.max);
        let bar = Rect::from_min_size(rest.min, vec2(rest.width(), BAR));
        let find = if self.find.is_some() && self.settings.is_none() { BAR } else { 0.0 };
        self.text = Rect::from_min_max(pos2(rest.min.x, bar.max.y + find + 6.0), whole.max - vec2(commands, 6.0));
        let text = ui.interact(self.text, Id::unique("texto"), Sense::click_and_drag());
        if self.settings.is_none() && self.ours() {
            // Tabulador y flechas son del programa, no para pasar entre botones.
            text.request_focus();
            let all = egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
            ui.memory_mut(|m| m.set_focus_lock_filter(text.id, all));
        }
        if list > 0.0 {
            self.list(ui, Rect::from_min_size(whole.min, vec2(list, whole.height())));
        }
        self.bar(ui, bar);
        if find > 0.0 {
            self.find_bar(ui, Rect::from_min_size(pos2(rest.min.x, bar.max.y), vec2(rest.width() - commands, find)));
        }
        if commands > 0.0 {
            self.commands_panel(ui, Rect::from_min_max(pos2(whole.max.x - commands, bar.max.y), whole.max));
        }
        if self.settings.is_some() {
            self.show_settings(ui, self.text);
        } else {
            self.arrange(ui);
            self.drag_select(ui.ctx());
            self.order_buttons(ui, text.contains_pointer());
            let over = self.at(self.pointer).map_or(self.active, |(i, _)| i);
            let program = self.sessions[over].mode().intersects(TermMode::MOUSE_MODE) && !ui.input(|i| i.modifiers.shift);
            if text.contains_pointer() && self.at(self.pointer).is_some() && self.dialog.is_none() && !program {
                ui.ctx().set_cursor_icon(CursorIcon::Text);
            }
        }
        self.ask(ui);
    }

    fn finished(&self) -> bool {
        self.quit
    }

    fn close(&mut self) -> bool {
        let busy: Vec<_> = self.sessions.iter_mut().filter_map(Session::check_busy).collect();
        if !busy.is_empty() {
            self.dialog = Some(Dialog::Quit(busy));
            return false;
        }
        true
    }

    fn clipboard(&mut self) -> Option<&mut Clipboard> {
        Some(&mut self.clipboard)
    }

    fn title(&self) -> Option<String> {
        let session = self.session();
        Some(match &session.running {
            Some((name, _)) => format!("{name} · {}", session.name()),
            None => session.name(),
        })
    }

    fn min_size(&self) -> Option<(u32, u32)> {
        Some((360, 220))
    }
}

fn shortcut(key: Key, m: Modifiers, ctrl_v: bool) -> Option<Act> {
    if m.alt {
        return None;
    }
    Some(match (m.ctrl, m.shift, key) {
        (true, true, Key::T) => Act::New,
        (true, true, Key::D) => Act::Split(false),
        (true, true, Key::E) => Act::Split(true),
        (true, true, Key::S) => Act::Save,
        (true, true, Key::ArrowLeft) => Act::Go(Way::Left),
        (true, true, Key::ArrowRight) => Act::Go(Way::Right),
        (true, true, Key::ArrowUp) => Act::Go(Way::Up),
        (true, true, Key::ArrowDown) => Act::Go(Way::Down),
        (true, true, Key::W) => Act::Close,
        (true, true, Key::L) => Act::List,
        (true, true, Key::H) => Act::Commands,
        (true, true, Key::R) => Act::Rename,
        (true, true, Key::F) => Act::Find,
        (true, true, Key::C) => Act::Copy,
        (true, true, Key::V) | (false, true, Key::Insert) => Act::Paste,
        (true, false, Key::V) if ctrl_v => Act::Paste,
        (true, false, Key::Tab | Key::PageDown) => Act::Next,
        (true, true, Key::Tab) | (true, false, Key::PageUp) => Act::Previous,
        (true, _, Key::Plus | Key::Equals) => Act::Zoom(1.0),
        (true, false, Key::Minus) => Act::Zoom(-1.0),
        (true, false, Key::Num0) => Act::Zoom(0.0),
        (false, true, Key::PageUp) => Act::Scroll(Scroll2::PageUp),
        (false, true, Key::PageDown) => Act::Scroll(Scroll2::PageDown),
        (false, true, Key::Home) => Act::Scroll(Scroll2::Top),
        (false, true, Key::End) => Act::Scroll(Scroll2::Bottom),
        _ => return None,
    })
}

/// El campo del nombre. Al acabar devuelve si vale lo escrito.
fn name_field(ui: &mut egui::Ui, place: Rect, text: &mut String, new: &mut bool) -> Option<bool> {
    let id = Id::unique("nombre");
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place));
    let field = child.add(egui::TextEdit::singleline(text).id(id).desired_width(place.width()).char_limit(60));
    if std::mem::take(new) {
        // Con todo marcado, escribir lo sustituye.
        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        let all = egui::text::CCursorRange::two(egui::text::CCursor::default(), egui::text::CCursor::new(text.chars().count()));
        state.cursor.set_char_range(Some(all));
        state.store(ui.ctx(), id);
        field.request_focus();
        return None;
    }
    (!field.has_focus()).then(|| !ui.input(|i| i.key_pressed(Key::Escape)))
}

/// Una línea que, si no cabe, acaba en puntos suspensivos. Devuelve su ancho.
fn line(ui: &egui::Ui, at: Pos2, width: f32, text: &str, size: f32, color: Color32) -> f32 {
    let mut job = LayoutJob::simple_singleline(text.into(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(10.0));
    let galley = ui.painter().layout_job(job);
    let used = galley.size().x;
    ui.painter().galley(at, galley, color);
    used
}

/// La carpeta con la virgulilla de la personal.
fn short(dir: &Path) -> String {
    match std::env::var_os("HOME").and_then(|home| dir.strip_prefix(home).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => dir.display().to_string(),
    }
}

/// Dónde está, sin repetir el nombre de la propia carpeta.
fn parent(dir: &Path) -> String {
    let text = short(dir);
    match text.rsplit_once('/') {
        None | Some(("", "")) => String::new(),
        Some(("", _)) => "en /".into(),
        Some((parent, _)) => format!("en {parent}"),
    }
}

/// Las dos últimas carpetas, o más si caben en poco.
fn trail(dir: &Path) -> String {
    let text = short(dir);
    let parts: Vec<_> = text.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() <= 3 { text } else { format!("… / {}", parts[parts.len() - 2..].join(" / ")) }
}

fn spoken(time: Duration) -> String {
    match time.as_secs() {
        s @ 0..60 => format!("{s} s"),
        s @ 60..3600 => format!("{} min", s / 60),
        s => format!("{} h {} min", s / 3600, s / 60 % 60),
    }
}
