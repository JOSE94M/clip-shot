use super::{
    Phase, Worker, parent, rename,
    snapshot::{Identity, Snapshot, Stamp, Witness, changed, child},
    task::{At, located, split_error},
    trash::Receipt,
};
use rustix::fs::{Access, AtFlags, CWD, OFlags, Timestamps, accessat, utimensat};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
};
use tempfile::{Builder, TempDir};

fn staging(parent: &Path) -> io::Result<TempDir> {
    Builder::new()
        .prefix(".clip-shot-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
}

fn dates(path: &Path, meta: &Metadata) -> io::Result<()> {
    let times = Timestamps {
        last_access: rustix::fs::Timespec {
            tv_sec: meta.atime(),
            tv_nsec: meta.atime_nsec(),
        },
        last_modification: rustix::fs::Timespec {
            tv_sec: meta.mtime(),
            tv_nsec: meta.mtime_nsec(),
        },
    };
    Ok(utimensat(CWD, path, &times, AtFlags::SYMLINK_NOFOLLOW)?)
}

fn preserve(file: &File, path: &Path, meta: &Metadata) -> io::Result<()> {
    // No propagar setuid ni setgid a un archivo con otro propietario.
    file.set_permissions(fs::Permissions::from_mode(meta.mode() & 0o1777))?;
    dates(path, meta)
}

fn input(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)
}

impl Worker {
    fn copy_file(&mut self, from: &Path, to: &Path, meta: &Metadata) -> io::Result<()> {
        let mut source = input(from).at(from)?;
        let stamp = Stamp::new(meta);
        stamp.check(&source.metadata().at(from)?).at(from)?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(to)
            .at(to)?;
        let mut buf = vec![0; stamp.size.min(256 * 1024) as usize];
        let mut remaining = stamp.size;
        while remaining != 0 {
            self.check()?;
            let n = remaining.min(buf.len() as u64) as usize;
            source.read_exact(&mut buf[..n]).at(from)?;
            output.write_all(&buf[..n]).at(to)?;
            remaining -= n as u64;
            #[cfg(test)]
            if let Some(hook) = self.after_step.take() {
                hook().at(to)?;
            }
            self.progress(from, n as u64)?;
        }
        stamp.check(&source.metadata().at(from)?).at(from)?;
        preserve(&output, to, meta).at(to)
    }

    fn copy_tree(&mut self, from: &Path, to: &Path, source: &Snapshot) -> io::Result<()> {
        let mut links = HashMap::<_, PathBuf>::new();
        let mut directories = Vec::new();
        for (relative, stamp) in &source.0 {
            self.check()?;
            let src = child(from, relative);
            let dst = child(to, relative);
            let meta = fs::symlink_metadata(&src).at(&src)?;
            stamp.check(&meta).at(&src)?;
            if meta.is_dir() {
                fs::create_dir(&dst).at(&dst)?;
                directories.push((dst, meta));
            } else if meta.is_symlink() {
                symlink(fs::read_link(&src).at(&src)?, &dst).at(&dst)?;
                dates(&dst, &meta).at(&dst)?;
            } else if meta.is_file() {
                if let Some(other) = links.get(&stamp.id) {
                    fs::hard_link(other, &dst).at(&dst)?;
                    self.progress(&src, stamp.size)?;
                } else {
                    self.copy_file(&src, &dst, &meta)?;
                    if meta.nlink() > 1 {
                        links.insert(stamp.id, dst);
                    }
                }
            } else {
                return Err(io::Error::other(
                    "No se copian dispositivos, tuberías ni sockets",
                ))
                .at(&src);
            }
        }
        // Crear hijos modifica el directorio, por eso las fechas se fijan al final.
        for (dst, meta) in directories.into_iter().rev() {
            self.check()?;
            preserve(&File::open(&dst).at(&dst)?, &dst, &meta).at(&dst)?;
        }
        Ok(())
    }

    // Antes de retirar el original se relee la copia completa, incluidos enlaces.
    fn compare(&mut self, from: &Path, to: &Path, source: &Snapshot) -> io::Result<()> {
        let mut a = vec![0; 256 * 1024];
        let mut b = a.clone();
        for (relative, stamp) in &source.0 {
            self.check()?;
            let src = child(from, relative);
            let dst = child(to, relative);
            let meta = fs::symlink_metadata(&src).at(&src)?;
            stamp.check(&meta).at(&src)?;
            let target = fs::symlink_metadata(&dst).at(&dst)?;
            if meta.file_type() != target.file_type() {
                return Err(changed()).at(&dst);
            }
            if meta.is_symlink() {
                if fs::read_link(&src).at(&src)? != fs::read_link(&dst).at(&dst)? {
                    return Err(changed()).at(&dst);
                }
            } else if meta.is_file() {
                if target.len() != stamp.size {
                    return Err(changed()).at(&dst);
                }
                let (mut original, mut copy) = (input(&src).at(&src)?, input(&dst).at(&dst)?);
                let mut remaining = stamp.size;
                while remaining > 0 {
                    self.check()?;
                    let n = remaining.min(a.len() as u64) as usize;
                    original.read_exact(&mut a[..n]).at(&src)?;
                    copy.read_exact(&mut b[..n]).at(&dst)?;
                    if a[..n] != b[..n] {
                        return Err(io::Error::other("La copia no coincide con el original"))
                            .at(&dst);
                    }
                    remaining -= n as u64;
                    self.progress(&src, n as u64)?;
                }
            }
            dates(&dst, &target).at(&dst)?;
        }
        Ok(())
    }

    pub(crate) fn publish(
        &mut self,
        from: &Path,
        to: &Path,
        expected: Stamp,
        moving: bool,
        mut previous: Option<Stamp>,
    ) -> io::Result<(Witness, Option<Receipt>)> {
        let destination = parent(to)?;
        let same_disk = expected.id.0 == fs::metadata(destination).at(to)?.dev();
        #[cfg(test)]
        let same_disk = same_disk && !self.cross_device;
        if moving && same_disk {
            let identity = Identity::capture(from, &expected)?;
            match self.commit(from, to, &expected, previous.as_ref()) {
                Ok(old) => {
                    identity.verify(to)?;
                    return Ok((Witness::Root(identity), old));
                }
                // Dos puntos de montaje pueden compartir número de dispositivo.
                Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
                    if let Some(before) = previous.as_mut() {
                        let current = Stamp::read(to)?;
                        if !before.same_except_ctime(&current) {
                            return Err(changed()).at(to);
                        }
                        *before = current;
                    }
                }
                Err(e) => return Err(e),
            }
        }

        self.begin(from, Phase::Prepare, 0)?;
        let source = self.snapshot(from)?;
        if *source.root() != expected {
            return Err(changed()).at(from);
        }
        let total = source.total_bytes();
        let dir = File::open(destination).at(to)?;
        let temp = staging(destination).at(to)?;
        let data = temp.path().join("datos");
        let prepare = (|| {
            self.begin(from, Phase::Copy, total)?;
            self.copy_tree(from, &data, &source)?;
            if moving {
                self.begin(from, Phase::Verify, total)?;
                self.compare(from, &data, &source)?;
            }
            let copy = self.snapshot(&data)?;
            if !source.0.keys().eq(copy.0.keys()) {
                return Err(changed()).at(to);
            }
            self.check()?;
            // Un volcado para todo el elemento. El descriptor se abrió antes de
            // escribir para recoger también los errores de escritura diferida.
            rustix::fs::syncfs(&dir).at(to)?;
            #[cfg(test)]
            if let Some(hook) = &mut self.after_sync {
                hook().at(to)?;
            }
            source.verify(from, || self.check())?;
            let old = self.commit(&data, to, copy.root(), previous.as_ref())?;
            Ok::<_, io::Error>((copy, old))
        })();
        let (copy, old) = prepare.map_err(|e| {
            // La ventana debe recibir el destino solicitado, nunca el nombre temporal.
            let (path, error) = split_error(e, from);
            let visible = path
                .strip_prefix(&data)
                .map_or(path.clone(), |rel| child(to, rel));
            located(visible, error)
        })?;
        let copy = copy.relocated(to).at(to)?;
        if moving {
            // Hacer duradero también el cambio de nombre antes de borrar el origen.
            dir.sync_all().at(to)?;
            // Tras publicar el destino se termina el traslado aunque llegue
            // una cancelación. retire vuelve a comprobar ambos árboles.
            retire(from, source, to, &copy)?;
        }
        Ok((Witness::Tree(copy), old))
    }

    fn commit(
        &self,
        from: &Path,
        to: &Path,
        source: &Stamp,
        previous: Option<&Stamp>,
    ) -> io::Result<Option<Receipt>> {
        let old = if let Some(state) = previous {
            state.check(&fs::symlink_metadata(to).at(to)?).at(to)?;
            self.check()?;
            Some(self.trash.send(to, state)?)
        } else {
            self.check()?;
            None
        };
        let result = fs::symlink_metadata(from)
            .and_then(|m| source.check(&m))
            .at(from)
            .and_then(|_| rename(from, to));
        if let Err(e) = result {
            if let Some(receipt) = old {
                receipt.restore().map_err(|rollback| io::Error::other(format!(
                    "No se pudo completar la sustitución ({e}). El anterior sigue en la papelera ({rollback})"
                )))?;
            }
            return Err(e);
        }
        Ok(old)
    }
}

/// Aislar el original antes de borrarlo. El directorio privado nunca tiene
/// limpieza automática una vez que puede contener datos del usuario.
fn retire(from: &Path, source: Snapshot, to: &Path, copy: &Snapshot) -> io::Result<()> {
    let holding = staging(parent(from)?)?.keep();
    let isolated = holding.join("original");
    if let Err(e) = rename(from, &isolated) {
        let _ = fs::remove_dir(&holding);
        return Err(e);
    }
    let result = (|| {
        let source = source.relocated(&isolated)?;
        source.verify(&isolated, || Ok(()))?;
        copy.verify(to, || Ok(()))?;
        // Nunca borrar recursivamente lo que aparezca después de la verificación.
        for relative in source.0.keys() {
            let path = child(&isolated, relative);
            if fs::symlink_metadata(&path)?.is_dir() {
                accessat(
                    CWD,
                    &path,
                    Access::WRITE_OK | Access::EXEC_OK,
                    AtFlags::empty(),
                )?;
            }
        }
        let mut unlinked = HashSet::new();
        for (relative, stamp) in source.0.iter().rev() {
            let path = child(&isolated, relative);
            let meta = fs::symlink_metadata(&path)?;
            let current = Stamp::new(&meta);
            if current.id != stamp.id {
                return Err(changed());
            }
            copy.0[relative].check(&fs::symlink_metadata(child(to, relative))?)?;
            if meta.is_dir() {
                fs::remove_dir(path)?;
            } else {
                if unlinked.insert(stamp.id) {
                    stamp.check(&meta)?;
                } else if !stamp.same_except_ctime(&current) {
                    return Err(changed());
                }
                fs::remove_file(path)?;
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        rename(&isolated, from).map_err(|restore| {
            io::Error::other(format!(
                "Se conservan los datos en {} ({error}, {restore})",
                isolated.display()
            ))
        })?;
        let _ = fs::remove_dir(holding);
        return Err(error);
    }
    fs::remove_dir(holding)
}
