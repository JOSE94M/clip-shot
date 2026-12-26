use super::task::At;
use rustix::fs::{AtFlags, CWD, StatxAttributes, StatxFlags, statx};
use rustix::fs::{Mode, OFlags, open};
use std::sync::Arc;
use std::{
    collections::BTreeMap,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// Mantener la raíz abierta con O_PATH evita confundirla con un objeto nuevo
/// que reciba el mismo número de inodo después de borrar el anterior.
#[derive(Clone, Debug)]
pub(crate) struct Identity(Arc<fs::File>);

impl Identity {
    pub fn capture(path: &Path, expected: &Stamp) -> io::Result<Self> {
        let fd = open(
            path,
            OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .at(path)?;
        let file = fs::File::from(fd);
        expected.check(&file.metadata().at(path)?).at(path)?;
        Ok(Self(Arc::new(file)))
    }

    pub fn verify(&self, path: &Path) -> io::Result<()> {
        let current = fs::symlink_metadata(path).at(path)?;
        let pinned = self.0.metadata().at(path)?;
        if (pinned.dev(), pinned.ino()) != (current.dev(), current.ino()) {
            return Err(changed()).at(path);
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Witness {
    Root(Identity),
    Tree(Snapshot),
}

/// El acceso puede cambiar por nuestra propia lectura. El cambio de estado
/// (ctime) detecta también escrituras que conserven longitud y mtime.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub id: (u64, u64),
    pub size: u64,
    pub mode: u32,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    pub fn read(path: &Path) -> io::Result<Self> {
        Ok(Self::new(&fs::symlink_metadata(path).at(path)?))
    }

    pub fn new(m: &fs::Metadata) -> Self {
        Self {
            id: (m.dev(), m.ino()),
            size: m.len(),
            mode: m.mode(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }

    // Al retirar un enlace duro cambia el ctime de los demás enlaces.
    pub fn same_except_ctime(&self, other: &Self) -> bool {
        self.id == other.id
            && self.mode == other.mode
            && self.size == other.size
            && self.modified == other.modified
    }

    pub fn check(&self, m: &fs::Metadata) -> io::Result<()> {
        if *self == Self::new(m) {
            Ok(())
        } else {
            Err(changed())
        }
    }
}

pub(crate) fn changed() -> io::Error {
    io::Error::other("El archivo o la carpeta ha cambiado durante la operación")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot(pub BTreeMap<PathBuf, Stamp>);

pub(crate) fn child(root: &Path, relative: &Path) -> PathBuf {
    if relative.as_os_str().is_empty() {
        root.into()
    } else {
        root.join(relative)
    }
}

impl Snapshot {
    pub fn read(root: &Path, mut check: impl FnMut() -> io::Result<()>) -> io::Result<Self> {
        let mut entries = BTreeMap::new();
        let mut pending = vec![PathBuf::new()];
        while let Some(relative) = pending.pop() {
            check()?;
            let path = child(root, &relative);
            let meta = fs::symlink_metadata(&path).at(&path)?;
            if meta.is_dir() {
                // Un montaje anidado puede mostrar archivos de otro disco o
                // volver a exponer la propia carpeta bajo otra ruta.
                let stat = statx(
                    CWD,
                    &path,
                    AtFlags::SYMLINK_NOFOLLOW | AtFlags::NO_AUTOMOUNT,
                    StatxFlags::empty(),
                )
                .at(&path)?;
                if stat.stx_attributes.contains(StatxAttributes::MOUNT_ROOT) {
                    return Err(io::Error::other("La carpeta contiene un punto de montaje"))
                        .at(&path);
                }
                for item in fs::read_dir(&path).at(&path)? {
                    check()?;
                    pending.push(relative.join(item.at(&path)?.file_name()));
                }
            }
            entries.insert(relative, Stamp::new(&meta));
        }
        check()?;
        Ok(Self(entries))
    }

    pub fn total_bytes(&self) -> u64 {
        // Tamaño lógico del árbol. Un enlace duro cuenta por cada nombre.
        self.0
            .values()
            .filter(|s| {
                rustix::fs::FileType::from_raw_mode(s.mode) == rustix::fs::FileType::RegularFile
            })
            .map(|s| s.size)
            .sum()
    }

    pub fn verify(&self, path: &Path, check: impl FnMut() -> io::Result<()>) -> io::Result<()> {
        let actual = Self::read(path, check)?;
        if *self == actual {
            return Ok(());
        }
        // Si hay un cambio, indicar el descendiente afectado, aunque también
        // se haya actualizado la fecha de la carpeta que lo contiene.
        for (rel, stamp) in self.0.iter().rev() {
            if actual.0.get(rel) != Some(stamp) && !rel.as_os_str().is_empty() {
                return Err(changed()).at(&child(path, rel));
            }
        }
        for rel in actual.0.keys() {
            if !self.0.contains_key(rel) {
                return Err(changed()).at(&child(path, rel));
            }
        }
        Err(changed()).at(path)
    }

    pub fn root(&self) -> &Stamp {
        &self.0[Path::new("")]
    }

    // renameat2 actualiza el ctime del objeto renombrado, no el de sus hijos.
    pub fn relocated(mut self, to: &Path) -> io::Result<Self> {
        let current = Stamp::new(&fs::symlink_metadata(to)?);
        if !self.root().same_except_ctime(&current) {
            return Err(changed());
        }
        self.0.insert(PathBuf::new(), current);
        Ok(self)
    }
}
