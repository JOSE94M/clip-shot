#![forbid(unsafe_code)]

//! Operaciones locales para Linux. Cada lote se ejecuta en su propio hilo.
//! La ventana conserva la tarea, lee `events` y responde a cada conflicto.
//! Antes de cerrar puede consultar `is_finished`. Soltar la tarea pide cancelar.
//! La cancelación no revierte elementos ya completados. Una vez publicado
//! el destino, se termina la retirada verificada del original antes de parar.
//!
//! Para integrar la ventana, crear un lote mediante [Task::start] con una
//! [Trash] configurada. Leer [Task::events] con `try_recv` desde la ventana.
//! Ante [Event::Conflict], llamar a [Task::resolve]. Guardar los testigos de
//! [Event::Completed] y enviarlos en orden inverso como [Operation::Undo].
//! Deshacer una copia la lleva a la papelera, incluso si ya no existe el origen.

mod copy;
mod delete;
mod snapshot;
mod task;
#[cfg(test)]
mod tests;
mod trash;

use rustix::fs::{CWD, RenameFlags, renameat_with};
use snapshot::{Identity, Snapshot, Stamp, Witness};
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::ffi::OsStrExt,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use task::{At, Worker};
pub use task::{Decision, Event, Phase, Task};
use trash::Receipt;
pub use trash::Trash;

/// Las rutas de destino incluyen el nombre final. Rename y CreateDir nunca
/// sustituyen nada. Restore recibe la ruta al archivo .trashinfo.
#[derive(Debug, Clone)]
pub enum Operation {
    CreateDir(PathBuf),
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    Copy {
        from: PathBuf,
        to: PathBuf,
    },
    Move {
        from: PathBuf,
        to: PathBuf,
    },
    Trash(PathBuf),
    /// Definitivo. La ventana debe confirmar antes de enviarlo. La cancelación
    /// detiene el recorrido sin recuperar los elementos ya borrados.
    Delete(PathBuf),
    Restore(PathBuf),
    Undo(Undo),
}

impl Operation {
    fn path(&self) -> &Path {
        match self {
            Self::CreateDir(p) | Self::Delete(p) | Self::Trash(p) | Self::Restore(p) => p,
            Self::Rename { from, .. } | Self::Move { from, .. } | Self::Copy { from, .. } => from,
            Self::Undo(undo) => &undo.0.path,
        }
    }
}

/// Testigo opaco por elemento completado. Se puede conservar para reintentar
/// si el destino está ocupado. Nunca se deshace sobre un objeto distinto.
#[derive(Debug, Clone)]
pub struct Undo(Box<Record>);

#[derive(Debug, Clone)]
struct Record {
    path: PathBuf,
    state: Witness,
    reverse: Reverse,
    replaced: Option<Receipt>,
}

#[derive(Debug, Clone)]
enum Reverse {
    Relocate(PathBuf),
    SendToTrash,
    Restore(Receipt),
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).at(to)
}

fn parent(path: &Path) -> io::Result<&Path> {
    path.parent()
        .ok_or_else(|| io::Error::other("Falta la carpeta contenedora"))
}

// Resolver el padre, pero nunca el enlace que se está manipulando.
fn absolute(path: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("Nombre no válido"))?;
    let dir = parent(path)?;
    Ok(if dir.as_os_str().is_empty() {
        std::env::current_dir()?
    } else {
        dir.canonicalize().at(path)?
    }
    .join(name))
}

fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).at(path),
    }
}

fn alternative(path: &Path, is_dir: bool) -> io::Result<PathBuf> {
    let full = path.file_name().unwrap().as_bytes();
    let mut cut = full.len();
    if !is_dir && let Some(ext) = path.extension() {
        let stem = path.file_stem().unwrap().as_bytes();
        cut = stem.len();
        if stem.len() > 4
            && stem[cut - 4..].eq_ignore_ascii_case(b".tar")
            && ["gz", "bz2", "xz", "zst", "lz", "lzma", "lz4", "br", "z"]
                .iter()
                .any(|suffix| ext.as_bytes().eq_ignore_ascii_case(suffix.as_bytes()))
        {
            cut -= 4;
        }
    }
    for number in 2u64.. {
        let mut name = OsString::from(OsStr::from_bytes(&full[..cut]));
        name.push(format!(" ({number})"));
        name.push(OsStr::from_bytes(&full[cut..]));
        let candidate = path.with_file_name(name);
        if !exists(&candidate)? {
            return Ok(candidate);
        }
    }
    unreachable!()
}

fn separate(from: &Path, to: &Path) -> io::Result<()> {
    if to.starts_with(from) || from.starts_with(to) {
        return Err(io::Error::other("El origen y el destino se solapan"));
    }
    let source = fs::symlink_metadata(from)?;
    if source.is_dir() {
        for ancestor in parent(to)?.ancestors() {
            let m = fs::metadata(ancestor).at(ancestor)?;
            if (source.dev(), source.ino()) == (m.dev(), m.ino()) {
                return Err(io::Error::other("La carpeta contiene el destino"));
            }
        }
    }
    Ok(())
}

impl Worker {
    fn execute(&mut self, op: Operation) -> io::Result<()> {
        self.check()?;
        let (path, state, reverse) = match op {
            Operation::Delete(path) => {
                self.delete(&path)?;
                return self.completed(path, None);
            }
            Operation::CreateDir(path) => {
                let path = absolute(&path)?;
                fs::create_dir(&path)?;
                let state = Snapshot::read(&path, || Ok(()))?;
                (path, Witness::Tree(state), Reverse::SendToTrash)
            }
            Operation::Rename { from, to } => {
                let (from, to) = (absolute(&from)?, absolute(&to)?);
                separate(&from, &to)?;
                let identity = Identity::capture(&from, &Stamp::read(&from)?)?;
                rename(&from, &to)?;
                identity.verify(&to)?;
                (to, Witness::Root(identity), Reverse::Relocate(from))
            }
            Operation::Copy { from, to } => return self.transfer(from, to, false),
            Operation::Move { from, to } => return self.transfer(from, to, true),
            Operation::Trash(path) => {
                let path = absolute(&path)?;
                let receipt = self.trash.send(&path, &Stamp::read(&path)?)?;
                (
                    receipt.file.clone(),
                    Witness::Root(receipt.state.clone()),
                    Reverse::Restore(receipt),
                )
            }
            Operation::Restore(info) => {
                let receipt = self.trash.receipt(&info)?;
                self.check()?;
                receipt.restore()?;
                (
                    receipt.original,
                    Witness::Root(receipt.state),
                    Reverse::SendToTrash,
                )
            }
            Operation::Undo(undo) => {
                let path = self.undo(*undo.0)?;
                return self.completed(path, None);
            }
        };
        self.completed(
            path.clone(),
            Some(Undo(Box::new(Record {
                path,
                state,
                reverse,
                replaced: None,
            }))),
        )
    }

    fn snapshot(&self, path: &Path) -> io::Result<Snapshot> {
        Snapshot::read(path, || self.check())
    }

    fn transfer(&mut self, from: PathBuf, to: PathBuf, moving: bool) -> io::Result<()> {
        let (from, mut to) = (absolute(&from)?, absolute(&to)?);
        if from != to {
            separate(&from, &to)?;
        }
        let source = Stamp::read(&from)?;
        let mut previous = None;
        if exists(&to)? {
            let before = Stamp::read(&to)?;
            match self.conflict(&from, &to)? {
                Decision::Skip => return self.skipped(to),
                Decision::KeepBoth => to = alternative(&to, fs::symlink_metadata(&from)?.is_dir())?,
                Decision::Replace if from == to => {
                    return Err(io::Error::other("No se puede sustituir el propio origen"));
                }
                Decision::Replace => previous = Some(before),
            }
        }
        separate(&from, &to)?;
        let (state, replaced) = self.publish(&from, &to, source, moving, previous)?;
        let reverse = if moving {
            Reverse::Relocate(from)
        } else {
            Reverse::SendToTrash
        };
        self.completed(
            to.clone(),
            Some(Undo(Box::new(Record {
                path: to,
                state,
                reverse,
                replaced,
            }))),
        )
    }

    fn undo(&mut self, record: Record) -> io::Result<PathBuf> {
        let Record {
            path,
            state,
            reverse,
            replaced,
        } = record;
        match state {
            Witness::Tree(tree) => tree.verify(&path, || self.check())?,
            Witness::Root(root) => root.verify(&path)?,
        }
        let current = Stamp::read(&path)?;
        if let Some(old) = &replaced {
            old.verify()?;
        }
        let result = match reverse {
            Reverse::Relocate(original) => {
                if absolute(&original)? != original {
                    return Err(snapshot::changed());
                }
                separate(&path, &original)?;
                if exists(&original)? {
                    return Err(io::Error::from(io::ErrorKind::AlreadyExists)).at(&original);
                }
                self.publish(&path, &original, current, true, None)?;
                original
            }
            Reverse::SendToTrash => self.trash.send(&path, &current)?.file,
            Reverse::Restore(receipt) => {
                receipt.restore()?;
                receipt.original
            }
        };
        if let Some(old) = replaced {
            old.restore()?;
        }
        Ok(result)
    }
}
