//! Elegir para otra aplicación: la misma ventana, pero lo que se elige se le
//! devuelve a ella en vez de abrirse, y aquí no se mueve ni se borra nada.

use super::*;
use crate::{
    portal::{Answer, Filter, Mode, Request},
    thumbs::uri,
};
use regex::{Regex, RegexBuilder};
use std::fs;

pub const SIZE: (u32, u32) = (1120, 760);
const ROW: f32 = 46.0;

/// Qué se enseña de cada carpeta. Las carpetas, siempre.
pub enum Keep {
    Folders,
    Names { ends: Vec<String>, patterns: Vec<Regex> },
}

/// Cada uno es distinto de los demás: basta con saber si es el mismo.
impl PartialEq for Keep {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Keep {
    /// Nada si el filtro lo deja pasar todo.
    fn new(filter: &Filter) -> Option<Self> {
        let mut globs = filter.globs.clone();
        if !filter.mimes.is_empty() {
            globs.extend(open::globs(&filter.mimes)?);
        }
        // De un tipo que el sistema no conoce no se sabe qué quitar.
        if globs.is_empty() || globs.iter().any(|g| g == "*") {
            return None;
        }
        let (mut ends, mut patterns) = (vec![], vec![]);
        for glob in &globs {
            match glob.strip_prefix('*') {
                Some(end) if !end.contains(['*', '?', '[']) => ends.push(end.to_lowercase()),
                _ => patterns.extend(to_regex(glob)),
            }
        }
        Some(Self::Names { ends, patterns })
    }

    pub fn keeps(&self, name: &str, is_dir: bool) -> bool {
        match self {
            _ if is_dir => true,
            Self::Folders => false,
            Self::Names { ends, patterns } => {
                let lower = name.to_lowercase();
                ends.iter().any(|end| lower.ends_with(end.as_str())) || patterns.iter().any(|p| p.is_match(name))
            }
        }
    }

    pub fn empty(&self) -> &'static str {
        match self {
            Self::Folders => "Aquí no hay más carpetas.",
            Self::Names { .. } => "Aquí no hay nada de ese tipo.",
        }
    }
}

/// Los comodines de un nombre: `*`, `?` y `[abc]`.
fn to_regex(glob: &str) -> Option<Regex> {
    let mut out = String::from("^");
    let mut inside = false;
    for c in glob.chars() {
        match c {
            ']' if inside => (inside, _) = (false, out.push(']')),
            '!' if inside && out.ends_with('[') => out.push('^'),
            '-' if inside => out.push('-'),
            '[' if !inside => (inside, _) = (true, out.push('[')),
            '*' if !inside => out.push_str(".*"),
            '?' if !inside => out.push('.'),
            _ => out.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
        }
    }
    RegexBuilder::new(&(out + "$")).case_insensitive(true).dot_matches_new_line(true).build().ok()
}

pub struct Chooser {
    pub(super) request: Request,
    /// Nombre y qué deja ver. Los de la aplicación van primero y en su orden.
    filters: Vec<(String, Option<Arc<Keep>>)>,
    filter: usize,
    pub(super) name: String,
    /// El nombre ya ha recibido el teclado.
    ready: bool,
    answer: Option<Answer>,
}

impl Chooser {
    fn new(request: Request) -> Self {
        let name = |f: &Filter| if f.name.trim().is_empty() { [&f.globs[..], &f.mimes].concat().join(", ") } else { f.name.clone() };
        let mut filters: Vec<_> = match request.mode {
            Mode::Folders => vec![(String::new(), Some(Arc::new(Keep::Folders)))],
            _ => request.filters.iter().map(|f| (name(f), Keep::new(f).map(Arc::new))).collect(),
        };
        // El tipo sale del nombre: lo que no lo diga tiene que poder verse.
        if filters.iter().all(|(_, keep)| keep.is_some()) && request.mode != Mode::Folders {
            filters.push(("Todos los archivos".into(), None));
        }
        let filter = request.filter.min(filters.len() - 1);
        Self { filters, filter, name: request.name.clone(), ready: false, answer: None, request }
    }

    pub(super) fn keep(&self) -> Option<&Arc<Keep>> {
        self.filters[self.filter].1.as_ref()
    }

    pub(super) fn is_single(&self) -> bool {
        !self.request.multiple || matches!(self.request.mode, Mode::Save | Mode::SaveAll)
    }

    pub(super) fn saves(&self) -> bool {
        self.request.mode == Mode::Save
    }

    pub(super) fn height(&self) -> f32 {
        BAR + if self.saves() { ROW } else { 0.0 } + if self.request.choices.is_empty() { 0.0 } else { ROW }
    }

    /// El título de la ventana si la aplicación no dice ninguno.
    fn title(request: &Request) -> &str {
        match request.mode {
            _ if !request.title.trim().is_empty() => request.title.trim(),
            Mode::Open => "Abrir archivo",
            Mode::Folders => "Elegir carpeta",
            Mode::Save | Mode::SaveAll => "Guardar como",
        }
    }

    fn accept(&self) -> &str {
        match self.request.mode {
            _ if !self.request.accept.trim().is_empty() => self.request.accept.trim(),
            Mode::Open => "Abrir",
            Mode::Folders => "Elegir",
            Mode::Save | Mode::SaveAll => "Guardar",
        }
    }
}

/// Lo que aquí no se hace: se está eligiendo para otra aplicación.
pub(super) fn is_forbidden(action: &Action) -> bool {
    use Action::*;
    matches!(
        action,
        Drag { .. } | Clip { .. } | Paste | Rename | Trash | Delete | Restore | EmptyTrash | Undo | Extract | Compress | OpenWith(_) | Settings
    )
}

fn name_id() -> Id {
    Id::unique("nombre con el que guardar")
}

impl Files {
    /// La ventana para elegir lo que pide otra aplicación, y su título.
    pub fn choosing(request: Request, config: Config, cache: PathBuf, trash: PathBuf) -> (Self, String) {
        let asked = request.folder.as_deref().and_then(places::from_uri);
        let folder = asked.filter(|dir| net::ask(dir, Path::is_dir).unwrap_or(false)).unwrap_or_else(places::home);
        let title = Chooser::title(&request).replace(char::is_control, " ");
        let mut files = Self::new(vec![folder], None, config, cache, trash);
        files.chooser = Some(Chooser::new(request));
        (files, title)
    }

    pub fn answer(&mut self) -> Option<Answer> {
        self.chooser.as_mut()?.answer.take()
    }

    /// Enseña solo lo que deja ver el filtro.
    pub(super) fn filter(&mut self) {
        let Some(chooser) = &self.chooser else { return };
        let (keep, order) = (chooser.keep().cloned(), self.order);
        let tab = &mut self.tabs[self.current];
        tab.panes().for_each(|p| p.limit(&keep, order));
        if let Some(search) = &mut tab.search {
            search.query.keep = keep;
        }
    }

    /// Dónde se guardaría: la carpeta más adentro que esté abierta.
    fn destination(&self) -> PathBuf {
        let tab = &self.tabs[self.current];
        tab.side.as_ref().filter(|_| tab.search.is_none()).unwrap_or(&tab.main).dir.clone()
    }

    fn answer_with(&mut self, paths: &[PathBuf]) {
        let Some(chooser) = &mut self.chooser else { return };
        let choices = chooser.request.choices.iter().map(|c| (c.id.clone(), c.value.clone())).collect();
        let filter = Some(chooser.filter).filter(|i| *i < chooser.request.filters.len());
        chooser.answer = Some(Answer { uris: paths.iter().map(|p| uri(p)).collect(), filter, choices });
        self.done = true;
    }

    /// Se ha pulsado dos veces en un archivo, o Intro.
    pub(super) fn take(&mut self, path: PathBuf) {
        match self.chooser.as_ref().map(|c| c.request.mode) {
            Some(Mode::Open) => self.answer_with(&[path]),
            Some(Mode::Save) => self.save_as(path),
            _ => {}
        }
    }

    /// El botón de aceptar.
    pub(super) fn accept(&mut self) {
        let Some(chooser) = &self.chooser else { return };
        let (mode, multiple) = (chooser.request.mode, chooser.request.multiple);
        let here = self.destination();
        let chosen: Vec<_> = self.tab().active().selection().map(|e| (e.path.clone(), e.kind == Kind::Folder)).collect();
        let only = |folders: bool| {
            let paths = chosen.iter().filter(|(_, is)| *is == folders).map(|(p, _)| p.clone());
            paths.take(if multiple { usize::MAX } else { 1 }).collect::<Vec<_>>()
        };
        match mode {
            Mode::Open => match (&only(false)[..], &chosen[..]) {
                ([], [(folder, _)]) => self.go(Place::new(folder.clone())),
                ([], _) => self.notice = Some("Elige un archivo.".into()),
                (files, _) => self.answer_with(files),
            },
            Mode::Folders => {
                let folders = only(true);
                self.answer_with(if folders.is_empty() { std::slice::from_ref(&here) } else { &folders });
            }
            Mode::Save => {
                let name = self.chooser.as_ref().map_or("", |c| c.name.trim()).to_string();
                match dialogs::check_letters(&name) {
                    Ok(()) => self.save_as(here.join(name)),
                    Err(why) => self.notice = Some(why.into()),
                }
            }
            Mode::SaveAll => {
                if self.can_write(&here) {
                    let names = self.chooser.as_ref().map(|c| c.request.names.clone()).unwrap_or_default();
                    self.answer_with(&free_names(&here, &names));
                }
            }
        }
    }

    fn can_write(&mut self, dir: &Path) -> bool {
        use rustix::fs::{Access, access};
        let can = net::ask(dir, |d| access(d, Access::WRITE_OK | Access::EXEC_OK).is_ok()) == Some(true);
        if !can {
            self.notice = Some(format!("No se puede guardar en «{}».", title(dir)));
        }
        can
    }

    fn save_as(&mut self, to: PathBuf) {
        if !self.can_write(to.parent().unwrap_or(&to)) {
            return;
        }
        match net::ask(&to, |p| fs::metadata(p).map(|m| m.is_dir()).or_else(|_| fs::symlink_metadata(p).map(|_| false))) {
            Some(Ok(true)) => self.notice = Some(format!("«{}» es una carpeta: escribe otro nombre.", title(&to))),
            Some(Ok(false)) => self.dialog = Some(Dialog::Replace { to }),
            Some(Err(_)) => self.answer_with(&[to]),
            None => self.notice = Some("La carpeta de red no contesta.".into()),
        }
    }

    pub(super) fn replace(&mut self, to: PathBuf) {
        self.answer_with(&[to]);
    }

    /// Las teclas propias de elegir. Devuelve si ya no hay que mirar más.
    pub(super) fn chooser_keys(&mut self, ui: &Ui, actions: &mut Vec<Action>) -> bool {
        let Some(chooser) = &self.chooser else { return false };
        let hit = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));
        let saves = chooser.saves();
        if hit(Modifiers::CTRL, Key::Enter) {
            actions.push(Action::Accept);
            return true;
        }
        if ui.memory(|m| m.has_focus(name_id())) {
            // Mientras se escribe el nombre, el resto del teclado es suyo.
            for (key, action) in [(Key::L, Action::EditPath), (Key::F, Action::Search)] {
                if hit(Modifiers::CTRL, key) {
                    actions.push(action);
                }
            }
            if hit(Modifiers::NONE, Key::Enter) {
                actions.push(Action::Accept);
            }
            return true;
        }
        if self.preview.is_none() && !(egui::Popup::is_any_open(ui.ctx())) && hit(Modifiers::NONE, Key::Enter) {
            let one = self.tab().active().chosen.len() <= 1;
            let picked = self.tab().active().entry().map(|e| (e.path.clone(), e.kind));
            actions.push(match picked {
                Some((path, Kind::Folder)) if one => Action::Go(path),
                Some((path, kind)) if saves && kind != Kind::Folder => Action::Open(path),
                _ => Action::Accept,
            });
            return true;
        }
        false
    }

    /// El menú de lo que se puede hacer aquí.
    pub(super) fn chooser_options(&mut self, item: Option<Item>) -> Vec<(&'static str, &'static str, Action)> {
        let properties = ("Propiedades", "Alt+Intro", Action::Properties);
        let Some(Item { path, kind, .. }) = item else {
            return vec![("Carpeta nueva", "Ctrl+Mayús+N", Action::NewFolder), properties];
        };
        let mut out = vec![];
        if self.tab().search.is_some() {
            out.push(("Ver en su carpeta", "", Action::Reveal(path.clone())));
        }
        if kind == Kind::Folder {
            out.push(("Abrir", "Intro", Action::Go(path.clone())));
            out.push(("Abrir al lado", "", Action::Enter(path.clone())));
            out.push(("Abrir en otra pestaña", "", Action::NewTab(path)));
        } else {
            out.push(("Elegir", "Intro", Action::Open(path)));
            out.push(("Ver", "Espacio", Action::Preview));
        }
        if self.tab().search.is_none() {
            out.extend([("", "", Action::Reload), ("Carpeta nueva aquí", "Ctrl+Mayús+N", Action::NewFolder)]);
        }
        out.extend([("", "", Action::Reload), properties]);
        out
    }

    /// Abajo, en vez de las teclas: el nombre, el tipo y los botones.
    pub(super) fn chooser_footer(&mut self, ui: &mut Ui, bar: Rect, pal: &Palette, actions: &mut Vec<Action>) {
        let here = title(&self.destination());
        let Some(mut chooser) = self.chooser.take() else { return };
        let mut top = bar.top() + 6.0;
        if chooser.saves() {
            let row = Rect::from_min_size(pos2(bar.left() + PAD, top), vec2(bar.width() - PAD * 2.0, ROW));
            let place = row.with_min_x(row.right() - (row.width() * 0.3).min(280.0));
            label(ui.painter(), row, "Nombre", 14.0, pal.muted, Align::Min);
            label(ui.painter(), place, &format!("en «{here}»"), 14.0, pal.muted, Align::Min);
            let field = Rect::from_min_max(pos2(row.left() + 68.0, row.top() + 4.0), pos2(place.left() - 12.0, row.bottom() - 4.0));
            let edit = egui::TextEdit::singleline(&mut chooser.name).id(name_id()).font(FontId::proportional(15.0));
            let r = ui.put(field, edit.margin(vec2(10.0, 9.0)));
            if !std::mem::replace(&mut chooser.ready, true) {
                r.request_focus();
                // Lo normal es cambiar el nombre y dejar la terminación.
                let stem = Path::new(&chooser.name).file_stem().map_or(0, |s| s.to_string_lossy().chars().count());
                let range = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(stem));
                let mut state = egui::TextEdit::load_state(ui.ctx(), name_id()).unwrap_or_default();
                state.cursor.set_char_range(Some(range));
                state.store(ui.ctx(), name_id());
                ui.ctx().request_repaint();
            }
            if r.changed() {
                self.notice = None;
            }
            top = row.bottom();
        }
        if !chooser.request.choices.is_empty() {
            let row = Rect::from_min_size(pos2(bar.left() + PAD, top), vec2(bar.width() - PAD * 2.0, ROW));
            let mut child = ui.new_child(UiBuilder::new().max_rect(row).id_salt("preguntas").layout(egui::Layout::left_to_right(Align::Center)));
            child.shrink_clip_rect(row);
            stand_out(&mut child);
            for choice in &mut chooser.request.choices {
                show_question(&mut child, choice);
                child.add_space(18.0);
            }
        }

        let row = Rect::from_min_max(pos2(bar.left() + PAD, bar.bottom() - BAR), pos2(bar.right() - PAD, bar.bottom() - 9.0));
        let options = [("Cancelar", None), (chooser.accept(), Some(pal.accent))];
        let (pressed, mut right) = dialogs::buttons_as(ui, "elegir", row, pal, &options);
        match pressed {
            Some(0) => self.done = true,
            Some(_) => actions.push(Action::Accept),
            None => {}
        }
        if chooser.filters.len() > 1 {
            let width = (row.width() * 0.3).min(240.0);
            let at = Rect::from_min_size(pos2(right - 8.0 - width, row.bottom() - 38.0), vec2(width, 38.0));
            let mut child = ui.new_child(UiBuilder::new().max_rect(at).id_salt("tipos"));
            child.spacing_mut().interact_size.y = 38.0;
            stand_out(&mut child);
            let names: Vec<_> = chooser.filters.iter().map(|(name, _)| name.as_str()).collect();
            if let Some(i) = combo(&mut child, "tipo", width, &names, chooser.filter) {
                chooser.filter = i;
                ui.ctx().request_repaint();
            }
            right = at.left() - 8.0;
        }
        let mut left = row.left();
        if chooser.request.mode != Mode::Open {
            let r = view::icon_button(ui, pos2(left + 14.0, row.bottom() - 19.0), look::PLUS, "carpeta nueva", pal, true);
            if r.on_hover_text(format!("Carpeta nueva en «{here}» (Ctrl+Mayús+N)")).clicked() {
                self.look_at(true);
                actions.push(Action::NewFolder);
            }
            left += 44.0;
        }
        let chosen: Vec<_> = self.tab().active().selection().map(|e| (e.name.clone(), e.kind == Kind::Folder)).collect();
        let text = match (&self.notice, chooser.request.mode) {
            (Some(text), _) => text.clone(),
            (_, Mode::Save) => String::new(),
            (_, Mode::SaveAll) => format!("{} en «{here}»", items(chooser.request.names.len())),
            (_, Mode::Folders) => match &chosen.iter().filter(|(_, folder)| *folder).collect::<Vec<_>>()[..] {
                [] => format!("«{here}»"),
                [(name, _)] => format!("«{name}»"),
                many => format!("{} carpetas", many.len()),
            },
            (_, Mode::Open) => match &chosen.iter().filter(|(_, folder)| !*folder).collect::<Vec<_>>()[..] {
                [] => "Nada elegido".into(),
                [(name, _)] => name.clone(),
                many => format!("{} elegidos", view::thousands(many.len())),
            },
        };
        let color = if self.notice.is_some() { pal.highlight } else { pal.muted };
        let line = Rect::from_min_max(pos2(left, row.bottom() - 38.0), pos2(right - 8.0, row.bottom()));
        label(ui.painter(), line, &text, 14.0, color, Align::Min);
        self.chooser = Some(chooser);
    }

    /// Vuelve a escribir el nombre, después de decir que no se sustituya.
    pub(super) fn rewrite(&mut self) {
        if let Some(chooser) = &mut self.chooser {
            chooser.ready = false;
        }
    }
}

/// La barra es del color de las tarjetas: así se ve dónde pulsar.
fn stand_out(ui: &mut Ui) {
    let widgets = &mut ui.visuals_mut().widgets;
    (widgets.inactive.weak_bg_fill, widgets.inactive.bg_fill) = (palette().hover, palette().hover);
    widgets.hovered.weak_bg_fill = palette().border;
}

fn combo(ui: &mut Ui, id: &str, width: f32, names: &[&str], now: usize) -> Option<usize> {
    let mut picked = None;
    egui::ComboBox::from_id_salt(id).width(width).selected_text(names.get(now).copied().unwrap_or_default()).truncate().show_ui(ui, |ui| {
        for (i, name) in names.iter().enumerate() {
            if ui.selectable_label(i == now, *name).clicked() {
                picked = Some(i);
            }
        }
    });
    picked
}

fn show_question(ui: &mut Ui, choice: &mut crate::portal::Choice) {
    if choice.options.is_empty() {
        let mut on = choice.value == "true";
        if ui.checkbox(&mut on, choice.name.as_str()).changed() {
            choice.value = on.to_string();
        }
        return;
    }
    let now = choice.options.iter().position(|(id, _)| *id == choice.value).unwrap_or(0);
    // Si no dice cuál, vale la que se ve.
    choice.value.clone_from(&choice.options[now].0);
    ui.label(RichText::new(choice.name.as_str()).color(palette().muted));
    let names: Vec<_> = choice.options.iter().map(|(_, name)| name.as_str()).collect();
    if let Some(i) = combo(ui, &choice.id, 170.0, &names, now) {
        choice.value.clone_from(&choice.options[i].0);
    }
}

/// Un nombre libre para cada uno: aquí no se pregunta si sustituir.
fn free_names(dir: &Path, names: &[String]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vec![];
    for name in names {
        let file = Path::new(name);
        let stem = file.file_stem().unwrap_or_default().to_string_lossy();
        let end = file.extension().map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
        let all = std::iter::once(name.clone()).chain((2..).map(|n| format!("{stem} ({n}){end}")));
        let taken = |p: &PathBuf| out.contains(p) || dialogs::exists(p);
        let path = all.map(|n| dir.join(n)).find(|p| !taken(p)).unwrap();
        out.push(path);
    }
    out
}
