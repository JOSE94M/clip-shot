//! Papelera Freedesktop. La aplicación proporciona las rutas, también en pruebas.

use super::{
    absolute, exists, parent, rename, separate,
    snapshot::{Identity, Stamp},
    task::At,
};
use chrono::Local;
use rustix::fs::OFlags;
use rustix::process::geteuid;
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct Trash {
    home: PathBuf,
    volumes: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub(crate) struct Receipt {
    pub file: PathBuf,
    pub original: PathBuf,
    pub state: Identity,
    info: PathBuf,
    info_state: Stamp,
}

/// Una carpeta de verdad y del usuario, como pide GIO. Los permisos no cuentan:
/// otros programas crean la personal en 775, y en NTFS o exFAT no los hay.
fn own_dir(path: &Path, create: bool) -> io::Result<()> {
    if create
        && let Err(e) = fs::DirBuilder::new().mode(0o700).create(path)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e);
    }
    let m = fs::symlink_metadata(path)?;
    if !m.is_dir() || m.uid() != geteuid().as_raw() {
        return Err(io::Error::other(
            "La papelera es de otro usuario o no es una carpeta",
        ));
    }
    Ok(())
}

fn shared_ok(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.mode() & 0o1000 != 0)
}

fn encode(path: &Path) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            result.push(char::from(byte));
        } else {
            write!(result, "%{byte:02X}").unwrap();
        }
    }
    result
}

fn decode(bytes: &[u8]) -> io::Result<PathBuf> {
    let mut out = Vec::new();
    let mut iter = bytes.iter().copied();
    let bad = || io::Error::other("Ruta de papelera no válida");
    while let Some(byte) = iter.next() {
        let value = if byte == b'%' {
            let mut hex = || char::from(iter.next()?).to_digit(16);
            (16 * hex().ok_or_else(bad)? + hex().ok_or_else(bad)?) as u8
        } else {
            byte
        };
        if value == 0 {
            return Err(bad());
        }
        out.push(value);
    }
    let path = PathBuf::from(OsString::from_vec(out));
    if path.file_name().is_none() || path.components().any(|c| c == Component::ParentDir) {
        return Err(bad());
    }
    Ok(path)
}

impl Trash {
    /// Directorio de papelera personal, por ejemplo $XDG_DATA_HOME/Trash.
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            volumes: Vec::new(),
        }
    }

    /// Añade el punto de montaje de otro disco. Se escoge el más específico.
    /// No se crean papeleras en discos que la aplicación no haya indicado.
    pub fn with_volume(mut self, root: impl Into<PathBuf>) -> Self {
        self.volumes.push(root.into());
        self
    }

    fn location(&self, path: &Path) -> io::Result<(PathBuf, Option<&Path>)> {
        let volume = self
            .volumes
            .iter()
            .filter(|v| path.starts_with(v))
            .max_by_key(|v| v.components().count());
        if let Some(top) = volume {
            let shared = top.join(".Trash");
            let uid = geteuid().as_raw();
            let dir = shared.join(uid.to_string());
            if shared_ok(&shared) && own_dir(&dir, true).is_ok() {
                return Ok((dir, Some(top)));
            }
            return Ok((top.join(format!(".Trash-{uid}")), Some(top)));
        }
        Ok((self.home.clone(), None))
    }

    pub(crate) fn send(&self, path: &Path, expected: &Stamp) -> io::Result<Receipt> {
        let state = Identity::capture(path, expected)?;
        let (root, volume) = self.location(path)?;
        if !root.is_absolute() || root.starts_with(path) || path.starts_with(&root) {
            return Err(io::Error::other("Ruta de papelera no válida"));
        }
        if volume.is_none() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent(&root)?)?;
        }
        own_dir(&root, true).at(&root)?;
        separate(path, &root)?;
        let info_dir = root.join("info");
        let files = root.join("files");
        own_dir(&info_dir, true).at(&info_dir)?;
        own_dir(&files, true).at(&files)?;
        let stored = match volume {
            Some(top) => path.strip_prefix(top).map_err(io::Error::other)?,
            None => path,
        };
        let content = format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            encode(stored),
            Local::now().format("%Y-%m-%dT%H:%M:%S")
        );
        let base = path.file_name().unwrap().as_bytes();
        for n in 0u64.. {
            let suffix = if n == 0 {
                String::new()
            } else {
                format!(".{n}")
            };
            let mut name = OsString::from_vec(base[..base.len().min(245 - suffix.len())].to_vec());
            name.push(suffix);
            let file = files.join(&name);
            name.push(".trashinfo");
            let info = info_dir.join(name);
            let mut handle = match OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&info)
            {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                other => other.at(&info)?,
            };
            // Reservar primero el nombre de la ficha y hacerla duradera.
            let result = (|| {
                handle.write_all(content.as_bytes()).at(&info)?;
                handle.sync_all().at(&info)?;
                File::open(&info_dir)
                    .and_then(|d| d.sync_all())
                    .at(&info_dir)?;
                let stamp = Stamp::new(&handle.metadata()?);
                expected
                    .check(&fs::symlink_metadata(path).at(path)?)
                    .at(path)?;
                rename(path, &file)?;
                Ok::<_, io::Error>(stamp)
            })();
            match result {
                Ok(info_state) => {
                    state.verify(&file)?;
                    File::open(&files).and_then(|d| d.sync_all()).at(&files)?;
                    return Ok(Receipt {
                        file,
                        original: path.into(),
                        state,
                        info,
                        info_state,
                    });
                }
                Err(e) => {
                    // Si otro programa cambió la ficha, ya no nos pertenece.
                    Stamp::new(&handle.metadata()?).check(&fs::symlink_metadata(&info)?)?;
                    fs::remove_file(&info)?;
                    if e.kind() != io::ErrorKind::AlreadyExists {
                        return Err(e);
                    }
                }
            }
        }
        unreachable!()
    }

    // Aceptar fichas externas solo dentro de una papelera configurada.
    pub(crate) fn receipt(&self, info: &Path) -> io::Result<Receipt> {
        let root = parent(parent(info)?)?;
        let mut volume = None;
        if root != self.home {
            let uid = geteuid().as_raw();
            let top = self
                .volumes
                .iter()
                .find(|top| {
                    let shared = top.join(".Trash");
                    root == top.join(format!(".Trash-{uid}"))
                        || (root == shared.join(uid.to_string()) && shared_ok(&shared))
                })
                .ok_or_else(|| io::Error::other("Papelera desconocida"))?;
            volume = Some(top);
        }
        if parent(info)? != root.join("info") {
            return Err(io::Error::other("Ficha fuera de info"));
        }
        own_dir(root, false)?;
        own_dir(parent(info)?, false)?;
        own_dir(&root.join("files"), false)?;
        let name = info
            .file_name()
            .and_then(|n| n.as_bytes().strip_suffix(b".trashinfo"))
            .filter(|n| !n.is_empty() && *n != b"." && *n != b"..")
            .ok_or_else(|| io::Error::other("Nombre de ficha no válido"))?;
        let file = root.join("files").join(OsStr::from_bytes(name));
        let handle = OpenOptions::new()
            .read(true)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
            .open(info)?;
        let meta = handle.metadata()?;
        if !meta.is_file() || meta.len() > 65536 {
            return Err(io::Error::other("Ficha no válida"));
        }
        let info_state = Stamp::new(&meta);
        let mut content = Vec::new();
        handle.take(65537).read_to_end(&mut content)?;
        let mut lines = content
            .split(|b| *b == b'\n')
            .map(|l| l.strip_suffix(b"\r").unwrap_or(l));
        if lines.next() != Some(b"[Trash Info]".as_slice()) {
            return Err(io::Error::other("Falta la cabecera de la ficha"));
        }
        let raw = lines
            .find_map(|l| l.strip_prefix(b"Path="))
            .ok_or_else(|| io::Error::other("Falta la ruta original"))?;
        let stored = decode(raw)?;
        let base = volume.map_or(parent(root)?, PathBuf::as_path);
        let original = absolute(&base.join(stored))?;
        if original.starts_with(root) || volume.is_some_and(|top| !original.starts_with(top)) {
            return Err(io::Error::other(
                "La ruta sale del volumen o apunta a la papelera",
            ));
        }
        let state = Identity::capture(&file, &Stamp::read(&file)?)?;
        Ok(Receipt {
            file,
            original,
            state,
            info: info.into(),
            info_state,
        })
    }
}

impl Receipt {
    pub fn verify(&self) -> io::Result<()> {
        self.info_state
            .check(&fs::symlink_metadata(&self.info).at(&self.info)?)
            .at(&self.info)?;
        self.state.verify(&self.file)
    }

    pub fn restore(&self) -> io::Result<()> {
        self.verify()?;
        if absolute(&self.original)? != self.original {
            return Err(io::Error::other("La carpeta original ha cambiado"));
        }
        if exists(&self.original)? {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists)).at(&self.original);
        }
        rename(&self.file, &self.original)?;
        File::open(parent(&self.original)?)?.sync_all()?;
        self.info_state
            .check(&fs::symlink_metadata(&self.info).at(&self.info)?)
            .at(&self.info)?;
        fs::remove_file(&self.info).at(&self.info)
    }
}
