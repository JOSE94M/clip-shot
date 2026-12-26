//! Borrado definitivo por nombres relativos al descriptor del padre.
//! No seguir enlaces ni atravesar montajes, incluidos los montajes enlazados.

use super::{Worker, parent, snapshot::changed, task::At};
use rustix::fs::{
    AtFlags, CWD, Dir, FileType, Mode, OFlags, ResolveFlags, fstat, openat2, statat, unlinkat,
};
use std::{
    ffi::OsStr,
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

impl Worker {
    pub(crate) fn delete(&mut self, path: &Path) -> io::Result<()> {
        let invalid = || io::Error::other("Falta un nombre válido para borrar");
        let name = path.file_name().ok_or_else(invalid)?;
        // Path normaliza los puntos finales. Nunca interpretar «carpeta/.»
        // como una petición de borrar «carpeta».
        if path
            .as_os_str()
            .as_bytes()
            .rsplit(|b| *b == b'/')
            .find(|s| !s.is_empty())
            != Some(name.as_bytes())
        {
            return Err(invalid());
        }
        let base = parent(path)?;
        let base = if base.as_os_str().is_empty() {
            Path::new(".")
        } else {
            base
        };
        let dir_flags = OFlags::PATH | OFlags::CLOEXEC | OFlags::DIRECTORY;
        let anchor = openat2(
            CWD,
            base,
            dir_flags,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )
        .at(path)?;
        let resolve = ResolveFlags::NO_XDEV | ResolveFlags::NO_SYMLINKS | ResolveFlags::BENEATH;

        // Comprobar el árbol completo antes del primer borrado. O_PATH y
        // NOFOLLOW permiten identificar un enlace sin abrir su destino.
        let mut pending = vec![PathBuf::from(name)];
        let mut plan = Vec::new();
        while let Some(rel) = pending.pop() {
            self.check()?;
            let entry = base.join(&rel);
            let fd = openat2(
                &anchor,
                &rel,
                OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::empty(),
                resolve,
            )
            .at(&entry)?;
            let meta = fstat(&fd).at(&entry)?;
            let dir = FileType::from_raw_mode(meta.st_mode) == FileType::Directory;
            if dir {
                let reader = openat2(
                    &fd,
                    ".",
                    OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY,
                    Mode::empty(),
                    resolve,
                )
                .at(&entry)?;
                for item in Dir::new(reader).at(&entry)? {
                    self.check()?;
                    let item = item.at(&entry)?;
                    let bytes = item.file_name().to_bytes();
                    if !matches!(bytes, b"." | b"..") {
                        pending.push(rel.join(OsStr::from_bytes(bytes)));
                    }
                }
            }
            plan.push((rel, meta.st_dev, meta.st_ino, dir));
        }

        // Reabrir cada padre desde el descriptor inicial. Si cambia un
        // componente o se añade un montaje, detenerse sin atravesarlo.
        for (rel, dev, ino, dir) in plan.into_iter().rev() {
            self.check()?;
            let entry = base.join(&rel);
            let folder = parent(&rel)?;
            let folder = if folder.as_os_str().is_empty() {
                Path::new(".")
            } else {
                folder
            };
            let fd = openat2(&anchor, folder, dir_flags, Mode::empty(), resolve).at(&entry)?;
            let leaf = rel.file_name().ok_or_else(invalid)?;
            let meta = statat(&fd, leaf, AtFlags::SYMLINK_NOFOLLOW).at(&entry)?;
            if (meta.st_dev, meta.st_ino) != (dev, ino) {
                return Err(changed()).at(&entry);
            }
            let flags = if dir {
                AtFlags::REMOVEDIR
            } else {
                AtFlags::empty()
            };
            unlinkat(&fd, leaf, flags).at(&entry)?;
            #[cfg(test)]
            if let Some(hook) = self.after_step.take() {
                hook()?;
            }
        }
        Ok(())
    }
}
