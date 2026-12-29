//! La ventana: pestañas, carpetas principales, vista y, al lado, un nivel más.

mod chooser;
mod dialogs;
mod drops;

use crate::{
    Waker, background,
    extract::{self, Extraction},
    folder::{By, Kind, fold},
    jobs::{self, Jobs, What, items},
    icons, look, open,
    pane::{Order, Pane},
    place::{History, Place},
    places::{self, Location},
    preview::{Content, Preview},
    search::{FILTERS, Query, Search},
    settings::{Config, Outcome, Settings, ZOOMS},
    thumbs::Thumbs,
    net::{self, Share},
    usb::{self, Volume},
    view::{self, HEAD, PAD, View, label},
    watch::{Change, Watch, Watcher},
};
use anyhow::Result;
use chooser::Chooser;
pub use chooser::{Keep, SIZE as CHOOSER_SIZE};
use chrono::{Datelike, Local};
use dialogs::Dialog;
pub use drops::is_pulled;
use files_ops::Operation;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc::Receiver},
    time::{Duration, Instant},
};
use ui_kit::{
    App, Clipboard, Palette,
    egui::{
        self, Align, Align2, Color32, ColorImage, Event, FontId, Id, Key, Modifiers, Order as Layer, PointerButton, Pos2, Rect,
        RichText, ScrollArea, Sense, Shape, Stroke, StrokeKind, TextureHandle, Ui, UiBuilder, epaint::RectShape, pos2, vec2,
    },
    palette,
};

pub const SIZE: (u32, u32) = (1280, 880);
const MIN_SIZE: (u32, u32) = (560, 420);
const SIDEBAR: f32 = 196.0;
/// La carpeta de al lado: su parte del ancho, y lo mínimo mientras no pase de la mitad.
const BESIDE: f32 = 0.43;
const BESIDE_MIN: f32 = 372.0;
const BAR: f32 = 56.0;
/// Por debajo de este ancho sobra la barra lateral.
const NARROW: f32 = 760.0;
/// El icono de una aplicación en «Abrir con…».
const ICON: f32 = 28.0;
const MENU_ROW: f32 = 34.0;
/// Dos pulsaciones más juntas que esto, en el mismo sitio, son una doble.
const DOUBLE: f64 = 0.4;
/// Pausa que separa dos búsquedas al teclear un nombre.
const TYPING: f64 = 1.0;

/// Algo sobre lo que se ha pulsado.
#[derive(Clone)]
pub struct Item {
    pub path: PathBuf,
    pub kind: Kind,
    pub side: bool,
}

pub enum Action {
    /// Ir a una carpeta, sin nada al lado.
    Go(PathBuf),
    Click(Item, Pos2),
    Blank { side: bool, at: Pos2 },
    Menu(Item, Pos2),
    /// Llevárselo, con lo demás elegido si es parte de ello.
    Drag { item: Item, copy: bool },
    /// Con Ctrl o Mayús: añadir uno, o hasta ahí.
    Select { item: Item, range: bool },
    SelectAll,
    /// El menú de la carpeta, en lo vacío.
    MenuHere { side: bool, at: Pos2 },
    Clip { cut: bool },
    Paste,
    NewFolder,
    /// Desde la cabecera de una de las dos carpetas a la vista.
    NewFolderIn { side: bool },
    Rename,
    Trash,
    Delete,
    Restore,
    EmptyTrash,
    Undo,
    Properties,
    /// Descomprimir lo elegido donde está.
    Extract,
    /// Pregunta cómo comprimir lo elegido.
    Compress,
    /// Montar un disco y abrirlo.
    Mount(Volume),
    Eject(Volume),
    Disconnect(Share),
    Search,
    /// Pasa de buscar aquí a buscar en todo el equipo, o al revés.
    SearchWhole,
    /// Busca con una expresión regular, o deja de hacerlo.
    SearchRegex,
    /// Solo este tipo; el que ya estaba puesto se quita.
    SearchFilter(usize),
    CloseSearch,
    /// Ir a donde está y dejarlo elegido.
    Reveal(PathBuf),
    /// Entrar en una carpeta dejando a la vista de dónde se viene.
    Enter(PathBuf),
    Open(PathBuf),
    OpenWith(PathBuf),
    /// Una terminal en esa carpeta.
    Terminal(PathBuf),
    BackTo(PathBuf),
    Up,
    History(bool),
    Sort(By),
    Expand(bool),
    CloseSide,
    Tiles,
    Hidden,
    /// Más grande, más pequeño o, sin nada, el tamaño normal.
    Zoom(Option<bool>),
    Reload,
    Tab(usize),
    NewTab(PathBuf),
    CloseTab(usize),
    EditPath,
    Settings,
    Preview,
    /// Devolver lo elegido a la aplicación que lo ha pedido.
    Accept,
}

struct Tab {
    history: History,
    main: Pane,
    side: Option<Pane>,
    /// El teclado manda en la de al lado.
    on_side: bool,
    /// Mientras se busca, los resultados ocupan el sitio de las dos.
    search: Option<Search>,
}

impl Tab {
    fn active(&mut self) -> &mut Pane {
        match (&mut self.search, &mut self.side) {
            (Some(search), _) => &mut search.pane,
            (_, Some(side)) if self.on_side => side,
            _ => &mut self.main,
        }
    }

    fn panes(&mut self) -> impl Iterator<Item = &mut Pane> {
        std::iter::once(&mut self.main).chain(&mut self.side)
    }

    /// Deja abiertas las carpetas del sitio actual. Al avanzar o subir, la que
    /// ya estaba leída cambia de lado en vez de leerse otra vez.
    fn sync(&mut self, watcher: &Arc<Watcher>, waker: &Waker) {
        let place = self.history.now();
        if self.main.dir != place.main {
            let beside = self.side.take_if(|s| s.dir == place.main);
            let next = beside.unwrap_or_else(|| Pane::open(place.main.clone(), watcher, waker));
            let old = std::mem::replace(&mut self.main, next);
            if place.side.as_ref() == Some(&old.dir) {
                self.side = Some(old);
            }
        }
        if self.side.as_ref().map(|s| &s.dir) != place.side.as_ref() {
            self.side = place.side.clone().map(|dir| Pane::open(dir, watcher, waker));
        }
        if let Some(dir) = &place.side
            && self.main.picked.as_ref() != Some(dir)
        {
            self.main.pick(dir.clone());
        }
        self.on_side &= self.side.is_some();
    }
}

struct Choice {
    path: PathBuf,
    incoming: Option<Receiver<Result<open::Choices>>>,
    recommended: usize,
    programs: Vec<open::Program>,
    /// Uno por programa cuando llegan; la lista no los espera.
    icons: Vec<Option<TextureHandle>>,
    drawing: Option<Receiver<Vec<Option<ColorImage>>>>,
}

/// Un disco o una carpeta de red que se está quitando, o que espera a que
/// terminen con él.
struct Ejecting {
    name: String,
    mounts: Vec<PathBuf>,
    remote: bool,
    /// Lo que hay que hacer, si aún no se ha empezado.
    work: Option<Box<dyn FnOnce() -> Result<()> + Send>>,
    result: Option<Receiver<Result<()>>>,
}

impl Ejecting {
    fn disks(volumes: Vec<Volume>) -> Self {
        let names: Vec<_> = volumes.iter().map(|v| format!("«{}»", v.name)).collect();
        let mounts = volumes.iter().filter_map(|v| v.mount.clone()).collect();
        let work = Box::new(move || usb::eject(&volumes));
        Self { name: names.join(" y "), mounts, remote: false, work: Some(work), result: None }
    }

    fn share(share: Share) -> Self {
        let (name, mounts) = (format!("«{}»", share.name), vec![share.path.clone()]);
        Self { name, mounts, remote: true, work: Some(Box::new(move || share.disconnect())), result: None }
    }

    fn has(&self, path: &Path) -> bool {
        self.mounts.iter().any(|m| path.starts_with(m))
    }

    fn doing(&self) -> String {
        match self.remote {
            true => format!("Desconectando {}…", self.name),
            false => format!("Expulsando {}… No lo quites todavía.", self.name),
        }
    }
}

pub struct Files {
    tabs: Vec<Tab>,
    current: usize,
    order: Order,
    config: Config,
    thumbs: Thumbs,
    places: Vec<Location>,
    watcher: Arc<Watcher>,
    changes: Receiver<Change>,
    waker: Waker,
    year: i32,
    settings: Option<Settings>,
    preview: Option<Preview>,
    /// Sin elemento es el de la carpeta.
    menu: Option<(Option<Item>, Pos2)>,
    dialog: Option<Dialog>,
    jobs: Jobs,
    extracting: Vec<Extraction>,
    mounting: Vec<Receiver<Result<PathBuf>>>,
    ejecting: Vec<Ejecting>,
    /// Se está mirando qué hay conectado con GVfs, que no avisa.
    looking: Option<Receiver<bool>>,
    /// «Hacer lo mismo con todos», en la pregunta que hay a la vista.
    same_for_all: bool,
    clipboard: Clipboard,
    /// Dónde pegar cuando el portapapeles conteste.
    paste_to: Option<PathBuf>,
    /// Los archivos que se arrastran por encima y qué pasaría al soltarlos.
    load: Option<drops::Load>,
    landing: Option<String>,
    /// Avisa de que la papelera ha cambiado, también desde otro programa.
    trash_watch: Option<Watch>,
    /// Avisa de que se conecta o se quita un disco, aunque no se monte.
    disk_watch: Option<Watch>,
    choice: Option<Choice>,
    /// La ruta que se está escribiendo y si ya tiene el teclado.
    path: Option<(String, bool)>,
    /// Aperturas en marcha: solo interesa si fallan.
    opening: Vec<Receiver<Result<()>>>,
    notice: Option<String>,
    last_click: Option<(Item, f64, Pos2)>,
    typed: (String, f64),
    /// Lo girado de la rueda con Ctrl que aún no llega a un cambio de tamaño.
    wheel: f32,
    /// Se está eligiendo para otra aplicación.
    chooser: Option<Chooser>,
    done: bool,
    /// Queda algo por leer o por pintar.
    pub busy: bool,
}

impl Files {
    /// Abre una pestaña por carpeta. Con `how` se eligen todas las rutas en la
    /// suya, también las que son carpetas, y con `PROPERTIES` se enseña cómo son.
    pub fn new(paths: Vec<PathBuf>, how: Option<&str>, config: Config, cache: PathBuf, trash: PathBuf) -> Self {
        let waker = Waker::default();
        let (watcher, changes) = Watcher::start(waker.clone());
        let mut files = Self {
            tabs: vec![],
            current: 0,
            order: Order { by: config.sort, descending: config.descending, tiles: config.tiles, hidden: config.hidden },
            config,
            thumbs: Thumbs::new(cache, waker.clone()),
            places: places::load(),
            watcher,
            changes,
            waker,
            year: Local::now().year(),
            settings: None,
            preview: None,
            menu: None,
            dialog: None,
            jobs: Jobs::new(trash),
            extracting: vec![],
            mounting: vec![],
            ejecting: vec![],
            looking: None,
            same_for_all: false,
            clipboard: Clipboard::accepting(&jobs::LISTS[1..]),
            paste_to: None,
            load: None,
            landing: None,
            trash_watch: None,
            disk_watch: None,
            choice: None,
            path: None,
            opening: vec![],
            notice: None,
            last_click: None,
            typed: (String::new(), 0.0),
            wheel: 0.0,
            chooser: None,
            done: false,
            busy: true,
        };
        files.watch_trash();
        files.look_for_shares();
        files.disk_watch = files.watcher.add(Path::new("/dev/disk/by-uuid"));
        for path in &paths {
            // Un archivo abre su carpeta y queda elegido.
            let pick = how.is_some() || net::ask(path, Path::is_file).unwrap_or(false);
            let (dir, pick) = match path.parent().filter(|_| pick) {
                Some(dir) => (dir, true),
                None => (path.as_path(), false),
            };
            match files.tabs.iter().position(|t| t.main.dir == dir) {
                Some(i) => files.current = i,
                None => files.add_tab(dir.to_path_buf()),
            }
            let main = &mut files.tab().main;
            if pick && !main.chosen.is_empty() {
                main.chosen.insert(path.clone());
            } else if pick {
                main.pick(path.clone());
            }
        }
        files.select(0);
        if how == Some(crate::PROPERTIES) {
            files.dialog = Some(Dialog::properties(paths, &files.waker));
        }
        files
    }

    fn tab(&mut self) -> &mut Tab {
        &mut self.tabs[self.current]
    }

    fn add_tab(&mut self, dir: PathBuf) {
        let main = Pane::open(dir.clone(), &self.watcher, &self.waker);
        let tab = Tab { history: History::new(Place::new(dir)), main, side: None, on_side: false, search: None };
        let at = if self.tabs.is_empty() { 0 } else { self.current + 1 };
        self.tabs.insert(at, tab);
        self.select(at);
    }

    fn select(&mut self, i: usize) {
        self.current = i;
        let order = self.order;
        self.tab().panes().for_each(|p| p.sort(order));
    }

    fn go(&mut self, place: Place) {
        let (watcher, waker) = (self.watcher.clone(), self.waker.clone());
        let tab = self.tab();
        tab.on_side = false;
        tab.search = None;
        tab.history.go(place);
        tab.sync(&watcher, &waker);
    }

    /// Entra en una carpeta: desde la principal se abre al lado, y desde la de
    /// al lado se avanza un nivel.
    fn enter(&mut self, dir: PathBuf) {
        let place = self.tab().history.now();
        let from_side = place.side.as_deref().is_some_and(|side| dir.parent() == Some(side));
        let place = if from_side { place.advance(dir) } else { place.beside(dir) };
        self.go(place);
    }

    fn close_side(&mut self) {
        let tab = self.tab();
        tab.history.close_side();
        (tab.side, tab.on_side) = (None, false);
    }

    /// Elige algo sin abrirlo.
    fn pick(&mut self, item: &Item) {
        let tab = self.tab();
        tab.on_side = item.side;
        tab.active().choose(item.path.clone());
        // Lo que había al lado era de otra carpeta.
        if !item.side && tab.search.is_none() && tab.side.as_ref().is_some_and(|s| s.dir != item.path) {
            self.close_side();
        }
        if let Some(chooser) = self.chooser.as_mut().filter(|c| c.saves() && item.kind != Kind::Folder) {
            chooser.name = title(&item.path);
        }
    }

    /// Si esta pulsación completa una doble, lo que se pulsó la primera vez: al
    /// abrirse una carpeta, bajo el ratón puede haber quedado otra cosa.
    fn doubled(&mut self, at: Pos2, now: f64) -> bool {
        let Some((item, time, pos)) = self.last_click.take() else { return false };
        if now - time > DOUBLE || pos.distance(at) > 8.0 {
            return false;
        }
        match item.kind {
            Kind::Folder => self.go(Place::new(item.path)),
            _ => self.open(item.path),
        }
        true
    }

    fn open(&mut self, path: PathBuf) {
        if self.chooser.is_some() {
            return self.take(path);
        }
        self.opening.push(background(&self.waker, move || open::open(&path)));
    }

    fn apply(&mut self, action: Action, now: f64) {
        self.notice = None;
        self.menu = None;
        let single = self.chooser.as_ref().is_some_and(Chooser::is_single);
        match action {
            _ if self.chooser.is_some() && chooser::is_forbidden(&action) => {}
            Action::Select { item, .. } if single => self.pick(&item),
            Action::SelectAll if single => {}
            Action::Accept => self.accept(),
            Action::Go(dir) => self.go(Place::new(dir)),
            Action::Click(item, at) => {
                if self.doubled(at, now) {
                    return;
                }
                match item.kind {
                    Kind::Folder if self.tab().search.is_none() => self.enter(item.path.clone()),
                    _ => self.pick(&item),
                }
                self.last_click = Some((item, now, at));
            }
            Action::Blank { side, at } => {
                if !self.doubled(at, now) {
                    self.look_at(side);
                    let tab = self.tab();
                    match &tab.side {
                        // La que está abierta al lado sigue marcada.
                        Some(beside) if !side && tab.search.is_none() => tab.main.choose(beside.dir.clone()),
                        _ => tab.active().clear(),
                    }
                }
            }
            Action::Menu(item, at) => {
                self.look_at(item.side);
                if !self.tab().active().chosen.contains(&item.path) {
                    self.pick(&item);
                }
                self.menu = Some((Some(item), at));
            }
            Action::Drag { item, copy } => self.drag(item, copy, palette()),
            Action::MenuHere { side, at } => {
                self.look_at(side);
                self.menu = Some((None, at));
            }
            Action::Select { item, range } => {
                self.look_at(item.side);
                let pane = self.tab().active();
                if range { pane.extend(item.path) } else { pane.toggle(item.path) }
            }
            Action::SelectAll => self.tab().active().choose_all(),
            Action::Clip { cut } => self.clip(cut),
            Action::Paste => {
                if let Some(dir) = self.writable() {
                    self.paste_to = Some(dir);
                    self.clipboard.request(&jobs::LISTS);
                }
            }
            Action::NewFolder => {
                if let Some(dir) = self.writable() {
                    self.dialog = Some(Dialog::new_folder(dir));
                }
            }
            Action::NewFolderIn { side } => {
                self.look_at(side);
                self.apply(Action::NewFolder, now);
            }
            Action::Rename => {
                let paths = self.selection();
                if let [path] = &paths[..]
                    && !self.in_trash(&paths)
                {
                    self.dialog = Some(Dialog::rename(path.clone()));
                }
            }
            Action::Trash => self.throw_away(),
            Action::Delete => self.ask_delete(self.selection()),
            Action::EmptyTrash => {
                let all = std::fs::read_dir(self.jobs.trash.join("files"));
                self.ask_delete(all.into_iter().flatten().flatten().map(|e| e.path()).collect());
            }
            Action::Restore => {
                let cards = self.selection().iter().filter_map(|p| self.jobs.trashed(p)?).map(Operation::Restore).collect();
                self.start(What::Restore, cards);
            }
            Action::Undo => match self.jobs.undo() {
                Ok(true) => {}
                Ok(false) => self.notice = Some("No hay nada que deshacer.".into()),
                Err(e) => self.notice = Some(e.to_string()),
            },
            Action::Properties => {
                let mut paths = self.selection();
                if paths.is_empty() {
                    paths.push(self.tab().active().dir.clone());
                }
                self.dialog = Some(Dialog::properties(paths, &self.waker));
            }
            Action::Extract => {
                let paths = self.selection().into_iter().filter(|p| extract::can(p)).collect::<Vec<_>>();
                let waker = &self.waker;
                self.extracting.extend(paths.into_iter().map(|p| Extraction::start(p, waker)));
            }
            Action::Compress => {
                let paths = self.selection();
                if !paths.is_empty() {
                    self.dialog = Some(Dialog::pack(paths));
                }
            }
            Action::Mount(volume) => {
                self.notice = Some(format!("Abriendo «{}»…", volume.name));
                self.mounting.push(background(&self.waker, move || usb::mount(&volume)));
            }
            Action::Eject(volume) => {
                let volumes = usb::together(&volume);
                if volumes.is_empty() {
                    self.places = places::load();
                    self.notice = Some(format!("«{}» ya no está conectado.", volume.name));
                } else {
                    self.remove(Ejecting::disks(volumes));
                }
            }
            Action::Disconnect(share) => self.remove(Ejecting::share(share)),
            Action::Search => {
                let (hidden, waker) = (self.order.hidden, self.waker.clone());
                let tab = self.tab();
                match &mut tab.search {
                    Some(search) => search.focus = true,
                    None => tab.search = Some(Search::new(tab.active().dir.clone(), false, hidden, &waker, Query::default())),
                }
            }
            Action::SearchWhole => {
                let (hidden, waker) = (self.order.hidden, self.waker.clone());
                let tab = self.tab();
                let (from, whole, query) = match tab.search.take() {
                    Some(old) => (old.from.clone(), !old.whole, old.query.clone()),
                    None => (tab.active().dir.clone(), true, Query::default()),
                };
                tab.search = Some(Search::new(from, whole, hidden, &waker, query));
            }
            Action::SearchRegex => {
                if let Some(search) = &mut self.tab().search {
                    search.query.regex = !search.query.regex;
                    // Se sigue escribiendo donde se estaba.
                    search.focus = true;
                }
            }
            Action::SearchFilter(i) => {
                if let Some(search) = &mut self.tab().search {
                    search.query.filter = (search.query.filter != Some(i)).then_some(i);
                    search.focus = true;
                }
            }
            Action::CloseSearch => self.tab().search = None,
            Action::Reveal(path) => {
                if let Some(dir) = path.parent() {
                    self.go(Place::new(dir.to_path_buf()));
                    self.tab().main.pick(path);
                }
            }
            Action::Enter(dir) => self.enter(dir),
            Action::Open(path) => self.open(path),
            Action::Terminal(dir) => self.opening.push(background(&self.waker, move || open::terminal(&dir))),
            Action::OpenWith(path) => {
                let file = path.clone();
                let incoming = Some(background(&self.waker, move || open::programs(&file)));
                self.choice = Some(Choice { path, incoming, recommended: 0, programs: vec![], icons: vec![], drawing: None });
            }
            Action::BackTo(dir) => {
                let place = self.tab().history.now().back_to(&dir);
                self.go(place);
            }
            Action::Up => {
                if let Some(dir) = self.tab().main.dir.parent().map(Path::to_path_buf) {
                    self.apply(Action::BackTo(dir), now);
                }
            }
            Action::History(forward) => {
                self.tab().history.step(forward);
                let place = self.tab().history.now().clone();
                self.go(place);
            }
            Action::Sort(by) => {
                let same = self.order.by == by;
                self.order.descending = if same { !self.order.descending } else { matches!(by, By::Size | By::Date) };
                self.order.by = by;
                self.select(self.current);
            }
            Action::Expand(true) => {
                if let Some(side) = &mut self.tab().side {
                    side.expanded = true;
                }
            }
            Action::Expand(false) => self.tab().main.expanded = true,
            Action::CloseSide => self.close_side(),
            Action::Tiles => {
                self.order.tiles = !self.order.tiles;
                self.select(self.current);
            }
            Action::Hidden => {
                let hidden = !self.order.hidden;
                (self.order.hidden, self.config.hidden) = (hidden, hidden);
                // Lo que se buscaba se vuelve a buscar, con ellos o sin ellos.
                for tab in &mut self.tabs {
                    if let Some(old) = tab.search.take() {
                        tab.search = Some(Search::new(old.from.clone(), old.whole, hidden, &self.waker, old.query.clone()));
                    }
                }
                self.select(self.current);
            }
            Action::Zoom(way) => {
                let now = self.config.zoom_step();
                self.config.zoom = match way {
                    Some(true) => ZOOMS[(now + 1).min(ZOOMS.len() - 1)],
                    Some(false) => ZOOMS[now.saturating_sub(1)],
                    None => Config::default().zoom,
                };
            }
            Action::Reload => {
                self.places = places::load();
                self.look_for_shares();
                self.tab().panes().for_each(|p| p.changed(None));
            }
            Action::Tab(i) => self.select(i),
            Action::NewTab(dir) => self.add_tab(dir),
            Action::CloseTab(i) => {
                if self.tabs.len() == 1 {
                    self.done = self.close();
                    return;
                }
                self.tabs.remove(i);
                let next = if i < self.current { self.current - 1 } else { self.current };
                self.select(next.min(self.tabs.len() - 1));
            }
            Action::EditPath => {
                let mut text = self.tab().main.dir.to_string_lossy().into_owned();
                if !text.ends_with('/') {
                    text.push('/');
                }
                self.path = Some((text, false));
            }
            Action::Settings => self.settings = Some(Settings::new(self.config.clone())),
            // Necesita el tamaño de la ventana: se abre en `show_preview`.
            Action::Preview => {}
        }
    }

    fn look_at(&mut self, side: bool) {
        let tab = self.tab();
        tab.on_side = side && tab.side.is_some();
    }

    fn selection(&self) -> Vec<PathBuf> {
        let tab = &self.tabs[self.current];
        let pane = match (&tab.search, &tab.side) {
            (Some(search), _) => &search.pane,
            (_, Some(side)) if tab.on_side => side,
            _ => &tab.main,
        };
        pane.selection().map(|e| e.path.clone()).collect()
    }

    fn start(&mut self, what: What, steps: Vec<Operation>) {
        if let Err(e) = self.jobs.start(what, steps) {
            self.notice = Some(format!("No se ha podido empezar: {}.", jobs::explain(&e, what)));
        }
    }

    /// La carpeta en la que se puede crear algo, o explica por qué no.
    fn writable(&mut self) -> Option<PathBuf> {
        let dir = self.tab().active().dir.clone();
        let why = if self.tab().search.is_some() {
            "Entra en una carpeta para crear o pegar en ella."
        } else if self.jobs.trashed(&dir).is_some() {
            "En la papelera solo se puede restaurar o borrar."
        } else {
            return Some(dir);
        };
        self.notice = Some(why.into());
        None
    }

    fn in_trash(&mut self, paths: &[PathBuf]) -> bool {
        let inside = paths.iter().any(|p| self.jobs.trashed(p).is_some());
        if inside {
            self.notice = Some("Está en la papelera: restáuralo primero.".into());
        }
        inside
    }

    fn clip(&mut self, cut: bool) {
        let paths = self.selection();
        if paths.is_empty() || (cut && self.in_trash(&paths)) {
            return;
        }
        let what = if cut { "para mover" } else { "para copiar" };
        self.notice = Some(format!("{} {what}: pega con Ctrl+V donde quieras.", items(paths.len())));
        self.clipboard.copy(jobs::to_clipboard(&paths, cut));
    }

    fn paste(&mut self, dir: PathBuf, paths: Vec<PathBuf>, cut: bool) {
        let real = |p: &Path| net::ask(p, |p| p.canonicalize().ok()).flatten();
        let here = real(&dir).unwrap_or_else(|| dir.clone());
        let is_here = |p: &PathBuf| p.parent().is_some_and(|up| up == dir || real(up).is_some_and(|up| up == here));
        let steps: Vec<_> = paths
            .iter()
            .filter(|p| !(cut && is_here(p)))
            .filter_map(|from| {
                let from = from.clone();
                let to = dir.join(from.file_name()?);
                Some(if cut { Operation::Move { from, to } } else { Operation::Copy { from, to } })
            })
            .collect();
        if steps.is_empty() {
            self.notice = Some(if cut { "Ya está en esta carpeta." } else { "No hay archivos copiados." }.into());
            return;
        }
        if cut {
            let gone = |s: &Pane| paths.iter().any(|p| s.dir.starts_with(p));
            if self.tab().side.as_ref().is_some_and(gone) {
                self.close_side();
            }
        }
        self.start(if cut { What::Move } else { What::Copy }, steps);
    }

    fn throw_away(&mut self) {
        let paths = self.selection();
        if paths.iter().any(|p| self.jobs.trashed(p).is_some()) {
            return self.ask_delete(paths);
        }
        self.trash(paths);
    }

    fn trash(&mut self, paths: Vec<PathBuf>) {
        self.let_go(&paths);
        self.start(What::Trash, paths.into_iter().map(Operation::Trash).collect());
    }

    fn ask_delete(&mut self, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            self.dialog = Some(Dialog::delete(paths, &self.waker));
        }
    }

    fn delete(&mut self, paths: Vec<PathBuf>) {
        self.let_go(&paths);
        let mut steps = vec![];
        for path in paths {
            let card = self.jobs.trashed(&path).flatten().filter(|c| net::ask(c, Path::exists).unwrap_or(false));
            // El motor no sigue enlaces por el camino.
            let real = path.parent().and_then(|up| Some(net::ask(up, |p| p.canonicalize().ok())??.join(path.file_name()?)));
            steps.extend([real.or(Some(path)), card].into_iter().flatten().map(Operation::Delete));
        }
        self.start(What::Delete, steps);
    }

    /// Lo elegido va a desaparecer: se pasa al siguiente y se cierra si estaba al lado.
    fn let_go(&mut self, paths: &[PathBuf]) {
        let tab = self.tab();
        let pane = tab.active();
        match pane.after_selection() {
            Some(next) => pane.pick(next),
            None => pane.clear(),
        }
        if tab.side.as_ref().is_some_and(|s| paths.iter().any(|p| s.dir.starts_with(p))) {
            self.close_side();
        }
    }

    fn watch_trash(&mut self) {
        self.trash_watch = self.watcher.add(&self.jobs.trash.join("files"));
    }

    /// Deja elegido lo que acaba de aparecer en las carpetas a la vista. En una
    /// tarea larga ya se estará a otra cosa: entonces no se toca lo elegido.
    fn welcome(&mut self, made: &[PathBuf], choose: bool) {
        for pane in self.tabs.iter_mut().flat_map(Tab::panes) {
            if pane.remote {
                pane.changed(None);
            }
            let Some(real) = net::ask(&pane.dir, |p| p.canonicalize().ok()).flatten() else { continue };
            let here = made.iter().filter(|p| p.parent() == Some(&real)).filter_map(|p| Some(pane.dir.join(p.file_name()?)));
            let here: Vec<_> = here.collect();
            if !here.is_empty() {
                pane.expect(if choose { here } else { vec![] });
            }
        }
        for search in self.tabs.iter_mut().filter_map(|t| t.search.as_mut()) {
            search.ask();
        }
    }

    fn finish(&mut self, job: jobs::Job) {
        // Se crea para usarla: se entra ya en ella.
        if let ([made], What::Create, true) = (&job.made[..], job.what, self.chooser.is_some()) {
            self.go(Place::new(made.clone()));
        }
        self.welcome(&job.made, !matches!(job.what, What::Trash | What::Delete) && job.is_recent());
        if job.what == What::Trash {
            self.places = places::load();
            self.watch_trash();
        }
        self.notice = job.summary(self.jobs.can_undo()).or(self.notice.take());
    }

    fn look_for_shares(&mut self) {
        if self.looking.is_none() {
            self.looking = Some(background(&self.waker, net::look));
        }
    }

    fn remove(&mut self, what: Ejecting) {
        if !self.ejecting.iter().any(|e| what.mounts.iter().any(|m| e.has(m))) {
            self.ejecting.push(what);
        }
    }

    /// Cierra lo que haya abierto de un disco que se va a quitar.
    fn leave(&mut self, disk: &Ejecting) {
        let current = self.current;
        for i in 0..self.tabs.len() {
            self.current = i;
            let tab = self.tab();
            // Buscar en todo el equipo también lo lee.
            tab.search.take_if(|s| s.whole || disk.has(&s.from));
            if disk.has(&tab.main.dir) {
                self.go(Place::new(places::home()));
            } else if tab.side.as_ref().is_some_and(|s| disk.has(&s.dir)) {
                self.close_side();
            }
        }
        self.select(current);
        self.preview.take_if(|p| disk.has(&p.path));
    }

    fn eject(&mut self) {
        for i in (0..self.ejecting.len()).rev() {
            let mut disk = self.ejecting.remove(i);
            let name = disk.name.clone();
            let result = match &disk.result {
                Some(result) => {
                    // Que pulsar otra cosa no borre el aviso.
                    self.notice.get_or_insert_with(|| disk.doing());
                    result.try_recv().ok()
                }
                None => {
                    let working = self.jobs.list.iter().any(|j| disk.mounts.iter().any(|m| j.touches(m)));
                    if working || self.extracting.iter().any(|e| e.paths.iter().any(|p| disk.has(p))) {
                        let what = if disk.remote { "desconectará" } else { "expulsará" };
                        self.notice = Some(format!("{name} se {what} al terminar lo que está en marcha."));
                    } else {
                        self.leave(&disk);
                        self.notice = None;
                        disk.result = disk.work.take().map(|work| background(&self.waker, work));
                    }
                    None
                }
            };
            match result {
                None => self.ejecting.insert(i, disk),
                Some(result) => {
                    self.places = places::load();
                    self.look_for_shares();
                    self.notice = Some(match result {
                        Ok(()) if disk.remote => format!("{name} está desconectado."),
                        Err(e) if disk.remote => format!("No se ha podido desconectar {name}: {e:#}."),
                        Ok(()) => format!("Ya puedes quitar {name}."),
                        Err(e) => format!("No se ha podido expulsar {name}: {e:#}."),
                    });
                }
            }
        }
    }

    /// Para lo que esté en marcha y espera a que recoja.
    pub fn stop(&mut self) {
        self.extracting.iter().for_each(Extraction::cancel);
        self.jobs.stop();
        let limit = Instant::now() + Duration::from_secs(10);
        self.extracting.iter().for_each(|e| e.wait(limit));
    }

    fn receive(&mut self) {
        if let Some(found) = self.clipboard.received()
            && let Some(dir) = self.paste_to.take()
        {
            let (paths, cut) = found.as_ref().map(jobs::from_clipboard).unwrap_or_default();
            if cut {
                // Pegarlo otra vez ya no encontraría nada.
                self.clipboard.clear();
            }
            self.paste(dir, paths, cut);
        }
        for job in self.jobs.listen() {
            self.finish(job);
        }
        for i in (0..self.extracting.len()).rev() {
            let Some(result) = self.extracting[i].finished() else { continue };
            let extraction = self.extracting.remove(i);
            self.notice = Some(match result {
                Ok(Some(made)) => {
                    let name = made.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    self.welcome(&[made], extraction.is_recent());
                    format!("{} «{name}».", extraction.verb)
                }
                Ok(None) => "Cancelado.".into(),
                Err(e) => format!("{e:#}."),
            });
        }
        self.eject();
        if let Some(changed) = self.looking.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.looking = None;
            if changed {
                self.places = places::load();
            }
        }
        for i in (0..self.mounting.len()).rev() {
            let Ok(result) = self.mounting[i].try_recv() else { continue };
            self.mounting.remove(i);
            self.places = places::load();
            self.notice = match result {
                Ok(dir) => {
                    self.go(Place::new(dir));
                    None
                }
                Err(e) => Some(format!("No se ha podido abrir: {e:#}.")),
            };
        }
        for change in self.changes.try_iter().collect::<Vec<_>>() {
            let id = match change {
                Change::Folder(id) => {
                    if self.trash_watch.as_ref().is_some_and(|w| w.is(id)) {
                        self.jobs.forget_missing();
                    }
                    if self.disk_watch.as_ref().is_some_and(|w| w.is(id)) {
                        self.places = places::load();
                    }
                    Some(id)
                }
                Change::Everything => None,
                Change::Disks => {
                    self.places = places::load();
                    continue;
                }
            };
            self.tabs.iter_mut().flat_map(Tab::panes).for_each(|p| p.changed(id));
        }
        self.opening.retain(|rx| match rx.try_recv() {
            Ok(Ok(())) => false,
            Ok(Err(e)) => {
                self.notice = Some(format!("{e:#}"));
                false
            }
            Err(e) => e == std::sync::mpsc::TryRecvError::Empty,
        });
        if let Some(choice) = &mut self.choice
            && let Some(result) = choice.incoming.as_ref().and_then(|rx| rx.try_recv().ok())
        {
            choice.incoming = None;
            match result {
                Ok((recommended, programs)) => {
                    let side = (ICON * self.waker.0.get().map_or(1.0, |c| c.pixels_per_point())).round() as u32;
                    let list = programs.clone();
                    let draw = move || icons::load(&list, &open::data_dirs(), side);
                    choice.drawing = Some(background(&self.waker, draw));
                    (choice.recommended, choice.programs) = (recommended, programs);
                }
                Err(e) => {
                    self.notice = Some(format!("{e:#}"));
                    self.choice = None;
                }
            }
        }
    }
}

impl App for Files {
    fn finished(&self) -> bool {
        self.done
    }

    fn close(&mut self) -> bool {
        let working = self.jobs.running().next().is_some() || !self.extracting.is_empty();
        if working {
            self.dialog = Some(Dialog::Closing { leaving: None });
        }
        !working
    }

    fn clipboard(&mut self) -> Option<&mut Clipboard> {
        Some(&mut self.clipboard)
    }

    fn min_size(&self) -> Option<(u32, u32)> {
        Some(MIN_SIZE)
    }

    fn parent(&self) -> Option<&str> {
        self.chooser.as_ref()?.request.parent.strip_prefix("wayland:")
    }

    fn ui(&mut self, _win: usize, ui: &mut Ui) {
        self.waker.0.get_or_init(|| ui.ctx().clone());
        if self.thumbs.begin(ui.ctx()) {
            ui.ctx().request_repaint();
        }
        // Mientras se estaba en otra ventana puede haber cambiado, y la red no avisa.
        if ui.input(|i| i.events.contains(&egui::Event::WindowFocused(true))) {
            self.look_for_shares();
            self.tab().panes().filter(|p| p.remote).for_each(|p| p.changed(None));
        }
        self.receive();
        self.filter();
        let (order, watcher, waker) = (self.order, self.watcher.clone(), self.waker.clone());
        // Solo la pestaña a la vista: las demás se ponen al día al volver a ellas.
        let reading = self.tab().panes().fold(false, |busy, p| p.receive(order, &watcher, &waker) | busy);

        let searching = self.tab().search.as_mut().is_some_and(Search::update);

        let (pal, full) = (palette(), ui.max_rect());
        let now = ui.input(|i| i.time);
        let mut actions = Vec::new();
        self.keys(ui, &mut actions);
        self.base(ui, full, &pal, &mut actions);
        self.show_menu(ui, &pal, &mut actions);
        self.show_choice(ui, full, &pal);
        self.show_preview(ui, full, &pal, &mut actions);
        self.show_settings(ui, full, &pal);
        self.show_dialogs(ui, full, &pal);

        let changed = !actions.is_empty();
        for action in actions {
            self.apply(action, now);
        }
        let thumbs = self.thumbs.end();
        let loading = self.preview.as_ref().is_some_and(|p| matches!(p.content, Content::Loading));
        let choosing = self.choice.as_ref().is_some_and(|c| c.incoming.is_some() || c.drawing.is_some());
        let working = self.jobs.is_moving() || !self.extracting.is_empty();
        if working {
            // Las tareas no avisan: se les pregunta mientras duran.
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        }
        self.busy = reading || thumbs || changed || loading || choosing || !self.opening.is_empty();
        self.busy |= self.looking.is_some() || !self.mounting.is_empty() || !self.ejecting.is_empty();
        self.busy |= searching || working || self.paste_to.is_some() || self.dialog.as_ref().is_some_and(Dialog::is_counting);
        if changed {
            ui.ctx().request_repaint();
        }
    }
}

impl Files {
    fn base(&mut self, ui: &mut Ui, full: Rect, pal: &Palette, actions: &mut Vec<Action>) {
        let p = ui.painter().clone();
        let line = pal.border.gamma_multiply(0.6);
        p.rect_filled(full, 0.0, pal.bg);
        let top = Rect::from_min_size(full.min, vec2(full.width(), BAR));
        let foot = self.chooser.as_ref().map_or(BAR, Chooser::height);
        let bottom = Rect::from_min_max(pos2(full.left(), full.bottom() - foot), full.max);
        let sidebar = if full.width() < NARROW { 0.0 } else { SIDEBAR };
        let left = Rect::from_min_max(top.left_bottom(), pos2(full.left() + sidebar, bottom.top()));
        for r in [top, bottom, left] {
            p.rect_filled(r, 0.0, pal.card);
        }
        // Dónde se puede soltar lo que haya encima; manda lo último que se apunta.
        let mut targets = vec![];
        self.toolbar(ui, top, pal, actions, &mut targets);
        if sidebar > 0.0 {
            self.sidebar(ui, left, pal, actions, &mut targets);
        }

        let area = Rect::from_min_max(left.right_top(), bottom.right_top());
        let area = self.show_jobs(ui, area, pal);
        let tab = &mut self.tabs[self.current];
        let width = (area.width() * BESIDE).max(BESIDE_MIN).min(area.width() / 2.0).round();
        let beside = tab.side.as_ref().filter(|_| tab.search.is_none()).map(|_| area.with_min_x(area.right() - width));
        let main = beside.map_or(area, |b| area.with_max_x(b.left()));
        let on_side = tab.on_side && beside.is_some();
        let mut view = View {
            pal: *pal,
            order: self.order,
            sizes: view::Sizes::new(ZOOMS[self.config.zoom_step()]),
            year: self.year,
            has_side: beside.is_some(),
            side: false,
            active: !on_side,
            thumbs: &mut self.thumbs,
            remote: false,
            actions,
            over: self.clipboard.over().map(|o| o.pos),
            targets: &mut targets,
        };
        let split = |r: Rect| r.split_top_bottom_at_y(r.top() + HEAD);
        let (head, body) = split(main);
        match &mut tab.search {
            Some(search) => {
                let below = search_filters(ui, body, search.query.filter, pal, view.actions);
                view.body(ui, body.with_min_y(below), &mut search.pane);
                search_field(ui, head, search, pal, view.actions);
            }
            None => {
                view.body(ui, body, &mut tab.main);
                if self.path.is_none() {
                    view.head(ui, head, &tab.main);
                }
            }
        }
        if let (Some(rect), Some(side)) = (beside, &mut tab.side) {
            (view.side, view.active) = (true, on_side);
            let (head, body) = split(rect);
            view.body(ui, body, side);
            view.head(ui, head, side);
            p.vline(rect.left(), rect.y_range(), Stroke::new(1.0, line));
        }
        let active = beside.filter(|_| on_side).unwrap_or(main);
        p.hline(active.x_range(), area.top() + 1.0, Stroke::new(2.0, pal.accent));
        self.path_field(ui, head, actions);
        self.land(ui, targets, pal);
        p.hline(full.x_range(), bottom.top(), Stroke::new(1.0, line));
        match self.chooser {
            Some(_) => self.chooser_footer(ui, bottom, pal, actions),
            None => self.footer(ui, bottom, pal, actions),
        }
    }

    fn toolbar(&mut self, ui: &Ui, bar: Rect, pal: &Palette, actions: &mut Vec<Action>, targets: &mut Vec<(Rect, PathBuf)>) {
        let p = ui.painter();
        // Al elegir para otra aplicación no hay ajustes, ni se deja su hueco.
        let bar = if self.chooser.is_some() { bar.with_max_x(bar.right() + 42.0) } else { bar };
        if self.chooser.is_none() {
            let settings = view::icon_button(ui, pos2(bar.right() - 30.0, bar.center().y), look::TUNE, "ajustes", pal, true);
            if settings.on_hover_text("Ajustes").clicked() {
                actions.push(Action::Settings);
            }
        }
        let names = bar.width() > NARROW;
        let button = Rect::from_min_size(pos2(bar.right() - if names { 190.0 } else { 98.0 }, bar.top() + 7.0), vec2(if names { 134.0 } else { 42.0 }, 42.0));
        let r = ui.interact(button, Id::unique("miniaturas"), Sense::CLICK);
        if self.order.tiles || r.hovered() {
            p.rect_filled(button, 10.0, pal.hover);
        }
        let icon = Rect::from_center_size(pos2(button.left() + 21.0, button.center().y), vec2(19.0, 19.0));
        look::paint(p, icon, look::TILES, if self.order.tiles { pal.accent } else { pal.muted });
        if names {
            label(p, button.with_min_x(button.left() + 42.0), "Miniaturas", 14.0, pal.text, Align::Min);
        }
        if r.on_hover_text("Fotos y vídeos en grande").clicked() {
            actions.push(Action::Tiles);
        }

        let eye = Rect::from_min_size(button.min - vec2(48.0, 0.0), vec2(42.0, 42.0));
        let r = ui.interact(eye, Id::unique("ocultos"), Sense::CLICK);
        if self.order.hidden || r.hovered() {
            p.rect_filled(eye, 10.0, pal.hover);
        }
        let icon = Rect::from_center_size(eye.center(), vec2(20.0, 20.0));
        let (color, tip) = match self.order.hidden {
            true => (pal.accent, "Dejar de enseñar los archivos ocultos (Ctrl+H)"),
            false => (pal.muted, "Enseñar los archivos ocultos (Ctrl+H)"),
        };
        look::paint(p, icon, look::EYE, color);
        if !self.order.hidden {
            look::paint(p, icon, look::SLASH, color);
        }
        if r.on_hover_text(tip).clicked() {
            actions.push(Action::Hidden);
        }

        let find = pos2(eye.left() - 26.0, bar.center().y);
        let on = self.tabs[self.current].search.is_some();
        let r = view::icon_button(ui, find, look::FIND, "buscar", pal, true);
        if r.on_hover_text("Buscar aquí dentro (Ctrl+F)").clicked() {
            actions.push(if on { Action::CloseSearch } else { Action::Search });
        }

        // Atrás y adelante, pestañas y «+».
        let history = &self.tabs[self.current].history;
        let mut x = bar.left() + 28.0;
        for (forward, icon, id, tip) in
            [(false, look::BACK, "atrás", "Atrás (Alt+←)"), (true, look::NEXT, "adelante", "Adelante (Alt+→)")]
        {
            let can = history.can_move(forward);
            if view::icon_button(ui, pos2(x, bar.center().y), icon, id, pal, can).on_hover_text(tip).clicked() && can {
                actions.push(Action::History(forward));
            }
            x += 40.0;
        }
        x -= 12.0;
        let many = self.tabs.len() > 1;
        let room = (eye.left() - 100.0 - x) / self.tabs.len() as f32 - 4.0;
        for (i, tab) in self.tabs.iter().enumerate() {
            let on = i == self.current;
            let cross = if many { 26.0 } else { 0.0 };
            let color = if on { pal.text } else { pal.muted };
            let width = (room.min(220.0) - 32.0 - cross).max(0.0);
            let galley = p.layout_job(view::elided(&title(&tab.main.dir), FontId::proportional(14.5), color, width));
            let rect = Rect::from_min_size(pos2(x, bar.top() + 7.0), vec2(galley.size().x + 32.0 + cross, 42.0));
            let r = ui.interact(rect, Id::unique(("pestaña", i)), Sense::CLICK);
            targets.push((rect, tab.main.dir.clone()));
            if on || r.hovered() {
                p.rect_filled(rect, 10.0, pal.hover);
            }
            p.galley(pos2(x + 16.0, rect.center().y - galley.size().y / 2.0), galley, color);
            let mut close = r.clicked_by(PointerButton::Middle);
            if many {
                let at = Rect::from_center_size(pos2(rect.right() - 20.0, rect.center().y), vec2(24.0, 24.0));
                let c = ui.interact(at, Id::unique(("cerrar pestaña", i)), Sense::CLICK);
                if c.hovered() {
                    p.rect_filled(at, 6.0, pal.border);
                }
                look::paint(p, at.shrink(5.0), look::CLOSE, if c.hovered() { pal.text } else { pal.muted });
                close |= c.on_hover_text("Cerrar (Ctrl+W)").clicked();
            }
            if close {
                actions.push(Action::CloseTab(i));
            } else if r.clicked() {
                actions.push(Action::Tab(i));
            }
            x = rect.right() + 4.0;
        }
        let plus = view::icon_button(ui, pos2(x + 20.0, bar.center().y), look::PLUS, "pestaña nueva", pal, true);
        if plus.on_hover_text("Pestaña nueva (Ctrl+T)").clicked() {
            actions.push(Action::NewTab(places::home()));
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, area: Rect, pal: &Palette, actions: &mut Vec<Action>, targets: &mut Vec<(Rect, PathBuf)>) {
        let tab = &self.tabs[self.current];
        // «Inicio» contiene a las demás: manda la más concreta.
        let inside = self.places.iter().filter(|l| l.path.is_absolute() && tab.main.dir.starts_with(&l.path));
        let here = inside.max_by_key(|l| l.path.components().count()).map(|l| &l.path);
        let list = area.with_max_y(area.bottom() - 64.0);
        let mut child = ui.new_child(UiBuilder::new().max_rect(list).id_salt("lugares"));
        child.shrink_clip_rect(list);
        ScrollArea::vertical().auto_shrink(false).show(&mut child, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(10.0);
            for (i, place) in self.places.iter().enumerate() {
                if place.first {
                    ui.add_space(12.0);
                }
                let (row, _) = ui.allocate_exact_size(vec2(area.width(), 44.0), Sense::hover());
                let rect = row.shrink2(vec2(10.0, 0.0));
                let r = ui.interact(rect, Id::unique(("lugar", i)), Sense::CLICK);
                let mounted = place.volume.as_ref().is_none_or(|v| v.mount.is_some());
                if mounted {
                    targets.push((rect.intersect(list), place.path.clone()));
                }
                let (p, on) = (ui.painter(), mounted && here == Some(&place.path));
                if on || r.hovered() {
                    p.rect_filled(rect, 10.0, pal.hover);
                }
                let at = Rect::from_center_size(pos2(rect.left() + 22.0, rect.center().y), vec2(20.0, 20.0));
                look::paint(p, at, place.icon, if on { pal.accent } else { pal.muted });
                let volume = place.volume.as_ref().filter(|_| mounted).map(|v| ("Expulsar", Action::Eject(v.clone())));
                let share = place.share.as_ref().filter(|s| s.can_disconnect()).map(|s| ("Desconectar", Action::Disconnect(s.clone())));
                let removal = volume.or(share);
                let name = rect.with_min_x(rect.left() + 44.0).with_max_x(rect.right() - if removal.is_some() { 42.0 } else { 6.0 });
                label(p, name, &place.name, 14.5, if mounted { pal.text } else { pal.muted }, Align::Min);
                if let Some((what, action)) = removal {
                    let button = view::icon_button(ui, pos2(rect.right() - 20.0, rect.center().y), look::EJECT, &format!("expulsar {i}"), pal, true);
                    if button.on_hover_text(what).clicked() {
                        actions.push(action);
                    }
                }
                if let Some(volume) = place.volume.as_ref().filter(|_| !mounted) {
                    if r.on_hover_text("Conectado, sin abrir").clicked() {
                        actions.push(Action::Mount(volume.clone()));
                    }
                } else if r.clicked() {
                    actions.push(Action::Go(place.path.clone()));
                } else if r.clicked_by(PointerButton::Middle) {
                    actions.push(Action::NewTab(place.path.clone()));
                }
            }
        });
        let (p, (free, total)) = (ui.painter(), tab.main.disk);
        if total > 0 {
            let y = area.bottom() - 24.0;
            let bar = Rect::from_min_max(pos2(area.left() + 22.0, y), pos2(area.right() - 22.0, y + 5.0));
            let line = bar.with_min_y(y - 26.0).with_max_y(y - 4.0);
            label(p, line, &format!("{} libres", view::size(free)), 12.5, pal.muted, Align::Min);
            p.rect_filled(bar, 2.5, pal.hover);
            let used = 1.0 - free as f32 / total as f32;
            p.rect_filled(bar.with_max_x(bar.left() + bar.width() * used), 2.5, pal.accent);
        }
    }

    fn footer(&mut self, ui: &Ui, bar: Rect, pal: &Palette, actions: &mut Vec<Action>) {
        let p = ui.painter();
        let mut x = bar.left() + 10.0;
        if bar.width() >= NARROW {
            let picked = self.tab().active().entry().map(|e| (e.path.clone(), e.kind));
            for (key, what) in [("→", "Abrir al lado"), ("←", "Subir"), ("Espacio", "Ver"), ("Intro", "Abrir")] {
                let action = match (key, &picked) {
                    ("←", _) => Some(Action::Up),
                    ("→", Some((path, Kind::Folder))) => Some(Action::Enter(path.clone())),
                    ("Intro", Some((path, Kind::Folder))) => Some(Action::Go(path.clone())),
                    ("Intro", Some((path, _))) => Some(Action::Open(path.clone())),
                    ("Espacio", Some((_, kind))) if *kind != Kind::Folder => Some(Action::Preview),
                    _ => None,
                };
                let (ink, mark) = if action.is_some() { (pal.text, pal.highlight) } else { (pal.border, pal.border) };
                // La fuente no trae flechas: se dibujan.
                let arrow = match key {
                    "→" => Some(look::NEXT),
                    "←" => Some(look::BACK),
                    _ => None,
                };
                let word = p.layout_no_wrap(if arrow.is_some() { String::new() } else { key.into() }, FontId::monospace(12.0), mark);
                let text = p.layout_no_wrap(what.into(), FontId::proportional(14.0), ink);
                let cap = if arrow.is_some() { 26.0 } else { word.size().x + 16.0 };
                let rect = Rect::from_min_size(pos2(x, bar.top() + 7.0), vec2(cap + text.size().x + 33.0, 42.0));
                let r = ui.interact(rect, Id::unique(("tecla", key)), Sense::CLICK);
                if action.is_some() && r.hovered() {
                    p.rect_filled(rect, 10.0, pal.hover);
                }
                let mid = rect.center().y;
                let chip = Rect::from_min_size(pos2(x + 12.0, mid - 11.0), vec2(cap, 22.0));
                p.rect_filled(chip, 6.0, pal.hover);
                match arrow {
                    Some(icon) => look::paint(p, Rect::from_center_size(chip.center(), vec2(14.0, 14.0)), icon, mark),
                    None => {
                        p.galley(pos2(chip.left() + 8.0, mid - word.size().y / 2.0), word, mark);
                    }
                }
                p.galley(pos2(chip.right() + 9.0, mid - text.size().y / 2.0), text, ink);
                if r.clicked() {
                    actions.extend(action);
                }
                x = rect.right() + 2.0;
            }
        }
        let chosen: Vec<_> = self.tab().active().selection().map(|e| if e.kind == Kind::Folder { 0 } else { e.size }).collect();
        let status = match self.landing.as_ref().or(self.notice.as_ref()) {
            Some(text) => text.clone(),
            None if chosen.len() > 1 => match chosen.iter().sum() {
                0 => format!("{} elegidos", view::thousands(chosen.len())),
                bytes => format!("{} elegidos · {}", view::thousands(chosen.len()), view::size(bytes)),
            },
            None => self.tab().active().entry().map_or("Nada seleccionado".into(), |e| match view::amount(e) {
                amount if amount.is_empty() => e.name.clone(),
                amount => format!("{} · {amount}", e.name),
            }),
        };
        let color = if self.landing.is_some() || self.notice.is_some() { pal.highlight } else { pal.muted };
        label(p, bar.with_min_x(x + 12.0).with_max_x(bar.right() - PAD), &status, 13.5, color, Align::Max);
    }

    fn path_field(&mut self, ui: &mut Ui, head: Rect, actions: &mut Vec<Action>) {
        let Some((text, focused)) = &mut self.path else { return };
        let rect = head.shrink2(vec2(PAD - 4.0, 8.0));
        let id = Id::unique("ruta escrita");
        let edit = egui::TextEdit::singleline(text).id(id).font(FontId::monospace(13.5)).margin(vec2(10.0, 7.0));
        let r = ui.put(rect, edit);
        if !std::mem::replace(focused, true) {
            r.request_focus();
            let end = egui::text::CCursor::new(text.chars().count());
            let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ui.ctx(), id);
            return;
        }
        if !r.lost_focus() {
            return;
        }
        let (text, _) = self.path.take().unwrap();
        if ui.input(|i| i.key_pressed(Key::Enter)) {
            let text = text.trim();
            let path = match text.strip_prefix('~') {
                Some(rest) => places::home().join(rest.trim_start_matches('/')),
                None => self.tab().main.dir.join(text),
            };
            // Quita la barra del final, los «..» y los enlaces a medias.
            let found = net::ask(&path, |p| p.canonicalize().ok().map(|real| (real.is_dir(), real)));
            match found {
                Some(Some((true, path))) => actions.push(Action::Go(path)),
                Some(Some((false, path))) => {
                    self.go(Place::new(path.parent().unwrap_or(&path).to_path_buf()));
                    self.tab().main.pick(path);
                }
                Some(None) => self.notice = Some(format!("No existe «{text}».")),
                // Se abre igual: la propia carpeta dice que no contesta.
                None => actions.push(Action::Go(path)),
            }
        }
        ui.ctx().request_repaint();
    }

    fn keys(&mut self, ui: &Ui, actions: &mut Vec<Action>) {
        // Mientras se escribe o hay un diálogo, el teclado es suyo.
        if self.path.is_some() || self.settings.is_some() {
            return;
        }
        let hit = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));
        let (none, ctrl, alt) = (Modifiers::NONE, Modifiers::CTRL, Modifiers::ALT);
        // Esc cierra la lista de tipos, no la ventana.
        if self.chooser.is_some() && egui::Popup::is_any_open(ui.ctx()) {
            return;
        }
        if hit(none, Key::Escape) {
            // Se cierra lo último que se abrió.
            if self.menu.take().is_none()
                && self.choice.take().is_none()
                && self.preview.take().is_none()
                && !self.dismiss()
                && self.tab().search.take().is_none()
            {
                self.done |= self.chooser.is_some();
                self.notice = None;
                self.close_side();
            }
            return;
        }
        if self.choice.is_some() || self.is_asking() {
            return;
        }
        if self.preview.is_none() {
            for (key, way) in [(Key::Plus, Some(true)), (Key::Equals, Some(true)), (Key::Minus, Some(false)), (Key::Num0, None)] {
                if hit(ctrl, key) {
                    actions.push(Action::Zoom(way));
                }
            }
            self.wheel_zoom(ui, actions);
        }
        if self.preview.is_none() && hit(ctrl | Modifiers::SHIFT, Key::F) {
            return actions.push(Action::SearchWhole);
        }
        if self.preview.is_none() && hit(ctrl, Key::H) {
            return actions.push(Action::Hidden);
        }
        if self.preview.is_none() && self.tab().search.is_some() && hit(alt, Key::R) {
            return actions.push(Action::SearchRegex);
        }
        if self.chooser_keys(ui, actions) {
            return;
        }
        // Mientras se escribe lo que se busca, solo se recorren los resultados.
        let writing = self.tab().search.is_some() && ui.ctx().text_edit_focused();
        let extend = ui.input(|i| i.modifiers.shift) && !self.chooser.as_ref().is_some_and(Chooser::is_single);
        let picked = self.tab().active().entry().map(|e| (e.path.clone(), e.kind));
        if self.preview.is_some() {
            if hit(none, Key::Space) {
                self.preview = None;
                return;
            }
        } else if !writing {
            let tabs = self.tabs.len();
            let here = self.terminal_here();
            let mut on = |m, k, action: Action| {
                if hit(m, k) {
                    actions.push(action);
                }
            };
            on(ctrl | Modifiers::SHIFT, Key::Tab, Action::Tab((self.current + tabs - 1) % tabs));
            on(ctrl, Key::Tab, Action::Tab((self.current + 1) % tabs));
            on(ctrl | Modifiers::SHIFT, Key::N, Action::NewFolder);
            on(ctrl, Key::A, Action::SelectAll);
            on(ctrl, Key::C, Action::Clip { cut: false });
            on(ctrl, Key::X, Action::Clip { cut: true });
            on(ctrl, Key::V, Action::Paste);
            on(ctrl, Key::Z, Action::Undo);
            on(ctrl, Key::F, Action::Search);
            on(none, Key::F2, Action::Rename);
            if let Some(dir) = here {
                on(none, Key::F4, Action::Terminal(dir));
            }
            on(Modifiers::SHIFT, Key::Delete, Action::Delete);
            on(none, Key::Delete, Action::Trash);
            on(alt, Key::Enter, Action::Properties);
            on(ctrl, Key::T, Action::NewTab(places::home()));
            on(ctrl, Key::W, Action::CloseTab(self.current));
            on(ctrl, Key::L, Action::EditPath);
            on(ctrl, Key::R, Action::Reload);
            on(alt, Key::ArrowLeft, Action::History(false));
            on(alt, Key::ArrowRight, Action::History(true));
            on(alt, Key::ArrowUp, Action::Up);
            if self.tabs[self.current].search.is_none() {
                on(none, Key::Backspace, Action::Up);
            }
            for (button, forward) in [(PointerButton::Extra1, false), (PointerButton::Extra2, true)] {
                if ui.input(|i| i.pointer.button_pressed(button)) {
                    actions.push(Action::History(forward));
                }
            }
            if hit(none, Key::Tab) {
                let tab = self.tab();
                tab.on_side = !tab.on_side && tab.side.is_some();
            }
            if self.tab().search.is_none() && self.type_name(ui) {
                return;
            }
        }
        if hit(none, Key::Enter)
            && let Some((path, kind)) = &picked
        {
            self.preview = None;
            actions.push(if *kind == Kind::Folder { Action::Go(path.clone()) } else { Action::Open(path.clone()) });
        }
        if !writing && hit(none, Key::Space) {
            actions.push(Action::Preview);
        }
        for key in [
            Key::ArrowDown,
            Key::ArrowUp,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::Home,
            Key::End,
            Key::PageDown,
            Key::PageUp,
        ] {
            // Dentro del texto, estas mueven el cursor.
            let text = matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End);
            if !(writing && text) && hit(none, key) {
                self.arrow(key, extend, actions);
            }
        }
    }

    /// Ctrl y la rueda. Un ratón avisa por muescas y un panel táctil, poco a poco.
    fn wheel_zoom(&mut self, ui: &Ui, actions: &mut Vec<Action>) {
        const NOTCH: f32 = 30.0;
        ui.input(|i| {
            for event in &i.events {
                let Event::MouseWheel { delta, modifiers, .. } = event else { continue };
                if !modifiers.ctrl {
                    self.wheel = 0.0;
                    continue;
                }
                // Al cambiar de sentido se empieza de nuevo.
                self.wheel = if self.wheel * delta.y < 0.0 { delta.y } else { self.wheel + delta.y };
                if self.wheel.abs() >= NOTCH {
                    actions.push(Action::Zoom(Some(self.wheel > 0.0)));
                    self.wheel = 0.0;
                }
            }
        });
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    fn arrow(&mut self, key: Key, extend: bool, actions: &mut Vec<Action>) {
        let previewing = self.preview.is_some();
        let tab = self.tab();
        if tab.active().step(key, extend) {
            let picked = tab.main.picked.clone();
            // La de al lado ya no es la de lo elegido.
            if !tab.on_side && !extend && tab.search.is_none() && tab.side.as_ref().is_some_and(|s| Some(&s.dir) != picked.as_ref()) {
                self.close_side();
            }
            if previewing {
                actions.push(Action::Preview);
            }
            return;
        }
        if previewing {
            return;
        }
        match key {
            Key::ArrowRight => {
                let folder = tab.active().entry().filter(|e| e.kind == Kind::Folder).map(|e| e.path.clone());
                match folder {
                    // Ya está abierta: se pasa a ella.
                    Some(dir) if tab.side.as_ref().is_some_and(|s| s.dir == dir) => {
                        tab.on_side = true;
                        if tab.active().picked.is_none() {
                            tab.active().step(Key::Home, false);
                        }
                    }
                    Some(dir) => actions.push(Action::Enter(dir)),
                    None => {}
                }
            }
            Key::ArrowLeft if tab.search.is_some() => {}
            Key::ArrowLeft if tab.on_side => tab.on_side = false,
            Key::ArrowLeft => actions.push(Action::Up),
            _ => {}
        }
    }

    /// Teclear un nombre lo busca en la carpeta. Devuelve si se ha tecleado algo.
    fn type_name(&mut self, ui: &Ui) -> bool {
        let (text, now) = ui.input(|i| {
            let text = i.events.iter().filter_map(|e| if let Event::Text(t) = e { Some(t.as_str()) } else { None });
            (if i.modifiers.ctrl || i.modifiers.alt { String::new() } else { text.collect() }, i.time)
        });
        if now - self.typed.1 > TYPING {
            self.typed.0.clear();
        }
        // Un espacio suelto es la vista previa; en medio de un nombre, una letra más.
        if text.is_empty() || (self.typed.0.is_empty() && text == " ") {
            return false;
        }
        self.typed.0.push_str(&fold(&text));
        self.typed.1 = now;
        let typed = self.typed.0.clone();
        self.tab().active().find(&typed);
        true
    }

    /// Lo que se puede hacer con lo elegido o, sin elemento, en la carpeta.
    /// Un nombre vacío es una raya.
    /// La carpeta que se usa, si tiene sentido abrir ahí una terminal.
    fn terminal_here(&mut self) -> Option<PathBuf> {
        let tab = self.tab();
        let dir = tab.active().dir.clone();
        (tab.search.is_none() && self.chooser.is_none() && self.jobs.trashed(&dir).is_none()).then_some(dir)
    }

    fn options(&mut self, item: Option<Item>) -> Vec<(&'static str, &'static str, Action)> {
        const LINE: (&str, &str, Action) = ("", "", Action::Reload);
        if self.chooser.is_some() {
            return self.chooser_options(item);
        }
        let many = self.tab().active().chosen.len() > 1;
        let Some(item) = item else {
            if self.jobs.trashed(&self.tabs[self.current].main.dir).is_some() {
                return vec![("Vaciar la papelera…", "", Action::EmptyTrash), ("Elegir todo", "Ctrl+A", Action::SelectAll)];
            }
            return vec![
                ("Carpeta nueva", "Ctrl+Mayús+N", Action::NewFolder),
                ("Pegar", "Ctrl+V", Action::Paste),
                ("Deshacer", "Ctrl+Z", Action::Undo),
                LINE,
                ("Abrir en una terminal", "F4", Action::Terminal(self.tab().active().dir.clone())),
                ("Elegir todo", "Ctrl+A", Action::SelectAll),
                ("Propiedades", "Alt+Intro", Action::Properties),
            ];
        };
        let mut out = vec![];
        if !many && item.kind == Kind::Folder {
            out.push(("Abrir", "Intro", Action::Go(item.path.clone())));
            out.push(("Abrir al lado", "", Action::Enter(item.path.clone())));
            out.push(("Abrir en otra pestaña", "", Action::NewTab(item.path.clone())));
            if self.jobs.trashed(&item.path).is_none() {
                out.push(("Abrir en una terminal", "", Action::Terminal(item.path.clone())));
            }
            out.push(LINE);
        } else if !many {
            out.push(("Abrir", "Intro", Action::Open(item.path.clone())));
            out.push(("Abrir con…", "", Action::OpenWith(item.path.clone())));
            out.push(("Ver", "Espacio", Action::Preview));
            out.push(LINE);
        }
        if self.jobs.trashed(&item.path).is_none() && self.selection().iter().all(|p| extract::can(p)) {
            out.push(("Extraer aquí", "", Action::Extract));
        }
        if self.jobs.trashed(&item.path).is_none() {
            out.push(("Comprimir…", "", Action::Compress));
        }
        if self.tab().search.is_some() && !many {
            out.insert(0, ("Ver en su carpeta", "", Action::Reveal(item.path.clone())));
        }
        match self.jobs.trashed(&item.path) {
            Some(card) => {
                if card.is_some() {
                    out.push(("Restaurar", "", Action::Restore));
                }
                out.push(("Copiar", "Ctrl+C", Action::Clip { cut: false }));
                out.push(("Borrar para siempre…", "Mayús+Supr", Action::Delete));
            }
            None => {
                out.push(("Cortar", "Ctrl+X", Action::Clip { cut: true }));
                out.push(("Copiar", "Ctrl+C", Action::Clip { cut: false }));
                if !many {
                    out.push(("Cambiar el nombre", "F2", Action::Rename));
                }
                out.push(("A la papelera", "Supr", Action::Trash));
            }
        }
        // Lo de la carpeta, también desde un archivo: puede no quedar hueco.
        if self.tab().search.is_none() && self.jobs.trashed(&item.path).is_none() {
            out.push(LINE);
            out.push(("Carpeta nueva aquí", "Ctrl+Mayús+N", Action::NewFolder));
            out.push(("Pegar aquí", "Ctrl+V", Action::Paste));
            if let Some(dir) = self.terminal_here() {
                out.push(("Terminal aquí", "F4", Action::Terminal(dir)));
            }
        }
        out.extend([LINE, ("Propiedades", "Alt+Intro", Action::Properties)]);
        out
    }

    fn show_menu(&mut self, ui: &Ui, pal: &Palette, actions: &mut Vec<Action>) {
        let Some((item, at)) = self.menu.clone() else { return };
        let options = self.options(item);
        let area = egui::Area::new(Id::unique("menú")).order(Layer::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
            let frame = egui::Frame::new().fill(pal.card).stroke(Stroke::new(1.0, pal.border)).corner_radius(12.0);
            frame.inner_margin(6.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (name, keys, action) in options {
                    if name.is_empty() {
                        let (rect, _) = ui.allocate_exact_size(vec2(264.0, 9.0), Sense::hover());
                        ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, pal.border));
                        continue;
                    }
                    let (rect, r) = ui.allocate_exact_size(vec2(264.0, MENU_ROW), Sense::CLICK);
                    if r.hovered() {
                        ui.painter().rect_filled(rect, 8.0, pal.hover);
                    }
                    let inner = rect.shrink2(vec2(12.0, 0.0));
                    label(ui.painter(), inner, name, 14.5, pal.text, Align::Min);
                    label(ui.painter(), inner, keys, 12.0, pal.muted, Align::Max);
                    if r.clicked() {
                        actions.push(action);
                    }
                }
            });
        });
        let outside = |i: &egui::InputState| {
            i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p))
        };
        if actions.is_empty() && ui.input(outside) {
            self.menu = None;
        }
    }

    fn show_choice(&mut self, ui: &Ui, full: Rect, pal: &Palette) {
        let Some(choice) = &mut self.choice else { return };
        if let Some(images) = choice.drawing.as_ref().and_then(|rx| rx.try_recv().ok()) {
            choice.drawing = None;
            let load = |image| ui.ctx().load_texture("aplicación", image, egui::TextureOptions::LINEAR);
            choice.icons = images.into_iter().map(|image| image.map(load)).collect();
        }
        let mut chosen = None;
        let title = choice.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let out = modal(ui, full, "abrir con", vec2(460.0, 560.0), pal, |ui, rect| {
            ui.heading("Abrir con…");
            ui.add(egui::Label::new(RichText::new(title).color(pal.muted)).truncate());
            ui.add_space(8.0);
            if choice.incoming.is_some() {
                ui.label(RichText::new("Buscando aplicaciones…").color(pal.muted));
                return;
            }
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, program) in choice.programs.iter().enumerate() {
                    let heading = match i {
                        0 if choice.recommended > 0 => Some("Recomendadas"),
                        _ if i == choice.recommended => Some("Otras"),
                        _ => None,
                    };
                    if let Some(heading) = heading {
                        ui.add_space(6.0);
                        ui.label(RichText::new(heading).size(13.0).color(pal.muted));
                        ui.add_space(4.0);
                    }
                    let (row, r) = ui.allocate_exact_size(vec2(rect.width() - 14.0, 44.0), Sense::CLICK);
                    if r.hovered() {
                        ui.painter().rect_filled(row, 8.0, pal.hover);
                    }
                    let at = pos2(row.left() + 12.0 + ICON / 2.0, row.center().y);
                    let at = view::snap(ui, Rect::from_center_size(at, vec2(ICON, ICON)));
                    match choice.icons.get(i) {
                        Some(Some(icon)) => {
                            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                            ui.painter().image(icon.id(), at, uv, Color32::WHITE);
                        }
                        // Ya se sabe que no tiene: uno cualquiera de programa.
                        Some(None) => look::paint_kind(ui.painter(), at.shrink(2.0), Kind::Program, pal.accent),
                        None => {}
                    }
                    let name = row.with_min_x(at.right() + 12.0).with_max_x(row.right() - 12.0);
                    label(ui.painter(), name, &program.name, 14.5, pal.text, Align::Min);
                    if r.clicked() {
                        chosen = Some(program.clone());
                    }
                }
            });
        });
        if let Some(program) = chosen {
            let path = self.choice.take().unwrap().path;
            self.opening.push(background(&self.waker, move || program.launch(&path)));
        } else if out {
            self.choice = None;
        }
    }

    fn show_preview(&mut self, ui: &Ui, full: Rect, pal: &Palette, actions: &mut Vec<Action>) {
        let scale = ui.pixels_per_point();
        let room = (full.size() - vec2(80.0, 150.0)).max(vec2(100.0, 100.0));
        if actions.iter().any(|a| matches!(a, Action::Preview)) {
            let entry = self.tab().active().entry().filter(|e| e.kind != Kind::Folder);
            let entry = entry.map(|e| (e.path.clone(), e.kind));
            // Al pasar por una carpeta se queda la anterior.
            if let Some((path, kind)) = entry.filter(|(path, _)| self.preview.as_ref().is_none_or(|p| &p.path != path)) {
                let max = [room.x, room.y].map(|v| (v * scale) as u32);
                self.preview = Some(Preview::new(path, kind, max, &self.waker));
            }
        }
        let Some(preview) = &mut self.preview else { return };
        preview.receive(ui.ctx());
        let size = match &preview.content {
            Content::Image(t) => {
                let [w, h] = t.resolution().map(|v| v as f32 / scale);
                vec2(w.max(320.0), h) + vec2(0.0, 56.0)
            }
            Content::Text { .. } => vec2(room.x.min(980.0), room.y + 56.0),
            _ => vec2(460.0, 180.0),
        };
        let name = preview.path.file_name().unwrap_or_default().to_string_lossy();
        let mut close = false;
        let outside = screen(ui, full, "previa", |ui| {
            let rect = Rect::from_center_size(full.center(), size);
            let k = ui.pixels_per_point();
            let min = pos2((rect.left() * k).round() / k, (rect.top() * k).round() / k);
            let rect = Rect::from_min_size(min, size);
            ui.interact(rect, Id::unique("previa dentro"), Sense::CLICK);
            let p = ui.painter().clone();
            p.rect_filled(rect, 14.0, pal.card);
            p.rect_stroke(rect, 14.0, Stroke::new(1.0, pal.border), StrokeKind::Outside);
            let (head, body) = rect.split_top_bottom_at_y(rect.top() + 56.0);
            label(&p, head.with_min_x(head.left() + 18.0).with_max_x(head.right() - 160.0), &name, 15.0, pal.text, Align::Min);
            close = view::icon_button(ui, pos2(head.right() - 30.0, head.center().y), look::CLOSE, "cerrar previa", pal, true).clicked();
            let open = Rect::from_min_size(pos2(head.right() - 144.0, head.top() + 10.0), vec2(86.0, 36.0));
            let r = ui.interact(open, Id::unique("abrir previa"), Sense::CLICK);
            p.rect_filled(open, 9.0, if r.hovered() { pal.highlight } else { pal.accent });
            p.text(open.center(), Align2::CENTER_CENTER, "Abrir", FontId::proportional(14.0), pal.on_accent);
            if r.clicked() {
                actions.push(Action::Open(preview.path.clone()));
                close = true;
            }
            match &preview.content {
                Content::Loading => {}
                Content::Nothing(why) => {
                    p.text(body.center() - vec2(0.0, 12.0), Align2::CENTER_CENTER, why, FontId::proportional(14.5), pal.muted);
                }
                Content::Image(texture) => {
                    let [w, h] = texture.resolution().map(|v| v as f32 / scale);
                    let left = ((body.center().x - w / 2.0) * k).round() / k;
                    let at = Rect::from_min_size(pos2(left, body.top()), vec2(w, h));
                    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    let low = egui::CornerRadius { sw: 14, se: 14, ..Default::default() };
                    p.add(Shape::Rect(RectShape::filled(at, low, Color32::WHITE).with_texture(texture.id(), uv)));
                }
                Content::Text { lines, cut } => {
                    let inner = body.shrink2(vec2(20.0, 0.0)).with_min_y(body.top() + 8.0).with_max_y(body.bottom() - 14.0);
                    p.rect_filled(body.shrink(10.0).with_min_y(body.top()), 10.0, pal.bg);
                    let mut child = ui.new_child(UiBuilder::new().max_rect(inner).id_salt(&preview.path));
                    child.shrink_clip_rect(inner);
                    child.spacing_mut().item_spacing.y = 0.0;
                    let total = lines.len() + *cut as usize;
                    ScrollArea::both().auto_shrink(false).show_rows(&mut child, 18.0, total, |ui, range| {
                        for i in range {
                            let line = lines.get(i).map_or("… (solo se ve el principio)", |l| l);
                            let text = p.layout_no_wrap(line.to_string(), FontId::monospace(13.0), pal.text);
                            let size = vec2(text.size().x.max(ui.available_width()), 18.0);
                            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                            ui.painter().galley(rect.min, text, pal.text);
                        }
                    });
                }
            }
        });
        if close || outside {
            self.preview = None;
            ui.ctx().request_repaint();
        }
    }

    fn show_settings(&mut self, ui: &Ui, full: Rect, pal: &Palette) {
        let Some(settings) = &mut self.settings else { return };
        let mut outcome = Outcome::Open;
        // Pulsar fuera no lo cierra: se perdería lo que se está cambiando.
        modal(ui, full, "ajustes abiertos", vec2(540.0, 640.0), pal, |ui, _| outcome = settings.show(ui));
        match outcome {
            Outcome::Open => return,
            Outcome::Closed => self.settings = None,
            Outcome::Saved => {
                self.config = settings.config.clone();
                let c = &self.config;
                self.order = Order { by: c.sort, descending: c.descending, tiles: c.tiles, hidden: c.hidden };
                self.select(self.current);
            }
        }
        ui.ctx().request_repaint();
    }
}

/// En el sitio de la ruta: lo que se busca y cuánto ha salido.
fn search_field(ui: &mut Ui, head: Rect, search: &mut Search, pal: &Palette, actions: &mut Vec<Action>) {
    let close = view::icon_button(ui, pos2(head.right() - 26.0, head.center().y), look::CLOSE, "cerrar búsqueda", pal, true);
    if close.on_hover_text("Cerrar (Esc)").clicked() {
        actions.push(Action::CloseSearch);
    }
    let status = match (search.is_reading(), search.total) {
        (true, _) => "Buscando…".to_string(),
        (_, 0) => String::new(),
        (_, n) if n > search.pane.len() => format!("{} de {}", search.pane.len(), view::thousands(n)),
        (_, 1) => "1 resultado".into(),
        (_, n) => format!("{n} resultados"),
    };
    let count = head.with_min_x(head.right() - 180.0).with_max_x(head.right() - 52.0);
    let wide = head.width() > 620.0;
    let chip = Rect::from_min_size(pos2(count.left() - if wide { 150.0 } else { 44.0 }, head.top() + 7.0), vec2(if wide { 146.0 } else { 40.0 }, 34.0));
    let r = ui.interact(chip, Id::unique("todo el equipo"), Sense::CLICK);
    if search.whole || r.hovered() {
        ui.painter().rect_filled(chip, 9.0, pal.hover);
    }
    let (ink, mark) = if search.whole { (pal.text, pal.accent) } else { (pal.muted, pal.muted) };
    look::paint(ui.painter(), Rect::from_center_size(pos2(chip.left() + 20.0, chip.center().y), vec2(17.0, 17.0)), look::DISK, mark);
    if wide {
        label(ui.painter(), chip.with_min_x(chip.left() + 38.0), "Todo el equipo", 14.0, ink, Align::Min);
    }
    if r.on_hover_text("Buscar en todos los discos, no solo aquí (Ctrl+Mayús+F)").clicked() {
        actions.push(Action::SearchWhole);
    }
    label(ui.painter(), count, &status, 13.0, pal.muted, Align::Max);
    let regex = Rect::from_min_max(pos2(chip.left() - 42.0, chip.top()), pos2(chip.left() - 4.0, chip.bottom()));
    let r = ui.interact(regex, Id::unique("expresión regular"), Sense::CLICK);
    if search.query.regex || r.hovered() {
        ui.painter().rect_filled(regex, 9.0, pal.hover);
    }
    let ink = if search.query.regex { pal.accent } else { pal.muted };
    ui.painter().text(regex.center(), Align2::CENTER_CENTER, ".*", FontId::monospace(15.0), ink);
    if r.on_hover_text("Expresión regular (Alt+R)").clicked() {
        actions.push(Action::SearchRegex);
    }
    let icon = Rect::from_center_size(pos2(head.left() + PAD + 9.0, head.center().y), vec2(18.0, 18.0));
    look::paint(ui.painter(), icon, look::FIND, pal.accent);
    let rect = Rect::from_min_max(pos2(icon.right() + 8.0, head.top() + 8.0), pos2(regex.left() - 8.0, head.bottom() - 8.0));
    let hint = if search.whole { "Buscar en todo el equipo".into() } else { format!("Buscar en «{}»", title(&search.pane.dir)) };
    let edit = egui::TextEdit::singleline(&mut search.query.text).id(Id::unique("buscar texto")).hint_text(hint);
    let r = ui.put(rect, edit.font(FontId::proportional(14.5)).margin(vec2(10.0, 7.0)));
    if std::mem::take(&mut search.focus) {
        r.request_focus();
    }
    if r.changed() {
        ui.ctx().request_repaint();
    }
}

/// Los tipos que se pueden elegir, en las filas que hagan falta. Devuelve
/// dónde acaban.
fn search_filters(ui: &Ui, area: Rect, on: Option<usize>, pal: &Palette, actions: &mut Vec<Action>) -> f32 {
    const HEIGHT: f32 = 28.0;
    let p = ui.painter();
    let mut at = pos2(area.left() + PAD, area.top() + 2.0);
    for (i, (name, _)) in FILTERS.iter().enumerate() {
        let on = on == Some(i);
        let ink = if on { pal.on_accent } else { pal.text };
        let galley = p.layout_no_wrap((*name).into(), FontId::proportional(13.0), ink);
        let size = vec2(galley.size().x + 22.0, HEIGHT);
        if at.x + size.x > area.right() - PAD && at.x > area.left() + PAD {
            at = pos2(area.left() + PAD, at.y + HEIGHT + 6.0);
        }
        let rect = Rect::from_min_size(at, size);
        let r = ui.interact(rect, Id::unique(("tipo", i)), Sense::CLICK);
        p.rect_filled(rect, 14.0, if on { pal.accent } else if r.hovered() { pal.hover } else { pal.card });
        p.galley(rect.center() - galley.size() / 2.0, galley, ink);
        if r.clicked() {
            actions.push(Action::SearchFilter(i));
        }
        at.x += size.x + 6.0;
    }
    at.y + HEIGHT + 8.0
}

fn title(dir: &Path) -> String {
    if dir == places::home() {
        return "Inicio".into();
    }
    dir.file_name().map_or("/".into(), |n| n.to_string_lossy().into_owned())
}

/// Oscurece la ventana y se queda con el ratón. Devuelve si se pulsó fuera de
/// lo que pinte `add`.
fn screen(ui: &Ui, full: Rect, id: &str, add: impl FnOnce(&mut Ui)) -> bool {
    let area = egui::Area::new(Id::unique(("encima", id))).order(Layer::Middle).fixed_pos(full.min).constrain(false);
    let shown = area.show(ui.ctx(), |ui| {
        ui.set_clip_rect(full);
        let r = ui.allocate_rect(full, Sense::CLICK | Sense::DRAG);
        ui.painter().rect_filled(full, 0.0, Color32::from_black_alpha(150));
        add(ui);
        r.clicked()
    });
    shown.inner
}

fn modal(ui: &Ui, full: Rect, id: &str, size: egui::Vec2, pal: &Palette, add: impl FnOnce(&mut Ui, Rect)) -> bool {
    let rect = Rect::from_center_size(full.center(), size.min(full.size() - vec2(24.0, 24.0)));
    screen(ui, full, id, |ui| {
        ui.interact(rect, Id::unique(("dentro", id)), Sense::CLICK);
        ui.painter().rect_filled(rect, 14.0, pal.bg);
        ui.painter().rect_stroke(rect, 14.0, Stroke::new(1.0, pal.border), StrokeKind::Outside);
        let inner = rect.shrink(20.0);
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner).id_salt(id));
        child.shrink_clip_rect(rect);
        add(&mut child, inner);
    })
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
