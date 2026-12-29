//! Una terminal abierta: su programa, su pantalla y qué está haciendo.

use crate::orders::Orders;
use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::{Dimensions, Scroll},
    index::{Boundary, Direction, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{Config, Term, TermMode, cell::Cell, search::RegexSearch, test::TermSize},
    tty,
    vte::ansi::Rgb,
};
use anyhow::{Context, Result};
use rustix::termios::tcgetpgrp;
use std::{
    collections::HashMap,
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};

/// Vacío hasta que la ventana se dibuja: su primer fotograma ya lo mira todo.
type Wake = Arc<OnceLock<ui_kit::Waker>>;

fn wake(waker: &Wake) {
    if let Some(waker) = waker.get() {
        waker.wake();
    }
}

/// Cada cuánto se mira, como mucho, qué hace una terminal que no para de escribir.
const LOOK: Duration = Duration::from_millis(250);

/// Lo que pide el programa y tiene que contestar la ventana.
pub enum Asked {
    Copy(String),
    Color(usize, Arc<dyn Fn(Rgb) -> String + Sync + Send>),
    Size(Arc<dyn Fn(WindowSize) -> String + Sync + Send>),
}

#[derive(Clone)]
pub struct Listener {
    waker: Wake,
    /// Ha escrito algo que la ventana aún no ha mirado.
    fresh: Arc<AtomicBool>,
    ended: Arc<AtomicBool>,
    asked: Sender<Asked>,
    pty: Arc<OnceLock<EventLoopSender>>,
    orders: Arc<Mutex<Orders>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        match event {
            // Se contesta desde aquí: quien pregunta está esperando.
            Event::PtyWrite(text) => {
                if let Some(pty) = self.pty.get() {
                    let _ = pty.send(Msg::Input(text.into_bytes().into()));
                }
                return;
            }
            Event::Wakeup => {
                // Con un aviso sin atender basta: la ventana lo leerá todo.
                if !self.fresh.swap(true, Relaxed) {
                    wake(&self.waker);
                }
                return;
            }
            // Detrás viene siempre el indicador o lo que escriba la orden.
            Event::Title(title) => {
                if let Ok(mut orders) = self.orders.lock() {
                    orders.told(&title);
                }
                return;
            }
            Event::Exit | Event::ChildExit(_) => self.ended.store(true, Relaxed),
            Event::ClipboardStore(_, text) => drop(self.asked.send(Asked::Copy(text))),
            Event::ColorRequest(index, answer) => drop(self.asked.send(Asked::Color(index, answer))),
            Event::TextAreaSizeRequest(answer) => drop(self.asked.send(Asked::Size(answer))),
            _ => return,
        }
        wake(&self.waker);
    }
}

pub struct Session {
    pub id: u64,
    /// El nombre que se le ha puesto. Vacío, el de la carpeta.
    pub title: String,
    /// Con qué número está guardada.
    pub saved: Option<u64>,
    pub term: Arc<FairMutex<Term<Listener>>>,
    pub asked: Receiver<Asked>,
    pub size: WindowSize,
    /// Carpeta en la que está, y su rama de git.
    pub dir: PathBuf,
    branch: Arc<Mutex<Option<String>>>,
    /// El programa que tiene delante, si no es el shell, y desde cuándo.
    pub running: Option<(String, Instant)>,
    /// Ha terminado algo mientras se miraba otra.
    pub news: bool,
    /// Se abrió para una orden: mientras exista, está en marcha.
    command: bool,
    listener: Listener,
    pty: EventLoopSender,
    master: File,
    child: u32,
    front: Option<i32>,
    looked: Instant,
    /// Hay algo escrito desde la última vez que se miró qué hace.
    stale: bool,
}

pub struct Launch {
    pub dir: Option<PathBuf>,
    pub command: Vec<String>,
    pub history: usize,
}

pub fn term_config(history: usize) -> Config {
    Config { scrolling_history: history, ..Config::default() }
}

impl Session {
    pub fn start(id: u64, launch: &Launch, size: WindowSize, waker: Wake) -> Result<Self> {
        // Bash apunta cada orden al acabarla y no al cerrar, para que salga en el
        // panel del historial, y dice cuándo empieza y acaba.
        let orders = Orders::new();
        let prompt = orders.prompt_command(&std::env::var("PROMPT_COMMAND").unwrap_or_default());
        let env = [
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("TERM_PROGRAM", "term-rs"),
            ("PROMPT_COMMAND", &prompt),
        ];
        let options = tty::Options {
            shell: launch.command.split_first().map(|(program, args)| tty::Shell::new(program.clone(), args.to_vec())),
            working_directory: launch.dir.clone(),
            env: HashMap::from(env.map(|(k, v)| (k.into(), v.into()))),
            drain_on_exit: true,
        };
        let pty = tty::new(&options, size, id).context("no se ha podido abrir la terminal")?;
        let (master, child) = (pty.file().try_clone()?, pty.child().id());
        let (tx, asked) = channel();
        let listener = Listener {
            waker,
            fresh: Default::default(),
            ended: Default::default(),
            asked: tx,
            pty: Default::default(),
            orders: Arc::new(Mutex::new(orders)),
        };
        let cells = TermSize::new(size.num_cols as usize, size.num_lines as usize);
        let term = Arc::new(FairMutex::new(Term::new(term_config(launch.history), &cells, listener.clone())));
        let events = EventLoop::new(term.clone(), listener.clone(), pty, true, false)?;
        let pty = events.channel();
        let _ = listener.pty.set(pty.clone());
        events.spawn();
        let dir = launch.dir.clone().or_else(|| std::env::current_dir().ok()).unwrap_or_else(|| "/".into());
        let mut session = Self {
            id,
            title: String::new(),
            saved: None,
            term,
            asked,
            size,
            dir,
            branch: Default::default(),
            running: None,
            news: false,
            command: !launch.command.is_empty(),
            listener,
            pty,
            master,
            child,
            front: None,
            looked: Instant::now(),
            stale: true,
        };
        session.find_branch();
        Ok(session)
    }

    pub fn send(&self, bytes: Vec<u8>) {
        let _ = self.pty.send(Msg::Input(bytes.into()));
    }

    /// Lo que se escribe devuelve la vista al final y quita lo seleccionado.
    pub fn type_in(&self, bytes: Vec<u8>) {
        let mut term = self.term.lock();
        term.selection = None;
        if term.grid().display_offset() > 0 {
            term.scroll_display(Scroll::Bottom);
        }
        drop(term);
        self.send(bytes);
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub fn resize(&mut self, size: WindowSize) {
        if (size.num_cols, size.num_lines) != (self.size.num_cols, self.size.num_lines) {
            resize(&mut self.term.lock(), size.num_cols as usize, size.num_lines as usize);
        }
        self.size = size;
        let _ = self.pty.send(Msg::Resize(size));
    }

    pub fn ended(&self) -> bool {
        self.listener.ended.load(Relaxed)
    }

    /// Ha escrito algo desde la última vez. Hay que llamarlo antes de leer su
    /// pantalla: lo que llegue después volverá a avisar.
    pub fn take_fresh(&mut self) -> bool {
        let fresh = self.listener.fresh.swap(false, Relaxed);
        self.stale |= fresh;
        fresh
    }

    /// Mira qué hace, si ha escrito algo. Devuelve cuándo hay que volver.
    pub fn look(&mut self, seen: bool) -> Option<Duration> {
        if seen {
            self.news = false;
        }
        if self.stale {
            let wait = LOOK.saturating_sub(self.looked.elapsed());
            if !wait.is_zero() {
                return Some(wait);
            }
            self.stale = false;
            self.look_now(seen);
        }
        // Que el tiempo avance: cada segundo y, pasado el primero, cada minuto.
        let (_, since) = self.running.as_ref()?;
        let gone = since.elapsed();
        let step = if gone.as_secs() < 60 { 1000 } else { 60_000 };
        Some(Duration::from_millis(step - gone.as_millis() as u64 % step))
    }

    fn look_now(&mut self, seen: bool) {
        self.looked = Instant::now();
        let front = tcgetpgrp(&self.master).ok().map(|p| p.as_raw_nonzero().get());
        let busy = front.filter(|p| *p != self.child as i32);
        if busy != self.front {
            // Un programa que acaba de empezar aún puede llamarse como el shell.
            self.news = !seen && busy.is_none();
            self.running = busy.map(|_| (String::new(), Instant::now()));
            self.front = busy;
        }
        if let (Some(pid), Some((name, _))) = (busy, &mut self.running) {
            *name = program(pid).unwrap_or_else(|| "un programa".into());
        }
        // `/proc` no toca el disco de esa carpeta: no puede quedarse esperando.
        let place = |pid: i32| fs::read_link(format!("/proc/{pid}/cwd")).ok();
        if let Some(dir) = busy.and_then(place).or_else(|| place(self.child as i32)) {
            self.dir = dir;
        }
        self.find_branch();
    }

    pub fn branch(&self) -> Option<String> {
        self.branch.lock().ok()?.clone()
    }

    /// En otro hilo: la carpeta puede ser de una red que no contesta.
    fn find_branch(&mut self) {
        // Mientras quede uno sin acabar no se lanza otro.
        if Arc::strong_count(&self.branch) > 1 {
            return;
        }
        let (dir, branch, waker) = (self.dir.clone(), self.branch.clone(), self.listener.waker.clone());
        std::thread::spawn(move || {
            let found = branch_of(&dir);
            if let Ok(mut now) = branch.lock()
                && *now != found
            {
                *now = found;
                drop(now);
                wake(&waker);
            }
        });
    }

    /// Lo que se perdería al cerrarla.
    pub fn busy_with(&self) -> Option<String> {
        match &self.running {
            Some((name, _)) => Some(name.clone()),
            None if self.command && !self.ended() => program(self.child as i32),
            None => None,
        }
    }

    /// Como `busy_with`, mirándolo en este momento.
    pub fn check_busy(&mut self) -> Option<String> {
        self.look_now(true);
        self.busy_with()
    }

    /// El que se le ha puesto o, si no, el de la carpeta.
    pub fn name(&self) -> String {
        if !self.title.is_empty() {
            return self.title.clone();
        }
        let home = std::env::var_os("HOME").map(PathBuf::from);
        match self.dir.file_name() {
            _ if home.as_deref() == Some(&self.dir) => "Carpeta personal".into(),
            Some(name) => name.to_string_lossy().into_owned(),
            None => "/".into(),
        }
    }

    pub fn orders(&self) -> MutexGuard<'_, Orders> {
        self.listener.orders.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lo que se escribió en una orden que está a la vista.
    pub fn order_text(&self, number: u32) -> Option<String> {
        if let Some(order) = self.orders().get(number).filter(|o| !o.text.is_empty()) {
            return Some(order.text.clone());
        }
        // Las repetidas y las que empiezan por un espacio no van al historial.
        let term = self.term.lock();
        let orders = self.orders();
        let is = |c: &Cell| c.hyperlink().is_some_and(|l| orders.number(l.uri()) == Some(number));
        let prompt = term.grid().display_iter().filter(|i| is(i.cell)).last()?.point;
        let start = prompt.add(&*term, Boundary::Grid, 1);
        let text = term.bounds_to_string(start, term.line_search_right(start));
        Some(text.trim().to_string()).filter(|t| !t.is_empty())
    }

    pub fn selected(&self) -> Option<String> {
        self.term.lock().selection_to_string().filter(|t| !t.is_empty())
    }

    /// Busca hacia arriba (`older`) o hacia abajo desde lo último encontrado, o
    /// desde lo que se ve, y lo deja seleccionado.
    pub fn find(&self, search: &mut RegexSearch, older: bool) -> bool {
        let mut term = self.term.lock();
        let range = term.selection.as_ref().and_then(|s| s.to_range(&*term));
        let (direction, side) = if older { (Direction::Left, Side::Left) } else { (Direction::Right, Side::Right) };
        let origin = match (range, older) {
            (Some(r), true) => r.start.sub(&*term, Boundary::None, 1),
            (Some(r), false) => r.end.add(&*term, Boundary::None, 1),
            (None, _) => {
                let offset = term.grid().display_offset() as i32;
                alacritty_terminal::index::Point::new(term.bottommost_line() - offset, term.last_column())
            }
        };
        let Some(found) = term.search_next(search, origin, direction, side, None) else {
            term.selection = None;
            return false;
        };
        let mut selection = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
        selection.update(*found.end(), Side::Right);
        term.selection = Some(selection);
        term.scroll_to_point(*found.start());
        true
    }
}

/// Al estrecharse, las líneas partidas empujan a las de antes fuera de la vista
/// aunque quede sitio debajo: se vuelven a traer las que quepan.
fn resize<T: EventListener>(term: &mut Term<T>, columns: usize, rows: usize) {
    let before = term.grid().history_size();
    term.resize(TermSize::new(columns, rows));
    let pushed = term.grid().history_size().saturating_sub(before);
    let free = rows.saturating_sub(term.grid().cursor.point.line.0.max(0) as usize + 1);
    let back = pushed.min(free).min(rows.saturating_sub(1));
    if back > 0 && !term.mode().contains(TermMode::ALT_SCREEN) {
        // El motor las trae al crecer por abajo.
        term.resize(TermSize::new(columns, rows - back));
        term.resize(TermSize::new(columns, rows));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // El hilo suelta la terminal, y con eso el programa recibe el aviso de
        // que se cierra. No se espera: puede tardar o no hacer caso.
        let _ = self.pty.send(Msg::Shutdown);
    }
}

/// Lo escrito, tal cual: nada de expresiones. En minúsculas encuentra las dos.
pub fn literal(text: &str) -> Option<RegexSearch> {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(c);
    }
    RegexSearch::new(&out).ok().filter(|_| !text.is_empty())
}

/// La orden de un proceso, sin la ruta del programa.
fn program(pid: i32) -> Option<String> {
    let args = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let mut args: Vec<_> = args.split(|b| *b == 0).map(String::from_utf8_lossy).collect();
    args.retain(|a| !a.is_empty());
    let first = args.first_mut()?;
    if let Some(name) = Path::new(&**first).file_name() {
        *first = name.to_string_lossy().into_owned().into();
    }
    Some(args.join(" ").chars().filter(|c| !c.is_control()).take(200).collect())
}

/// La rama de git de una carpeta, sin lanzar git.
fn branch_of(dir: &Path) -> Option<String> {
    let mark = dir.ancestors().map(|d| d.join(".git")).find(|p| p.exists())?;
    let head = if mark.is_dir() {
        mark.join("HEAD")
    } else {
        // Un worktree: el archivo dice dónde está lo suyo.
        let text = fs::read_to_string(&mark).ok()?;
        mark.parent()?.join(text.strip_prefix("gitdir:")?.trim()).join("HEAD")
    };
    let head = fs::read_to_string(head).ok()?;
    let head = head.trim();
    Some(match head.strip_prefix("ref: refs/heads/") {
        Some(name) => name.into(),
        None => head.chars().take(8).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::{
        event::VoidListener,
        index::{Column, Line, Point},
        vte::ansi::{Processor, StdSyncHandler},
    };

    #[test]
    fn al_estrecharse_no_se_va_lo_de_arriba_si_cabe() {
        let make = |lines: usize| {
            let mut term = Term::new(term_config(100), &TermSize::new(40, 10), VoidListener);
            let text: String = (0..lines).map(|i| format!("{i} {}\r\n", "x".repeat(28))).collect();
            Processor::<StdSyncHandler>::new().advance(&mut term, (text + "fin").as_bytes());
            term
        };
        let seen = |term: &Term<VoidListener>| {
            let end = Point::new(term.bottommost_line(), term.last_column());
            term.bounds_to_string(Point::new(Line(0), Column(0)), end)
        };
        let mut term = make(3);
        resize(&mut term, 20, 10);
        assert!(seen(&term).starts_with("0 xxx") && seen(&term).trim_end().ends_with("fin"), "{}", seen(&term));
        assert_eq!((term.grid().history_size(), term.grid().cursor.point.line), (0, Line(6)));
        // Lo que no cabe sigue estando más arriba, y vuelve al ensanchar.
        let mut term = make(8);
        resize(&mut term, 20, 10);
        assert_eq!((term.grid().history_size(), term.grid().cursor.point.line), (7, Line(9)));
        resize(&mut term, 40, 10);
        assert!(seen(&term).trim_end().ends_with("7 xxxxxxxxxxxxxxxxxxxxxxxxxxxx\nfin"), "{}", seen(&term));
    }

    #[test]
    fn rama_en_una_copia_normal_y_en_un_worktree() {
        let root = std::env::temp_dir().join(format!("term-rama-{}", std::process::id()));
        let (main, other) = (root.join("main"), root.join("other"));
        fs::create_dir_all(main.join(".git/worktrees/other")).unwrap();
        fs::create_dir_all(main.join("a/b")).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(main.join(".git/HEAD"), "ref: refs/heads/con/barra\n").unwrap();
        fs::write(main.join(".git/worktrees/other/HEAD"), "0123456789abcdef\n").unwrap();
        fs::write(other.join(".git"), "gitdir: ../main/.git/worktrees/other\n").unwrap();
        assert_eq!(branch_of(&main.join("a/b")).as_deref(), Some("con/barra"));
        assert_eq!(branch_of(&other).as_deref(), Some("01234567"));
        assert_eq!(branch_of(Path::new("/proc")), None);
        fs::remove_dir_all(root).unwrap();
    }
}
