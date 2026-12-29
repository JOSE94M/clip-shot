//! Lo que la ventana pregunta y las tareas que enseña mientras duran.

use super::*;
use crate::{
    jobs::{Amount, Job, Stop, count},
    pack::{self, Format},
    view::{size, thousands},
};
use files_ops::Decision;
use chrono::TimeZone;
use std::{fs, os::unix::fs::MetadataExt};

/// Para lo que no tiene vuelta atrás.
const DANGER: Color32 = Color32::from_rgb(0xb8, 0x3a, 0x4e);
const JOB: f32 = 50.0;
/// Lo que se espera al salir a algo de red que no contesta.
const GIVE_UP: Duration = Duration::from_secs(10);

/// Con el día y la hora: aquí se viene a distinguir un archivo de otro.
fn moment(meta: &fs::Metadata) -> String {
    let time = Local.timestamp_opt(meta.mtime(), 0).single();
    time.map_or_else(String::new, |t| format!("{}, {}", view::date(meta.mtime(), 0), t.format("%H:%M")))
}

fn exact(bytes: u64) -> String {
    if bytes < 1024 { format!("{bytes} bytes") } else { size(bytes) }
}

/// Lo que hay dentro de unas rutas, que se cuenta en otro hilo.
pub struct Counting {
    amount: Option<Amount>,
    incoming: Receiver<Amount>,
    _stop: Stop,
}

impl Counting {
    fn new(paths: Vec<PathBuf>, waker: &Waker) -> Self {
        let stop = Stop::default();
        let cancel = stop.0.clone();
        Self { amount: None, incoming: background(waker, move || count(paths, &cancel)), _stop: stop }
    }

    fn get(&mut self) -> Option<Amount> {
        self.amount = self.amount.or_else(|| self.incoming.try_recv().ok());
        self.amount
    }

    fn text(&mut self) -> String {
        let Some(a) = self.get() else { return "Contando…".into() };
        let files = if a.files == 1 { "1 archivo".into() } else { format!("{} archivos", thousands(a.files)) };
        let folders = match a.folders {
            0 => String::new(),
            1 => " en 1 carpeta".into(),
            n => format!(" en {} carpetas", thousands(n)),
        };
        format!("{files}{folders}, {}", exact(a.bytes))
    }
}

pub enum Dialog {
    /// Escribir el nombre de una carpeta nueva, o el que tendrá `old`.
    Name { dir: PathBuf, old: Option<PathBuf>, text: String, ready: bool, error: String },
    /// El nombre va sin la terminación, que la pone el formato.
    Pack { dir: PathBuf, paths: Vec<PathBuf>, text: String, format: Format, ready: bool, error: String },
    Delete { paths: Vec<PathBuf>, inside: Counting },
    Properties { title: String, lines: Vec<(&'static str, String)>, inside: Counting },
    /// La aplicación va a escribir encima de esto.
    Replace { to: PathBuf },
    /// Se quiere cerrar con algo en marcha; `leaving`, desde cuándo se está parando.
    Closing { leaving: Option<Instant> },
}

impl Dialog {
    pub fn new_folder(dir: PathBuf) -> Self {
        let names = std::iter::once("Carpeta nueva".to_string()).chain((2..).map(|n| format!("Carpeta nueva {n}")));
        let text = names.into_iter().find(|n| !exists(&dir.join(n))).unwrap();
        Self::Name { dir, old: None, text, ready: false, error: String::new() }
    }

    pub fn rename(path: PathBuf) -> Self {
        let text = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let dir = path.parent().unwrap_or(&path).to_path_buf();
        Self::Name { dir, old: Some(path), text, ready: false, error: String::new() }
    }

    /// Queda junto a lo primero que se eligió.
    pub fn pack(paths: Vec<PathBuf>) -> Self {
        let dir = paths[0].parent().unwrap_or(&paths[0]).to_path_buf();
        let name = match &paths[..] {
            [path] if net::ask(path, Path::is_dir).unwrap_or(false) => path.file_name(),
            [path] => path.file_stem(),
            _ => dir.file_name(),
        };
        let name = name.map_or("Archivos".into(), |n| n.to_string_lossy().into_owned());
        let names = std::iter::once(name.clone()).chain((2..).map(|n| format!("{name} ({n})")));
        let taken = |n: &String| Format::ALL.iter().any(|f| exists(&dir.join(format!("{n}{}", f.end()))));
        let text = names.into_iter().find(|n| !taken(n)).unwrap();
        Self::Pack { dir, paths, text, format: Format::Zip, ready: false, error: String::new() }
    }

    pub fn delete(paths: Vec<PathBuf>, waker: &Waker) -> Self {
        Self::Delete { inside: Counting::new(paths.clone(), waker), paths }
    }

    pub fn properties(paths: Vec<PathBuf>, waker: &Waker) -> Self {
        let up = paths[0].parent().unwrap_or(&paths[0]).to_string_lossy().into_owned();
        let mut lines = vec![("Está en", up)];
        let title = match &paths[..] {
            [path] => {
                let ask = |path: &Path| fs::symlink_metadata(path).map(|meta| details(path, &meta));
                match net::ask(path, ask) {
                    Some(Ok(more)) => lines.extend(more),
                    Some(Err(e)) => lines.push(("Aviso", jobs::explain(&e, What::Copy))),
                    None => lines.push(("Aviso", "la red no contesta".into())),
                }
                path.file_name().map_or("/".into(), |n| n.to_string_lossy().into_owned())
            }
            _ => items(paths.len()),
        };
        Self::Properties { title, lines, inside: Counting::new(paths, waker) }
    }

    pub fn is_counting(&self) -> bool {
        match self {
            Self::Delete { inside, .. } | Self::Properties { inside, .. } => inside.amount.is_none(),
            _ => false,
        }
    }
}

/// Si la red no contesta se da por libre: el motor no pisa nada.
pub(super) fn exists(path: &Path) -> bool {
    net::ask(path, |p| fs::symlink_metadata(p).is_ok()).unwrap_or(false)
}

fn details(path: &Path, meta: &fs::Metadata) -> Vec<(&'static str, String)> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let kind = match meta {
        m if m.is_dir() => Kind::Folder.name().into(),
        m if m.is_symlink() => format!("Enlace a {}", fs::read_link(path).unwrap_or_default().display()),
        m if m.is_file() => Kind::of(&name).name().into(),
        _ => "Dispositivo o canal".into(),
    };
    let who = [(6, "tú"), (3, "tu grupo"), (0, "los demás")].map(|(shift, who)| {
        let bits = meta.mode() >> shift & 7;
        let can = [(4, "leer"), (2, "escribir"), (1, if meta.is_dir() { "entrar" } else { "ejecutar" })];
        let can: Vec<_> = can.into_iter().filter(|(bit, _)| bits & bit != 0).map(|(_, name)| name).collect();
        let own = if shift == 6 && meta.uid() != rustix::process::getuid().as_raw() { "su dueño" } else { who };
        format!("{own}: {}", if can.is_empty() { "nada".into() } else { can.join(", ") })
    });
    vec![("Tipo", kind), ("Modificado", moment(meta)), ("Permisos", who.join("\n"))]
}

/// Comprueba un nombre antes de dárselo al motor, que tampoco pisaría nada.
fn check_name(dir: &Path, name: &str, old: Option<&Path>) -> Result<PathBuf, &'static str> {
    check_letters(name)?;
    let to = dir.join(name);
    if old != Some(&to) && exists(&to) { Err("Ya hay algo con ese nombre.") } else { Ok(to) }
}

pub(super) fn check_letters(name: &str) -> Result<(), &'static str> {
    match name {
        "" => Err("Escribe un nombre."),
        "." | ".." => Err("Ese nombre está reservado."),
        _ if name.contains(['/', '\0']) => Err("No puede llevar «/»."),
        _ if name.len() > 255 => Err("Es demasiado largo."),
        _ => Ok(()),
    }
}

impl Job {
    /// Qué contar al terminar, si hace falta.
    pub fn summary(&self, can_undo: bool) -> Option<String> {
        let done = self.made.iter().filter(|p| self.what != What::Delete || p.extension().is_none_or(|e| e != "trashinfo")).count();
        let (one, many) = match self.what {
            What::Create | What::Rename => return None,
            What::Copy => ("copiado", "copiados"),
            What::Move => ("movido", "movidos"),
            What::Trash => ("en la papelera", "en la papelera"),
            What::Delete => ("borrado", "borrados"),
            What::Restore => ("restaurado", "restaurados"),
            What::Undo => return Some(if self.cancelled { "Deshecho a medias." } else { "Deshecho." }.into()),
        };
        let mut text = format!("{} {}", items(done), if done == 1 { one } else { many });
        if self.skipped > 0 {
            text = format!("{text}, {} sin tocar", thousands(self.skipped));
        }
        if self.cancelled && done == 0 {
            return Some("Cancelado.".into());
        }
        if self.cancelled {
            text = format!("Cancelado: {text}");
        }
        Some(if can_undo && done > 0 && self.what != What::Delete { format!("{text} · Ctrl+Z lo deshace") } else { text })
    }
}

impl Files {
    pub(super) fn is_asking(&self) -> bool {
        self.dialog.is_some() || self.jobs.list.iter().any(|j| j.conflict.is_some() || j.failure.is_some())
    }

    /// Esc: cierra lo que se esté preguntando sin hacer nada más.
    pub(super) fn dismiss(&mut self) -> bool {
        match &self.dialog {
            Some(Dialog::Closing { leaving: Some(_) }) => return true,
            Some(_) => {
                self.dialog = None;
                return true;
            }
            None => {}
        }
        let Some(job) = self.jobs.list.iter_mut().find(|j| j.conflict.is_some() || j.failure.is_some()) else { return false };
        if job.failure.take().is_none() {
            job.cancel();
        }
        true
    }

    pub(super) fn show_dialogs(&mut self, ui: &Ui, full: Rect, pal: &Palette) {
        let before = self.is_asking();
        if let Some(mut dialog) = self.dialog.take() {
            if self.show_dialog(ui, full, pal, &mut dialog) {
                self.dialog = Some(dialog);
            }
        } else if let Some(i) = self.jobs.list.iter().position(|j| j.conflict.is_some()) {
            self.show_conflict(ui, full, pal, i);
        } else if let Some(i) = self.jobs.list.iter().position(|j| j.failure.is_some()) {
            self.show_failure(ui, full, pal, i);
        }
        if before != self.is_asking() || self.done {
            ui.ctx().request_repaint();
        }
    }

    /// Devuelve si sigue abierto.
    fn show_dialog(&mut self, ui: &Ui, full: Rect, pal: &Palette, dialog: &mut Dialog) -> bool {
        let enter = ui.input(|i| i.key_pressed(Key::Enter));
        match dialog {
            Dialog::Name { dir, old, text, ready, error } => {
                let (title, verb) = if old.is_some() { ("Cambiar el nombre", "Cambiar") } else { ("Carpeta nueva", "Crear") };
                let mut pressed = None;
                modal(ui, full, "nombre", vec2(480.0, 196.0), pal, |ui, rect| {
                    ui.heading(title);
                    ui.add_space(8.0);
                    // Lo normal es cambiar el nombre y dejar la extensión.
                    let stem = || {
                        let file = old.as_ref().filter(|p| !net::ask(p, Path::is_dir).unwrap_or(false));
                        file.and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().chars().count())
                    };
                    name_field(ui, rect.width(), text, ready, error, stem, pal);
                    pressed = buttons(ui, rect, pal, &[("Cancelar", None), (verb, Some(pal.accent))]);
                });
                if pressed == Some(0) {
                    return false;
                }
                if pressed.is_none() && !enter {
                    return true;
                }
                match check_name(dir, text.trim(), old.as_deref()) {
                    Err(why) => {
                        *error = why.into();
                        *ready = false;
                        return true;
                    }
                    Ok(to) => match old.take() {
                        Some(from) if from == to => {}
                        Some(from) => {
                            // La carpeta abierta al lado dejaría de existir.
                            if self.tab().side.as_ref().is_some_and(|s| s.dir.starts_with(&from)) {
                                self.close_side();
                            }
                            self.start(What::Rename, vec![Operation::Rename { from, to }]);
                        }
                        None => self.start(What::Create, vec![Operation::CreateDir(to)]),
                    },
                }
                false
            }
            Dialog::Pack { dir, paths, text, format, ready, error } => {
                let mut pressed = None;
                modal(ui, full, "comprimir", vec2(520.0, 268.0), pal, |ui, rect| {
                    let what = match &paths[..] {
                        [one] => format!("«{}»", one.file_name().unwrap_or_default().to_string_lossy()),
                        _ => items(paths.len()),
                    };
                    ui.add(egui::Label::new(RichText::new(format!("Comprimir {what}")).heading()).truncate());
                    ui.add_space(8.0);
                    name_field(ui, rect.width(), text, ready, error, || None, pal);
                    let now = Format::ALL.iter().position(|f| f == format).unwrap_or(0);
                    if let Some(i) = ui_kit::tabs(ui, &Format::ALL.map(Format::end), now) {
                        *format = Format::ALL[i];
                        error.clear();
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new(format.hint()).size(13.0).color(pal.muted));
                    pressed = buttons(ui, rect, pal, &[("Cancelar", None), ("Comprimir", Some(pal.accent))]);
                });
                if pressed == Some(0) {
                    return false;
                }
                if pressed.is_none() && !enter {
                    return true;
                }
                let name = text.trim();
                // Quien la escriba no la quiere dos veces.
                let name = name.strip_suffix(format.end()).unwrap_or(name);
                let full = if name.is_empty() { String::new() } else { format!("{name}{}", format.end()) };
                match check_name(dir, &full, None) {
                    Err(why) => {
                        *error = why.into();
                        *ready = false;
                        true
                    }
                    Ok(to) => {
                        self.extracting.push(pack::start(std::mem::take(paths), to, *format, &self.waker));
                        false
                    }
                }
            }
            Dialog::Delete { paths, inside } => {
                let name = |p: &PathBuf| format!("«{}»", p.file_name().unwrap_or_default().to_string_lossy());
                let what = if let [one] = &paths[..] { name(one) } else { items(paths.len()) };
                let mut pressed = None;
                let ready = inside.get().is_some();
                let outside = modal(ui, full, "borrar", vec2(520.0, 216.0), pal, |ui, rect| {
                    ui.add(egui::Label::new(RichText::new(format!("¿Borrar {what} para siempre?")).heading()).truncate());
                    ui.add_space(10.0);
                    ui.label(inside.text());
                    ui.add_space(4.0);
                    ui.label(RichText::new("No pasa por la papelera y no se puede deshacer.").color(pal.muted));
                    let fill = if ready { DANGER } else { pal.border };
                    pressed = buttons(ui, rect, pal, &[("Cancelar", None), ("Borrar para siempre", Some(fill))]);
                });
                if ready && (pressed == Some(1) || enter) {
                    self.delete(std::mem::take(paths));
                    return false;
                }
                pressed != Some(0) && !outside
            }
            Dialog::Replace { to } => {
                // Dejar pulsado Intro no puede sustituir nada.
                let again = |i: &egui::InputState| i.events.iter().any(|e| matches!(e, Event::Key { key: Key::Enter, pressed: true, repeat: false, .. }));
                let mut pressed = None;
                modal(ui, full, "sustituir", vec2(520.0, 216.0), pal, |ui, rect| {
                    ui.add(egui::Label::new(RichText::new(format!("¿Sustituir «{}»?", title(to))).heading()).truncate());
                    ui.add_space(10.0);
                    if let Some(Ok(m)) = net::ask(to, |p| fs::metadata(p)) {
                        ui.label(format!("Ya está en «{}»: {}, {}.", title(to.parent().unwrap_or(to)), exact(m.len()), moment(&m)));
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new("La aplicación escribirá encima. El que hay no va a la papelera.").color(pal.muted));
                    pressed = buttons(ui, rect, pal, &[("Cancelar", None), ("Sustituir", Some(DANGER))]);
                });
                if pressed == Some(1) || ui.input(again) {
                    self.replace(std::mem::take(to));
                    return false;
                }
                if pressed == Some(0) {
                    self.rewrite();
                }
                pressed.is_none()
            }
            Dialog::Properties { title, lines, inside } => {
                let mut pressed = None;
                let outside = modal(ui, full, "propiedades", vec2(520.0, 380.0), pal, |ui, rect| {
                    ui.add(egui::Label::new(RichText::new(title.as_str()).heading()).truncate());
                    ui.add_space(10.0);
                    let inside = ("Contenido", inside.text());
                    for (name, value) in lines.iter().chain([&inside]) {
                        ui.horizontal_top(|ui| {
                            let (at, _) = ui.allocate_exact_size(vec2(110.0, 24.0), Sense::hover());
                            label(ui.painter(), at, name, 14.0, pal.muted, Align::Min);
                            ui.add_space(4.0);
                            ui.vertical(|ui| {
                                ui.add_space(3.0);
                                ui.add(egui::Label::new(value.as_str()).wrap());
                            });
                        });
                    }
                    pressed = buttons(ui, rect, pal, &[("Cerrar", Some(pal.accent))]);
                });
                pressed.is_none() && !outside && !enter
            }
            Dialog::Closing { leaving } => {
                if self.jobs.running().next().is_none() && self.extracting.is_empty() {
                    // Acabó solo mientras se decidía: solo se cierra si se pidió parar.
                    self.done = leaving.is_some();
                    return false;
                }
                // Una red caída puede no soltar nunca lo que se le ha pedido.
                let stuck = leaving.is_some_and(|since| since.elapsed() > GIVE_UP);
                if stuck && self.jobs.running().all(Job::is_remote) && self.extracting.iter().all(|e| e.paths.iter().any(|p| net::is_remote(p))) {
                    self.done = true;
                    return false;
                }
                let mut pressed = None;
                modal(ui, full, "cerrar", vec2(520.0, 216.0), pal, |ui, rect| {
                    ui.heading(if leaving.is_some() { "Parando…" } else { "Todavía hay algo en marcha" });
                    ui.add_space(10.0);
                    let titles = self.jobs.running().map(Job::title).chain(self.extracting.iter().map(|e| e.title.clone()));
                    for title in titles.take(2) {
                        ui.add(egui::Label::new(title).truncate());
                    }
                    ui.label(RichText::new("Si lo paras, lo que ya está hecho se queda y no queda nada a medias.").color(pal.muted));
                    if leaving.is_none() {
                        pressed = buttons(ui, rect, pal, &[("Parar y salir", None), ("Seguir", Some(pal.accent))]);
                    }
                });
                if pressed == Some(0) {
                    *leaving = Some(Instant::now());
                    self.jobs.list.iter_mut().for_each(Job::cancel);
                    self.extracting.iter().for_each(Extraction::cancel);
                    ui.ctx().request_repaint();
                }
                pressed != Some(1)
            }
        }
    }

    fn show_conflict(&mut self, ui: &Ui, full: Rect, pal: &Palette, i: usize) {
        let job = &mut self.jobs.list[i];
        let Some((from, to)) = job.conflict.clone() else { return };
        let all = &mut self.same_for_all;
        let describe = |path: &Path| match net::ask(path, |p| fs::symlink_metadata(p)) {
            Some(Ok(m)) if m.is_dir() => format!("carpeta, {}", moment(&m)),
            Some(Ok(m)) => format!("{}, {}", exact(m.len()), moment(&m)),
            Some(Err(_)) => "ya no está".into(),
            None => "la red no contesta".into(),
        };
        let name = to.file_name().unwrap_or_default().to_string_lossy();
        let place = title(to.parent().unwrap_or(&to));
        let (many, height) = if job.total() > 1 { (true, 296.0) } else { (false, 232.0) };
        let mut pressed = None;
        modal(ui, full, "ya existe", vec2(600.0, height), pal, |ui, rect| {
            ui.add(egui::Label::new(RichText::new(format!("«{name}» ya existe en «{place}»")).heading()).truncate());
            ui.add_space(10.0);
            for (which, path) in [("El que hay", &to), ("El nuevo", &from)] {
                ui.horizontal(|ui| {
                    let (at, _) = ui.allocate_exact_size(vec2(90.0, 24.0), Sense::hover());
                    label(ui.painter(), at, which, 14.0, pal.muted, Align::Min);
                    ui.label(describe(path));
                });
            }
            ui.add_space(6.0);
            let warning = if net::ask(&to, Path::is_dir).unwrap_or(false) {
                "Sustituir lleva a la papelera la carpeta que hay, con todo lo que tiene: no las junta."
            } else {
                "Sustituir lleva a la papelera el que hay."
            };
            ui.label(RichText::new(warning).color(pal.muted));
            if many {
                ui.add_space(6.0);
                ui_kit::settings::switch(ui, all, "Lo mismo con los demás", "No vuelve a preguntar en esta tarea.");
            }
            let options = [("Cancelar", None), ("Omitir", None), ("Sustituir", None), ("Conservar los dos", Some(pal.accent))];
            pressed = buttons(ui, rect, pal, &options);
        });
        let choice = match pressed {
            None => return,
            Some(0) => return job.cancel(),
            Some(1) => Decision::Skip,
            Some(2) => Decision::Replace,
            _ => Decision::KeepBoth,
        };
        job.resolve(choice, many && std::mem::take(all));
    }

    fn show_failure(&mut self, ui: &Ui, full: Rect, pal: &Palette, i: usize) {
        let job = &mut self.jobs.list[i];
        let Some(failure) = &job.failure else { return };
        let verb = match job.what {
            What::Create => "crear la carpeta",
            What::Rename => "cambiar el nombre",
            What::Copy => "copiar",
            What::Move => "mover",
            What::Trash => "llevar a la papelera",
            What::Delete => "borrar",
            What::Restore => "restaurar",
            What::Undo => "deshacer",
        };
        let rest = format!("Seguir con {}", if failure.left == 1 { "el otro".into() } else { format!("los otros {}", thousands(failure.left)) });
        let mut options = vec![("Cerrar", None)];
        if failure.left > 0 {
            options.push((rest.as_str(), Some(pal.accent)));
        } else {
            options[0].1 = Some(pal.accent);
        }
        let mut pressed = None;
        let outside = modal(ui, full, "fallo", vec2(540.0, 200.0), pal, |ui, rect| {
            ui.heading(format!("No se ha podido {verb}"));
            ui.add_space(10.0);
            ui.add(egui::Label::new(RichText::new(failure.path.to_string_lossy()).color(pal.muted)).truncate());
            ui.add_space(4.0);
            let mut why = failure.why.clone();
            if let Some(first) = why.get(..1).map(str::to_uppercase) {
                why.replace_range(..1, &first);
            }
            ui.add(egui::Label::new(format!("{}.", why.trim_end_matches('.'))).wrap());
            pressed = buttons(ui, rect, pal, &options);
        });
        if pressed == Some(1) {
            if let Err(e) = self.jobs.go_on(i) {
                self.notice = Some(e.to_string());
            }
        } else if pressed == Some(0) || outside {
            job.failure = None;
        }
    }

    /// Las tareas en marcha, en su propia franja. Devuelve el sitio que queda.
    pub(super) fn show_jobs(&mut self, ui: &Ui, area: Rect, pal: &Palette) -> Rect {
        let shown = self.jobs.list.iter().filter(|j| j.is_shown()).count() + self.extracting.iter().filter(|e| e.is_shown()).count();
        let (rest, strip) = area.split_top_bottom_at_y(area.bottom() - shown.min(3) as f32 * JOB);
        let mut rows = (0..3).map(|i| (i, Rect::from_min_size(strip.min + vec2(0.0, i as f32 * JOB), vec2(strip.width(), JOB))));
        for (job, (i, rect)) in self.jobs.list.iter_mut().filter(|j| j.is_shown()).zip(&mut rows) {
            match show_job(ui, rect, i, &job.title(), job.fraction(), Some(job.paused), pal) {
                Some(Press::Pause) => job.toggle_pause(),
                Some(Press::Stop) => job.cancel(),
                None => {}
            }
        }
        for (extraction, (i, rect)) in self.extracting.iter().filter(|e| e.is_shown()).zip(&mut rows) {
            if show_job(ui, rect, i, &extraction.title, extraction.fraction(), None, pal).is_some() {
                extraction.cancel();
            }
        }
        rest
    }
}

enum Press {
    Pause,
    Stop,
}

/// Una tarea en marcha. Sin `paused` es que no se puede parar un rato.
fn show_job(ui: &Ui, rect: Rect, i: usize, title: &str, part: f32, paused: Option<bool>, pal: &Palette) -> Option<Press> {
    let (p, mut press) = (ui.painter(), None);
    p.rect_filled(rect, 0.0, pal.card);
    p.hline(rect.x_range(), rect.top(), Stroke::new(1.0, pal.border));
    let id = |what: &str| format!("{what} {i}");
    if let Some(paused) = paused {
        let (icon, tip) = if paused { (look::RESUME, "Seguir") } else { (look::PAUSE, "Pausa") };
        let r = view::icon_button(ui, pos2(rect.right() - 66.0, rect.center().y), icon, &id("pausa"), pal, true);
        press = r.on_hover_text(tip).clicked().then_some(Press::Pause);
    }
    let r = view::icon_button(ui, pos2(rect.right() - 26.0, rect.center().y), look::CLOSE, &id("parar"), pal, true);
    if r.on_hover_text("Parar").clicked() {
        press = Some(Press::Stop);
    }
    if press.is_some() {
        ui.ctx().request_repaint();
    }
    let inner = rect.with_min_x(rect.left() + PAD).with_max_x(rect.right() - 96.0);
    let line = inner.with_max_y(rect.top() + 32.0).with_min_y(rect.top() + 6.0);
    label(p, line.with_min_x(line.right() - 50.0), &format!("{} %", (part * 100.0) as u32), 13.0, pal.muted, Align::Max);
    label(p, line.with_max_x(line.right() - 58.0), title, 13.5, pal.text, Align::Min);
    let bar = Rect::from_min_size(pos2(inner.left(), rect.bottom() - 13.0), vec2(inner.width(), 5.0));
    p.rect_filled(bar, 2.5, pal.hover);
    p.rect_filled(bar.with_max_x(bar.left() + bar.width() * part), 2.5, pal.accent);
    press
}

/// Un nombre para escribir, con su error debajo. La primera vez quedan elegidas
/// las letras que diga `chosen`, o todas.
fn name_field(ui: &mut Ui, width: f32, text: &mut String, ready: &mut bool, error: &mut String, chosen: impl Fn() -> Option<usize>, pal: &Palette) {
    let id = Id::unique("nombre nuevo");
    let edit = egui::TextEdit::singleline(text).id(id).font(FontId::proportional(15.0));
    let r = ui.add_sized([width, 38.0], edit.margin(vec2(10.0, 9.0)));
    if !std::mem::replace(ready, true) {
        r.request_focus();
        let last = chosen().unwrap_or(text.chars().count());
        let range = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(last));
        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(range));
        state.store(ui.ctx(), id);
        ui.ctx().request_repaint();
    }
    if r.changed() {
        error.clear();
    }
    ui.add_space(4.0);
    ui.label(RichText::new(error.as_str()).size(13.0).color(pal.highlight));
}

/// Botones abajo a la derecha; los que llevan color, rellenos. Devuelve el pulsado.
fn buttons(ui: &Ui, rect: Rect, pal: &Palette, options: &[(&str, Option<Color32>)]) -> Option<usize> {
    buttons_as(ui, "opción", rect, pal, options).0
}

/// Devuelve también dónde empiezan.
pub(super) fn buttons_as(ui: &Ui, id: &str, rect: Rect, pal: &Palette, options: &[(&str, Option<Color32>)]) -> (Option<usize>, f32) {
    let (mut right, mut pressed) = (rect.right(), None);
    for (i, (name, fill)) in options.iter().enumerate().rev() {
        let ink = match fill {
            Some(c) if *c == pal.accent => pal.on_accent,
            Some(_) => Color32::WHITE,
            None => pal.text,
        };
        let text = ui.painter().layout_no_wrap(name.to_string(), FontId::proportional(14.5), ink);
        let size = vec2(text.size().x + 32.0, 38.0);
        let at = Rect::from_min_size(pos2(right - size.x, rect.bottom() - size.y), size);
        let r = ui.interact(at, Id::unique((id, i)), Sense::CLICK);
        let color = match fill {
            Some(c) if r.hovered() => c.gamma_multiply(0.85),
            Some(c) => *c,
            None if r.hovered() => pal.hover,
            None => pal.card,
        };
        ui.painter().rect_filled(at, 9.0, color);
        ui.painter().galley(at.center() - text.size() / 2.0, text, ink);
        if r.clicked() {
            pressed = Some(i);
        }
        right = at.left() - 10.0;
    }
    (pressed, right)
}
