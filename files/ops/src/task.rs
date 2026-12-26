use super::{Operation, Trash, Undo};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Replace,
    KeepBoth,
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Prepare,
    Copy,
    Verify,
}

#[derive(Debug)]
pub enum Event {
    /// Índice desde 1 y número de elementos del lote. Los bytes se reinician
    /// en cada fase del elemento. Durante la preparación el total aún es cero.
    Progress {
        path: PathBuf,
        bytes: u64,
        total_bytes: u64,
        phase: Phase,
        index: usize,
        total: usize,
    },
    Conflict {
        from: PathBuf,
        to: PathBuf,
    },
    Completed {
        path: PathBuf,
        undo: Option<Undo>,
    },
    Skipped(PathBuf),
    /// Ruta afectada e índice del elemento en el lote, empezando en 1.
    Error {
        path: PathBuf,
        index: usize,
        error: io::Error,
    },
    Finished {
        cancelled: bool,
    },
}

#[derive(Default)]
struct State {
    paused: bool,
    cancelled: bool,
    waiting: bool,
    reply: Option<(Decision, bool)>,
}

#[derive(Default)]
struct Control {
    state: Mutex<State>,
    wake: Condvar,
}

pub struct Task {
    pub events: Receiver<Event>,
    control: Arc<Control>,
    handle: JoinHandle<()>,
}

impl Task {
    /// Se detiene en el primer error. Los elementos ya completados conservan
    /// sus propios testigos de deshacer.
    pub fn start(trash: Trash, jobs: Vec<Operation>) -> io::Result<Self> {
        Self::spawn(trash, jobs, |_| {})
    }

    pub(crate) fn spawn(
        trash: Trash,
        jobs: Vec<Operation>,
        configure: impl FnOnce(&mut Worker),
    ) -> io::Result<Self> {
        let (tx, events) = mpsc::channel();
        let control = Arc::new(Control::default());
        let mut worker = Worker {
            tx,
            control: control.clone(),
            trash,
            decision: None,
            bytes: 0,
            total_bytes: 0,
            phase: Phase::Prepare,
            last_progress: None,
            index: 0,
            total: jobs.len(),
            #[cfg(test)]
            after_sync: None,
            #[cfg(test)]
            after_step: None,
            #[cfg(test)]
            cross_device: false,
        };
        configure(&mut worker);
        let handle = thread::Builder::new()
            .name("files-ops".into())
            .spawn(move || {
                let mut cancelled = false;
                for op in jobs {
                    worker.index += 1;
                    let path = op.path().to_owned();
                    if let Err(error) = worker.execute(op) {
                        cancelled = error.kind() == io::ErrorKind::Interrupted
                            && worker.control.state.lock().unwrap().cancelled;
                        if !cancelled {
                            let (path, error) = split_error(error, &path);
                            let _ = worker.tx.send(Event::Error {
                                path,
                                index: worker.index,
                                error,
                            });
                        }
                        break;
                    }
                }
                let _ = worker.tx.send(Event::Finished { cancelled });
            })?;
        Ok(Self {
            events,
            control,
            handle,
        })
    }

    pub fn is_finished(&self) -> bool {
        self.handle.is_finished()
    }

    pub fn pause(&self) {
        self.control.state.lock().unwrap().paused = true;
    }

    pub fn resume(&self) {
        self.control.state.lock().unwrap().paused = false;
        self.control.wake.notify_all();
    }

    pub fn cancel(&self) {
        self.control.state.lock().unwrap().cancelled = true;
        self.control.wake.notify_all();
    }

    /// Solo acepta una respuesta al conflicto pendiente de este lote.
    pub fn resolve(&self, choice: Decision, apply_all: bool) -> bool {
        let mut state = self.control.state.lock().unwrap();
        if !state.waiting || state.reply.is_some() || state.cancelled {
            return false;
        }
        state.reply = Some((choice, apply_all));
        self.control.wake.notify_all();
        true
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(crate) struct Worker {
    tx: Sender<Event>,
    control: Arc<Control>,
    pub(crate) trash: Trash,
    decision: Option<Decision>,
    bytes: u64,
    total_bytes: u64,
    phase: Phase,
    last_progress: Option<Instant>,
    index: usize,
    total: usize,
    #[cfg(test)]
    pub(crate) after_sync: Option<Box<dyn FnMut() -> io::Result<()> + Send>>,
    #[cfg(test)]
    pub(crate) after_step: Option<Box<dyn FnOnce() -> io::Result<()> + Send>>,
    #[cfg(test)]
    pub(crate) cross_device: bool,
}

impl Worker {
    pub(crate) fn check(&self) -> io::Result<()> {
        let state = self.control.state.lock().unwrap();
        let state = self
            .control
            .wake
            .wait_while(state, |s| s.paused && !s.cancelled)
            .unwrap();
        if state.cancelled {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(())
    }

    pub(crate) fn conflict(&mut self, from: &Path, to: &Path) -> io::Result<Decision> {
        if let Some(choice) = self.decision {
            return Ok(choice);
        }
        let mut state = self.control.state.lock().unwrap();
        state.waiting = true;
        self.send(Event::Conflict {
            from: from.into(),
            to: to.into(),
        })?;
        let mut state = self
            .control
            .wake
            .wait_while(state, |s| !s.cancelled && (s.reply.is_none() || s.paused))
            .unwrap();
        state.waiting = false;
        if state.cancelled {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let (choice, all) = state.reply.take().unwrap();
        if all {
            self.decision = Some(choice);
        }
        Ok(choice)
    }

    fn send(&self, event: Event) -> io::Result<()> {
        self.tx
            .send(event)
            .map_err(|_| io::ErrorKind::Interrupted.into())
    }

    pub(crate) fn begin(&mut self, path: &Path, phase: Phase, total_bytes: u64) -> io::Result<()> {
        self.phase = phase;
        self.total_bytes = total_bytes;
        self.bytes = 0;
        self.last_progress = None;
        self.progress(path, 0)
    }

    pub(crate) fn progress(&mut self, path: &Path, count: u64) -> io::Result<()> {
        self.bytes += count;
        // Evitar que una copia rápida inunde la cola de la ventana.
        if self.bytes != self.total_bytes
            && self
                .last_progress
                .is_some_and(|t| t.elapsed() < Duration::from_millis(50))
        {
            return Ok(());
        }
        self.last_progress = (count > 0).then(Instant::now);
        self.send(Event::Progress {
            path: path.into(),
            bytes: self.bytes,
            total_bytes: self.total_bytes,
            phase: self.phase,
            index: self.index,
            total: self.total,
        })
    }

    pub(crate) fn completed(&self, path: PathBuf, undo: Option<Undo>) -> io::Result<()> {
        self.send(Event::Completed { path, undo })
    }

    pub(crate) fn skipped(&self, path: PathBuf) -> io::Result<()> {
        self.send(Event::Skipped(path))
    }
}

// Conservar el error original (incluido errno) y la ruta más específica.
#[derive(Debug)]
struct Located(PathBuf, io::Error);

impl std::fmt::Display for Located {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.1.fmt(f)
    }
}
impl std::error::Error for Located {}

pub(crate) trait At<T> {
    fn at(self, path: &Path) -> io::Result<T>;
}

impl<T, E: Into<io::Error>> At<T> for Result<T, E> {
    fn at(self, path: &Path) -> io::Result<T> {
        self.map_err(|e| {
            let e = e.into();
            if e.get_ref().is_some_and(|inner| inner.is::<Located>()) {
                e
            } else {
                located(path.to_owned(), e)
            }
        })
    }
}

pub(crate) fn located(path: PathBuf, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), Located(path, error))
}

pub(crate) fn split_error(error: io::Error, fallback: &Path) -> (PathBuf, io::Error) {
    match error.downcast::<Located>() {
        Ok(Located(path, e)) => (path, e),
        Err(e) => (fallback.to_owned(), e),
    }
}
