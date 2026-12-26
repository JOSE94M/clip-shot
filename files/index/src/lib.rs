#![forbid(unsafe_code)]

//! Búsqueda en memoria por nombre. El índice se descarta al cerrar la búsqueda.

mod word;

use std::{
    collections::BinaryHeap,
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, open, openat, statat};
use word::{Query, fold};

#[derive(Clone, Debug)]
pub struct Options {
    /// Incluye los nombres que empiezan por punto y el contenido de esas carpetas.
    pub hidden: bool,
    /// Nombres exactos que se omiten en cualquier nivel, incluidos sus descendientes.
    pub skip: Vec<OsString>,
    /// Rutas completas en las que no se entra. No se llega a preguntar por ellas:
    /// una red caída podría no contestar.
    pub avoid: Vec<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            hidden: false,
            skip: [
                "node_modules",
                "target",
                "__pycache__",
                "venv",
                "lost+found",
            ]
            .map(OsString::from)
            .into(),
            avoid: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub struct Hit {
    pub path: PathBuf,
    pub is_dir: bool,
    pub typos: u32,
}

#[derive(Debug, Default)]
pub struct Found {
    pub hits: Vec<Hit>,
    /// Todas las coincidencias, incluso si el límite es cero.
    pub total: usize,
}

const ROOT: usize = usize::MAX;

struct Entry {
    parent: usize,
    text_end: usize,
    original_end: usize,
    letters: u32,
    is_dir: bool,
}

pub struct Index {
    root: PathBuf,
    entries: Vec<Entry>,
    text: String,
    // Solo se guarda una segunda copia si al normalizar cambió algún byte.
    originals: Vec<u8>,
}

impl Index {
    /// Devuelve None si se cancela. Se saltan las carpetas inaccesibles.
    pub fn build(root: &Path, options: &Options, cancel: &AtomicBool) -> Option<Index> {
        Self::build_until(root, options, || cancel.load(Ordering::Relaxed))
    }

    fn build_until(
        root: &Path,
        options: &Options,
        mut cancelled: impl FnMut() -> bool,
    ) -> Option<Index> {
        if cancelled() {
            return None;
        }
        let mut index = Self {
            root: root.into(),
            entries: Vec::new(),
            text: String::new(),
            originals: Vec::new(),
        };
        // Abriendo cada hijo desde su padre, NOFOLLOW también cubre los cambios
        // entre la lectura del nombre y la apertura de la carpeta.
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        let mut stack = Vec::new();
        if let Ok(dir) = open(root.components().as_path(), flags, Mode::empty()).and_then(Dir::new)
        {
            stack.push((dir, ROOT));
        }
        while let Some((dir, parent)) = stack.last_mut() {
            if cancelled() {
                return None;
            }
            let Some(Ok(entry)) = dir.read() else {
                stack.pop();
                continue;
            };
            let name = entry.file_name();
            let raw = OsStr::from_bytes(name.to_bytes());
            if raw == "."
                || raw == ".."
                || (!options.hidden && raw.as_bytes().starts_with(b"."))
                || options.skip.iter().any(|skip| skip == raw)
            {
                continue;
            }
            let Ok(fd) = dir.fd() else { continue };
            let avoided = options.avoid.iter().any(|path| {
                path.file_name() == Some(raw) && path.parent() == Some(&index.path(*parent))
            });
            if avoided {
                continue;
            }
            let is_dir = match entry.file_type() {
                FileType::Unknown => statat(fd, name, AtFlags::SYMLINK_NOFOLLOW)
                    .is_ok_and(|st| FileType::from_raw_mode(st.st_mode) == FileType::Directory),
                kind => kind == FileType::Directory,
            };
            let id = index.insert(raw, *parent, is_dir);
            if is_dir && let Ok(child) = openat(fd, name, flags, Mode::empty()).and_then(Dir::new) {
                stack.push((child, id));
            }
        }
        index.entries.shrink_to_fit();
        index.text.shrink_to_fit();
        index.originals.shrink_to_fit();
        (!cancelled()).then_some(index)
    }

    fn insert(&mut self, name: &OsStr, parent: usize, is_dir: bool) -> usize {
        let start = self.text.len();
        fold(&name.to_string_lossy(), &mut self.text);
        if self.text.as_bytes()[start..] != *name.as_bytes() {
            self.originals.extend_from_slice(name.as_bytes());
        }
        let id = self.entries.len();
        self.entries.push(Entry {
            parent,
            is_dir,
            letters: word::letters(&self.text[start..]),
            text_end: self.text.len(),
            original_end: self.originals.len(),
        });
        id
    }

    fn text(&self, id: usize) -> &str {
        let start = if id == 0 {
            0
        } else {
            self.entries[id - 1].text_end
        };
        &self.text[start..self.entries[id].text_end]
    }

    fn path(&self, mut id: usize) -> PathBuf {
        let mut parts = Vec::new();
        while id != ROOT {
            let entry = &self.entries[id];
            let start = if id == 0 {
                0
            } else {
                self.entries[id - 1].original_end
            };
            let bytes = if start == entry.original_end {
                self.text(id).as_bytes()
            } else {
                &self.originals[start..entry.original_end]
            };
            parts.push(OsStr::from_bytes(bytes));
            id = entry.parent;
        }
        let mut path = self.root.clone();
        path.extend(parts.into_iter().rev());
        path
    }

    /// Número de nombres y bytes reservados por el índice, sin las consultas.
    pub fn stats(&self) -> (usize, usize) {
        let bytes = size_of::<Self>()
            + self.root.capacity()
            + self.text.capacity()
            + self.originals.capacity()
            + self.entries.capacity() * size_of::<Entry>();
        (self.entries.len(), bytes)
    }

    /// Exige todas las palabras dentro del mismo nombre, en cualquier orden.
    pub fn find(&self, query: &str, limit: usize) -> Found {
        let mut folded = String::new();
        fold(query, &mut folded);
        let query = Query::new(&folded);
        if query.is_empty() || self.entries.is_empty() {
            return Found::default();
        }

        // Cada hilo conserva como mucho los mejores «limit» candidatos.
        // Las rutas completas solo se construyen para los resultados finales.
        let search = |range: std::ops::Range<usize>| {
            let mut best = BinaryHeap::new();
            let mut total = 0;
            for id in range {
                if !query.possible(self.entries[id].letters) {
                    continue;
                }
                let name = self.text(id);
                let Some((typos, inside)) = query.score(name) else {
                    continue;
                };
                total += 1;
                let key = (typos, inside, name.chars().count(), id);
                if best.len() < limit {
                    best.push(key);
                } else if let Some(mut worst) = best.peek_mut()
                    && key < *worst
                {
                    *worst = key;
                }
            }
            (total, best.into_vec())
        };
        let len = self.entries.len();
        let (total, mut best) = if len < 4096 {
            search(0..len)
        } else {
            thread::scope(|s| {
                let part = len.div_ceil(4);
                let threads: Vec<_> = (0..len)
                    .step_by(part)
                    .map(|start| s.spawn(move || search(start..(start + part).min(len))))
                    .collect();
                let mut total = 0;
                let mut best = Vec::new();
                for handle in threads {
                    let (count, mut candidates) = handle.join().unwrap();
                    total += count;
                    best.append(&mut candidates);
                }
                (total, best)
            })
        };
        best.sort_unstable();
        let hits = best
            .into_iter()
            .take(limit)
            .map(|(typos, _, _, id)| Hit {
                path: self.path(id),
                is_dir: self.entries[id].is_dir,
                typos,
            })
            .collect();
        Found { hits, total }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn cancelar_en_pleno_recorrido_descarta_los_resultados_parciales() {
        let root = tempdir().unwrap();
        for i in 0..10 {
            std::fs::write(root.path().join(i.to_string()), []).unwrap();
        }
        // Cancelar tras varias entradas sin depender de la velocidad del disco.
        let mut checks = 0;
        let result = Index::build_until(root.path(), &Options::default(), || {
            checks += 1;
            checks == 7
        });
        assert!(result.is_none());
        assert_eq!(checks, 7);
    }

    #[test]
    fn combina_los_mejores_de_cada_hilo_y_cuenta_todos() {
        let root = tempdir().unwrap();
        let mut index =
            Index::build(root.path(), &Options::default(), &AtomicBool::new(false)).unwrap();
        for i in 0..4101 {
            let name = match i {
                1300 => "factura",
                4100 => "factura.pdf",
                _ => "facutra",
            };
            index.insert(OsStr::new(name), ROOT, false);
        }
        let found = index.find("factura FACTURA", 3);
        assert_eq!(found.total, 4101);
        assert_eq!(found.hits.len(), 3);
        assert_eq!(found.hits[0].path, root.path().join("factura"));
        assert_eq!(found.hits[1].path, root.path().join("factura.pdf"));
        assert_eq!(found.hits[2].typos, 2);
    }

    #[test]
    fn no_entra_en_las_rutas_que_se_evitan() {
        let root = tempdir().unwrap();
        for dir in ["red/fotos", "a/red/fotos"] {
            std::fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        let options = Options {
            avoid: vec![root.path().join("red")],
            ..Options::default()
        };
        let index = Index::build(root.path(), &options, &AtomicBool::new(false)).unwrap();
        let found: Vec<_> = index.find("fotos", 9).hits.into_iter().map(|h| h.path).collect();
        assert_eq!(found, [root.path().join("a/red/fotos")]);
        assert_eq!(index.stats().0, 3);
    }

    /// Todo el equipo: `cargo test --release -p files-index -- --ignored --nocapture medir_todo`
    #[test]
    #[ignore]
    fn medir_todo() {
        let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap();
        let virtual_ = |l: &&str| !["ext4", "vfat", "btrfs", "xfs"].contains(&l.split(" - ").nth(1).unwrap().split(' ').next().unwrap());
        let avoid: Vec<_> = mounts.lines().filter(virtual_).map(|l| l.split(' ').nth(4).unwrap().into()).collect();
        for hidden in [false, true, false] {
            let options = Options { hidden, avoid: avoid.clone(), ..Options::default() };
            let start = std::time::Instant::now();
            let index = Index::build(Path::new("/"), &options, &AtomicBool::new(false)).unwrap();
            let (names, bytes) = index.stats();
            print!("ocultos {hidden}: {names} nombres, {:.0} MB, {:.2?}; ", bytes as f64 / 1e6, start.elapsed());
            for query in ["factra", "a"] {
                let start = std::time::Instant::now();
                let found = index.find(query, 300);
                print!("«{query}» {} en {:.0?}; ", found.total, start.elapsed());
            }
            println!();
        }
    }
}
