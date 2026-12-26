//! Las operaciones en marcha y lo que se puede deshacer. Copiar, mover y
//! borrar lo hace `files-ops` en otro hilo; aquí solo se le escucha.

use crate::{net, places, view};
use files_ops::{Decision, Event, Operation, Phase, Task, Trash, Undo};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::TryRecvError,
    },
    time::{Duration, Instant},
};

/// Cada tarea se deshace entera. Se recuerdan pocas: cada elemento movido o en
/// la papelera deja un descriptor abierto.
const PAST: usize = 20;
const PAST_ITEMS: usize = 20_000;
/// Lo que dura menos no se anuncia: solo parpadearía.
const BRIEF: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
    Create,
    Rename,
    Copy,
    Move,
    Trash,
    Delete,
    Restore,
    Undo,
}

pub struct Failure {
    pub path: PathBuf,
    pub why: String,
    /// Cuántos quedan después del que ha fallado.
    pub left: usize,
    at: usize,
}

pub struct Job {
    pub what: What,
    task: Task,
    /// Todo lo pedido, y por dónde empezó la tarea actual si hubo un fallo.
    steps: Vec<Operation>,
    from: usize,
    answer: Option<Decision>,
    undo: Vec<(PathBuf, Undo)>,
    /// Se ha sustituido algo: el testigo deja abierto lo anterior.
    replaced: bool,
    pub made: Vec<PathBuf>,
    pub skipped: usize,
    /// Ruta, elemento por el que va, parte copiada de él y fase.
    progress: Option<(PathBuf, usize, f32, Phase)>,
    pub paused: bool,
    pub conflict: Option<(PathBuf, PathBuf)>,
    pub failure: Option<Failure>,
    finished: bool,
    pub cancelled: bool,
    started: Instant,
}

impl Job {
    /// Sigue trabajando, en pausa o esperando una respuesta.
    pub fn is_running(&self) -> bool {
        !self.finished || !self.task.is_finished()
    }

    pub fn is_shown(&self) -> bool {
        self.is_running() && self.started.elapsed() > BRIEF
    }

    /// Terminó antes de que diera tiempo a ponerse con otra cosa.
    pub fn is_recent(&self) -> bool {
        self.started.elapsed() < Duration::from_secs(5)
    }

    /// Lee o escribe algo de `disk`.
    pub fn touches(&self, disk: &Path) -> bool {
        self.steps.iter().any(|step| match step {
            Operation::Rename { from, to } | Operation::Copy { from, to } | Operation::Move { from, to } => {
                from.starts_with(disk) || to.starts_with(disk)
            }
            Operation::CreateDir(p) | Operation::Trash(p) | Operation::Delete(p) | Operation::Restore(p) => p.starts_with(disk),
            // No dice de dónde: por si acaso.
            Operation::Undo(_) => true,
        })
    }

    /// Lo que tiene entre manos es de red: puede no acabar nunca.
    pub fn is_remote(&self) -> bool {
        self.steps.iter().any(|step| match step {
            Operation::Rename { from, to } | Operation::Copy { from, to } | Operation::Move { from, to } => {
                net::is_remote(from) || net::is_remote(to)
            }
            Operation::CreateDir(p) | Operation::Trash(p) | Operation::Delete(p) | Operation::Restore(p) => net::is_remote(p),
            Operation::Undo(_) => false,
        })
    }

    pub fn total(&self) -> usize {
        self.steps.len()
    }

    /// De 0 a 1, contando elementos y, dentro del actual, lo copiado.
    pub fn fraction(&self) -> f32 {
        let done = (self.made.len() + self.skipped) as f32;
        let now = self.progress.as_ref().map_or(done, |(_, index, part, _)| (*index as f32 - 1.0 + part).max(done));
        (now / self.total().max(1) as f32).clamp(0.0, 1.0)
    }

    pub fn title(&self) -> String {
        let doing = match (self.what, &self.progress) {
            _ if self.paused => "En pausa",
            (What::Copy | What::Move, Some((.., Phase::Verify))) => "Comprobando",
            (What::Copy | What::Move, Some((.., Phase::Prepare)) | None) => "Preparando",
            (What::Copy, _) => "Copiando",
            (What::Move, _) => "Moviendo",
            (What::Trash, _) => "Llevando a la papelera",
            (What::Delete, _) => "Borrando",
            (What::Restore, _) => "Restaurando",
            (What::Undo, _) => "Deshaciendo",
            (What::Create | What::Rename, _) => "Guardando",
        };
        let index = self.progress.as_ref().map_or(self.made.len() + 1, |p| p.1).min(self.total());
        let name = self.progress.as_ref().and_then(|p| p.0.file_name()).map(|n| format!(" «{}»", n.to_string_lossy()));
        // Al borrar de la papelera se cuentan también sus fichas.
        let many = if self.total() > 1 && self.what != What::Delete { format!(" · {index} de {}", self.total()) } else { String::new() };
        format!("{doing}{}{many}", name.unwrap_or_default())
    }

    pub fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        if self.paused { self.task.pause() } else { self.task.resume() }
    }

    pub fn cancel(&mut self) {
        self.conflict = None;
        self.paused = false;
        self.task.cancel();
    }

    pub fn resolve(&mut self, choice: Decision, all: bool) {
        if self.task.resolve(choice, all) {
            self.conflict = None;
            self.replaced |= choice == Decision::Replace;
            if all {
                self.answer = Some(choice);
            }
        }
    }

    fn listen(&mut self) {
        loop {
            match self.task.events.try_recv() {
                Ok(Event::Progress { path, bytes, total_bytes, phase, index, .. }) => {
                    let copied = if total_bytes == 0 { 0.0 } else { bytes as f32 / total_bytes as f32 };
                    let part = match phase {
                        Phase::Prepare => 0.0,
                        Phase::Copy => copied * 0.9,
                        Phase::Verify => 0.9,
                    };
                    self.progress = Some((path, self.from + index, part, phase));
                }
                // Pegar donde ya estaba es pedir otro igual.
                Ok(Event::Conflict { from, to }) if from == to && self.what == What::Copy => {
                    self.task.resolve(Decision::KeepBoth, false);
                }
                Ok(Event::Conflict { from, to }) => {
                    self.conflict = Some((from, to));
                    // Lo dicho «para todos» vale también después de un fallo.
                    if let Some(choice) = self.answer {
                        self.resolve(choice, true);
                    }
                }
                Ok(Event::Completed { path, undo }) => {
                    self.undo.extend(undo.map(|u| (path.clone(), u)));
                    self.made.push(path);
                }
                Ok(Event::Skipped(_)) => self.skipped += 1,
                Ok(Event::Error { path, index, error }) => {
                    let at = self.from + index;
                    self.failure = Some(Failure { path, why: explain(&error, self.what), left: self.total() - at, at });
                }
                Ok(Event::Finished { cancelled }) => (self.finished, self.cancelled) = (true, cancelled),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    if !self.finished {
                        self.finished = true;
                        let (path, why) = (PathBuf::new(), "se ha interrumpido sin explicación".into());
                        self.failure = Some(Failure { path, why, left: 0, at: self.total() });
                    }
                    return;
                }
            }
        }
    }
}

pub struct Jobs {
    pub list: Vec<Job>,
    past: Vec<Vec<(PathBuf, Undo)>>,
    /// La papelera personal.
    pub trash: PathBuf,
}

impl Jobs {
    pub fn new(trash: PathBuf) -> Self {
        Self { list: vec![], past: vec![], trash }
    }

    fn engine(&self) -> Trash {
        // La personal es para todo lo que comparte disco con ella.
        let disks = places::disks().into_iter().filter(|d| !self.trash.starts_with(d));
        disks.fold(Trash::new(&self.trash), Trash::with_volume)
    }

    pub fn start(&mut self, what: What, steps: Vec<Operation>) -> io::Result<()> {
        if steps.is_empty() {
            return Ok(());
        }
        let task = Task::start(self.engine(), steps.clone())?;
        self.list.push(Job {
            what,
            task,
            steps,
            from: 0,
            answer: None,
            undo: vec![],
            replaced: false,
            made: vec![],
            skipped: 0,
            progress: None,
            paused: false,
            conflict: None,
            failure: None,
            finished: false,
            cancelled: false,
            started: Instant::now(),
        });
        Ok(())
    }

    /// Deshace la última tarea. Devuelve si había algo.
    pub fn undo(&mut self) -> io::Result<bool> {
        let Some(last) = self.past.pop() else { return Ok(false) };
        let steps = last.into_iter().rev().map(|(_, undo)| Operation::Undo(undo)).collect();
        self.start(What::Undo, steps).map(|_| true)
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    /// Sigue con lo que quedaba después del elemento que ha fallado.
    pub fn go_on(&mut self, i: usize) -> io::Result<()> {
        let trash = self.engine();
        let job = &mut self.list[i];
        let Some(failure) = job.failure.take() else { return Ok(()) };
        job.task = Task::start(trash, job.steps[failure.at..].to_vec())?;
        (job.from, job.finished, job.progress) = (failure.at, false, None);
        Ok(())
    }

    /// Recoge lo que cuentan las tareas y devuelve las que ya no tienen nada
    /// pendiente. Las que han fallado esperan a que se diga qué hacer.
    pub fn listen(&mut self) -> Vec<Job> {
        self.list.iter_mut().for_each(Job::listen);
        let done: Vec<_> = self.list.extract_if(.., |j| !j.is_running() && j.failure.is_none()).collect();
        for job in &done {
            self.remember(job);
        }
        done
    }

    fn remember(&mut self, job: &Job) {
        // Mover y tirar dejan abierto cada elemento, y con algo abierto un USB
        // no se puede expulsar. Lo copiado no deja nada.
        let disks = places::disks();
        let light = matches!(job.what, What::Copy | What::Create) && !job.replaced;
        let keep = |path: &Path| light || !disks.iter().any(|d| path.starts_with(d));
        let undo: Vec<_> = job.undo.iter().filter(|(path, _)| keep(path)).cloned().collect();
        // Deshacer a medias sería peor que no poder.
        if !undo.is_empty() && undo.len() == job.undo.len() {
            self.past.push(undo);
        }
        self.forget_missing();
        let mut items = 0;
        let fits = self.past.iter().rev().take(PAST).take_while(|p| {
            items += p.len();
            items <= PAST_ITEMS
        });
        let extra = self.past.len() - fits.count();
        self.past.drain(..extra);
    }

    /// Olvida lo que ya no está. Mientras se recuerde, el disco no recupera el
    /// sitio de lo que se haya borrado de la papelera.
    pub fn forget_missing(&mut self) {
        self.past.iter_mut().for_each(|p| p.retain(|(path, _)| net::ask(path, |p| fs::symlink_metadata(p).is_ok()).unwrap_or(true)));
        self.past.retain(|p| !p.is_empty());
    }

    pub fn running(&self) -> impl Iterator<Item = &Job> {
        self.list.iter().filter(|j| j.is_running())
    }

    /// Hay que volver a preguntar enseguida: no avisan por su cuenta.
    pub fn is_moving(&self) -> bool {
        self.running().any(|j| !j.paused && j.conflict.is_none())
    }

    /// Para todo y espera a que recojan lo que tenían a medias.
    pub fn stop(&mut self) {
        self.list.iter_mut().for_each(Job::cancel);
        let limit = Instant::now() + Duration::from_secs(30);
        while self.list.iter().any(|j| !j.task.is_finished()) && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Si algo está en una papelera: la ficha con la que se restaura, o `None`
    /// en ella si está dentro de una carpeta que se tiró entera.
    pub fn trashed(&self, path: &Path) -> Option<Option<PathBuf>> {
        let named = |p: &Path, start: &str| p.file_name().is_some_and(|n| n.as_encoded_bytes().starts_with(start.as_bytes()));
        let is_trash = |root: &Path| {
            root == self.trash || named(root, ".Trash-") || root.parent().is_some_and(|up| up.file_name().is_some_and(|n| n == ".Trash"))
        };
        let files = path.ancestors().find(|p| p.file_name().is_some_and(|n| n == "files") && p.parent().is_some_and(is_trash))?;
        let direct = path.parent() == Some(files);
        Some(direct.then(|| {
            let mut name = path.file_name().unwrap_or_default().to_os_string();
            name.push(".trashinfo");
            files.with_file_name("info").join(name)
        }))
    }
}

pub fn explain(e: &io::Error, what: What) -> String {
    use io::ErrorKind as K;
    match e.kind() {
        K::PermissionDenied => "no tienes permiso".into(),
        K::NotFound => "ya no existe".into(),
        K::AlreadyExists => "ya hay otra cosa con ese nombre en su sitio".into(),
        K::StorageFull | K::QuotaExceeded => "no queda sitio en el disco".into(),
        K::ReadOnlyFilesystem => "el disco es de solo lectura".into(),
        K::FileTooLarge => "es demasiado grande para ese disco".into(),
        K::InvalidFilename => "el nombre es demasiado largo para ese disco".into(),
        K::CrossesDevices if what == What::Trash => {
            "su disco no tiene papelera. Con Mayús+Supr se borra para siempre".into()
        }
        _ => {
            let text = e.to_string();
            let mut letters = text.chars();
            letters.next().map_or(text.clone(), |c| c.to_lowercase().chain(letters).collect())
        }
    }
}

/// «1 elemento» o «3 elementos».
pub fn items(n: usize) -> String {
    if n == 1 { "1 elemento".into() } else { format!("{} elementos", view::thousands(n)) }
}

/// Cuánto hay dentro de unas rutas, sin seguir enlaces.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Amount {
    pub files: usize,
    pub folders: usize,
    pub bytes: u64,
}

pub fn count(paths: Vec<PathBuf>, cancel: &AtomicBool) -> Amount {
    let (mut out, mut pending) = (Amount::default(), paths);
    while let Some(path) = pending.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if meta.is_dir() {
            out.folders += 1;
            pending.extend(fs::read_dir(&path).into_iter().flatten().flatten().map(|e| e.path()));
        } else {
            out.files += 1;
            out.bytes += meta.len();
        }
    }
    out
}

/// Al soltarla, se deja de contar.
#[derive(Default)]
pub struct Stop(pub Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub const LISTS: [&str; 2] = ["x-special/gnome-copied-files", "text/uri-list"];

/// Los formatos con los que otros gestores entienden unos archivos copiados.
pub fn to_clipboard(paths: &[PathBuf], cut: bool) -> Vec<ui_kit::Format> {
    let uris: Vec<_> = paths.iter().map(|p| crate::thumbs::uri(p)).collect();
    let text = paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("\n");
    let gnome = format!("{}\n{}", if cut { "cut" } else { "copy" }, uris.join("\n"));
    let list = uris.iter().map(|u| format!("{u}\r\n")).collect::<String>();
    vec![
        (LISTS[0].into(), gnome.into()),
        (LISTS[1].into(), list.into()),
        ("application/x-kde-cutselection".into(), if cut { "1" } else { "0" }.into()),
        ("text/plain;charset=utf-8".into(), text.clone().into()),
        ("text/plain".into(), text.into()),
    ]
}

/// Lo mismo al arrastrarlos: aquí mover o copiar se acuerda al soltar.
pub fn to_drag(paths: &[PathBuf]) -> Vec<ui_kit::Format> {
    let mut formats = to_clipboard(paths, false);
    formats.retain(|(mime, _)| mime == LISTS[1] || mime.starts_with("text/plain"));
    formats
}

/// Los archivos copiados y si hay que quitarlos de donde estaban.
pub fn from_clipboard((mime, bytes): &ui_kit::Format) -> (Vec<PathBuf>, bool) {
    let text = String::from_utf8_lossy(bytes);
    let cut = mime == LISTS[0] && text.lines().next() == Some("cut");
    (text.lines().filter_map(|l| places::from_uri(l.trim())).collect(), cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_portapapeles_va_y_vuelve() {
        let paths = ["/a/uno dos.txt", "/a/ñ%20#.jpg"].map(PathBuf::from).to_vec();
        for cut in [true, false] {
            let formats = to_clipboard(&paths, cut);
            assert_eq!(from_clipboard(&formats[0]), (paths.clone(), cut));
            assert_eq!(from_clipboard(&formats[1]), (paths.clone(), false));
        }
        let other = |text: &str| from_clipboard(&(LISTS[1].into(), text.into())).0;
        assert_eq!(other("# nota\r\nfile:///x\r\nhttps://y/z\r\n"), [PathBuf::from("/x")]);
    }

    #[test]
    fn sabe_que_es_una_papelera() {
        let jobs = Jobs::new("/casa/Trash".into());
        let info = |p: &str| jobs.trashed(Path::new(p));
        assert_eq!(info("/casa/Trash/files/a"), Some(Some("/casa/Trash/info/a.trashinfo".into())));
        assert_eq!(info("/casa/Trash/files/a/b"), Some(None));
        assert_eq!(info("/usb/.Trash-1000/files/a"), Some(Some("/usb/.Trash-1000/info/a.trashinfo".into())));
        assert_eq!(info("/usb/.Trash/1000/files/a"), Some(Some("/usb/.Trash/1000/info/a.trashinfo".into())));
        assert_eq!((info("/casa/files/a"), info("/casa/Trash/files")), (None, Some(None)));
    }

    #[test]
    fn cuenta_sin_seguir_enlaces() {
        let dir = crate::test_dir("contar");
        fs::create_dir(dir.join("a")).unwrap();
        fs::write(dir.join("a/x"), "12345").unwrap();
        std::os::unix::fs::symlink("/usr", dir.join("a/enlace")).unwrap();
        let amount = count(vec![dir.clone()], &AtomicBool::new(false));
        assert_eq!((amount.files, amount.folders), (2, 2));
        fs::remove_dir_all(dir).unwrap();
    }
}
