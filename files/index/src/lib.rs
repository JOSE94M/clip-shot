#![forbid(unsafe_code)]

//! Búsqueda en memoria por nombre. El índice se descarta al cerrar la búsqueda.

mod word;

use std::{
    collections::BinaryHeap,
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
};

use regex::bytes::RegexBuilder;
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

// Abriendo cada hijo desde su padre, NOFOLLOW también cubre los cambios entre
// la lectura del nombre y la apertura de la carpeta.
const FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW);

/// Lo que ha leído un hilo de una vez, y qué subcarpetas ha dejado a otros:
/// su posición y el número de la parte en la que están.
type Part = (Index, Vec<(usize, usize)>);

/// Una carpeta sin leer, con su ruta y el número de parte que le toca.
type Job = (Dir, PathBuf, usize);

/// El reparto entre hilos: el que tiene trabajo da subcarpetas a los que no.
struct Work {
    /// Lo que está por leer, y cuántos hilos esperan.
    queue: Mutex<(Vec<Job>, usize)>,
    wake: Condvar,
    /// Hilos a los que aún no se les ha dado nada.
    idle: AtomicUsize,
    parts: Mutex<Vec<Option<Part>>>,
}

impl Work {
    fn run(&self, options: &Options, threads: usize, cancelled: &(impl Fn() -> bool + Sync)) {
        let mut queue = self.queue.lock().unwrap();
        loop {
            if let Some((dir, root, number)) = queue.0.pop() {
                drop(queue);
                let mut given = Vec::new();
                let index = Index::walk(root, dir, options, cancelled, |index, dir, id| {
                    let take = |n: usize| n.checked_sub(1);
                    if self.idle.try_update(Ordering::Relaxed, Ordering::Relaxed, take).is_err() {
                        return Some(dir);
                    }
                    let mut parts = self.parts.lock().unwrap();
                    parts.push(None);
                    let number = parts.len() - 1;
                    drop(parts);
                    given.push((id, number));
                    self.queue.lock().unwrap().0.push((dir, index.path(id), number));
                    self.wake.notify_one();
                    None
                });
                self.parts.lock().unwrap()[number] = index.map(|index| (index, given));
                self.idle.fetch_add(1, Ordering::Relaxed);
                queue = self.queue.lock().unwrap();
                continue;
            }
            // El último que se queda sin nada avisa a los demás de que se ha acabado.
            queue.1 += 1;
            if queue.1 == threads {
                self.wake.notify_all();
                return;
            }
            queue = self.wake.wait_while(queue, |q| q.0.is_empty() && q.1 < threads).unwrap();
            if queue.0.is_empty() {
                return;
            }
            queue.1 -= 1;
        }
    }
}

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
        let cores = thread::available_parallelism().map_or(1, |n| n.get());
        Self::build_with(root, options, (cores / 2).clamp(1, 8), || {
            cancel.load(Ordering::Relaxed)
        })
    }

    /// Entre varios hilos. El resultado es el mismo que con uno solo.
    fn build_with(
        root: &Path,
        options: &Options,
        threads: usize,
        cancelled: impl Fn() -> bool + Sync,
    ) -> Option<Index> {
        if cancelled() {
            return None;
        }
        let Ok(dir) = open(root.components().as_path(), FLAGS, Mode::empty()).and_then(Dir::new)
        else {
            return Some(Self::new(root.into()));
        };
        let work = Work {
            queue: Mutex::new((vec![(dir, root.into(), 0)], 0)),
            wake: Condvar::new(),
            idle: AtomicUsize::new(threads - 1),
            parts: Mutex::new(vec![None]),
        };
        thread::scope(|s| {
            for _ in 1..threads {
                s.spawn(|| work.run(options, threads, &cancelled));
            }
            work.run(options, threads, &cancelled);
        });
        let parts = work.parts.into_inner().unwrap();
        // Falta alguna parte: se ha cancelado.
        let mut parts = parts.into_iter().collect::<Option<Vec<_>>>()?;
        if parts.len() == 1 {
            let mut index = parts.pop()?.0;
            index.shrink();
            return Some(index);
        }
        let mut index = Self::new(root.into());
        index.entries.reserve_exact(parts.iter().map(|p| p.0.entries.len()).sum());
        index.text.reserve_exact(parts.iter().map(|p| p.0.text.len()).sum());
        index.originals.reserve_exact(parts.iter().map(|p| p.0.originals.len()).sum());
        index.join(&mut parts, 0, ROOT);
        Some(index)
    }

    /// Pone la parte `number`, que cuelga de `under`, y las que salieron de
    /// ella justo donde estarían si se hubiera leído todo seguido.
    fn join(&mut self, parts: &mut [Part], number: usize, under: usize) {
        let (part, given) = std::mem::replace(&mut parts[number], (Self::new(PathBuf::new()), Vec::new()));
        let mut given = given.into_iter().peekable();
        let mut place = Vec::with_capacity(part.entries.len());
        for (id, entry) in part.entries.iter().enumerate() {
            let now = self.entries.len();
            place.push(now);
            self.text.push_str(part.text(id));
            let start = if id == 0 { 0 } else { part.entries[id - 1].original_end };
            self.originals.extend_from_slice(&part.originals[start..entry.original_end]);
            self.entries.push(Entry {
                parent: if entry.parent == ROOT { under } else { place[entry.parent] },
                text_end: self.text.len(),
                original_end: self.originals.len(),
                ..*entry
            });
            if let Some((_, child)) = given.next_if(|(from, _)| *from == id) {
                self.join(parts, child, now);
            }
        }
    }

    fn new(root: PathBuf) -> Self {
        Self {
            root,
            entries: Vec::new(),
            text: String::new(),
            originals: Vec::new(),
        }
    }

    fn shrink(&mut self) {
        self.entries.shrink_to_fit();
        self.text.shrink_to_fit();
        self.originals.shrink_to_fit();
    }

    /// Lee una carpeta y lo que cuelga de ella. A `give` se le ofrece cada
    /// subcarpeta con su posición, y devuelve las que no quiera.
    fn walk(
        root: PathBuf,
        dir: Dir,
        options: &Options,
        cancelled: impl Fn() -> bool,
        mut give: impl FnMut(&Index, Dir, usize) -> Option<Dir>,
    ) -> Option<Index> {
        let mut index = Self::new(root);
        let mut stack = vec![(dir, ROOT)];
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
            if is_dir
                && let Ok(child) = openat(fd, name, FLAGS, Mode::empty()).and_then(Dir::new)
                && let Some(child) = give(&index, child, id)
            {
                stack.push((child, id));
            }
        }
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

    /// El nombre tal como está en el disco.
    fn original(&self, id: usize) -> &[u8] {
        let start = if id == 0 {
            0
        } else {
            self.entries[id - 1].original_end
        };
        let end = self.entries[id].original_end;
        if start == end {
            self.text(id).as_bytes()
        } else {
            &self.originals[start..end]
        }
    }

    fn path(&self, mut id: usize) -> PathBuf {
        let mut parts = Vec::new();
        while id != ROOT {
            parts.push(OsStr::from_bytes(self.original(id)));
            id = self.entries[id].parent;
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
        if folded.trim().is_empty() {
            return Found::default();
        }
        self.find_only(query, |_, _| true, limit)
    }

    /// Como `find`, solo entre lo que acepte `keep`, que recibe el nombre en
    /// minúsculas y sin acentos y si es una carpeta. Sin palabras, sale todo
    /// lo aceptado, en el orden del disco.
    pub fn find_only(
        &self,
        query: &str,
        keep: impl Fn(&str, bool) -> bool + Sync,
        limit: usize,
    ) -> Found {
        let mut folded = String::new();
        fold(query, &mut folded);
        let query = Query::new(&folded);
        self.collect(limit, |id| {
            if !query.possible(self.entries[id].letters) {
                return None;
            }
            let name = self.text(id);
            let (typos, inside) = query.score(name)?;
            let length = if query.is_empty() { 0 } else { name.chars().count() };
            keep(name, self.entries[id].is_dir).then_some((typos, inside, length))
        })
    }

    /// Los nombres que cumplen una expresión regular, sin distinguir mayúsculas
    /// (salvo con `(?-i)`). El tiempo es proporcional a lo que se lee, sea cual
    /// sea la expresión.
    pub fn find_regex(
        &self,
        pattern: &str,
        keep: impl Fn(&str, bool) -> bool + Sync,
        limit: usize,
    ) -> Result<Found, regex::Error> {
        let regex = RegexBuilder::new(pattern).case_insensitive(true).build()?;
        Ok(self.collect(limit, |id| {
            let name = self.original(id);
            let at = regex.find(name)?.start();
            keep(self.text(id), self.entries[id].is_dir).then_some((
                0,
                usize::from(at > 0),
                name.len(),
            ))
        }))
    }

    /// Los `limit` con menos puntos (erratas, dentro de palabra, longitud).
    fn collect(
        &self,
        limit: usize,
        score: impl Fn(usize) -> Option<(u32, usize, usize)> + Sync,
    ) -> Found {
        // Cada hilo conserva como mucho los mejores «limit» candidatos.
        // Las rutas completas solo se construyen para los resultados finales.
        let search = |range: std::ops::Range<usize>| {
            let mut best = BinaryHeap::new();
            let mut total = 0;
            for id in range {
                let Some((typos, inside, length)) = score(id) else {
                    continue;
                };
                total += 1;
                let key = (typos, inside, length, id);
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
        let checks = AtomicUsize::new(0);
        let stop = || checks.fetch_add(1, Ordering::Relaxed) == 6;
        let result = Index::build_with(root.path(), &Options::default(), 1, stop);
        assert!(result.is_none());
        assert_eq!(checks.into_inner(), 7);
        // Con varios hilos basta con que uno se quede a medias.
        let checks = AtomicUsize::new(0);
        let stop = || checks.fetch_add(1, Ordering::Relaxed) >= 6;
        assert!(Index::build_with(root.path(), &Options::default(), 4, stop).is_none());
    }

    #[test]
    fn entre_varios_hilos_sale_lo_mismo_y_en_el_mismo_orden() {
        let root = tempdir().unwrap();
        for a in 0..12 {
            for b in 0..a {
                let dir = root.path().join(format!("Capa {a}/ñ{b}/dentro"));
                std::fs::create_dir_all(&dir).unwrap();
                for c in 0..b {
                    std::fs::write(dir.join(OsStr::from_bytes(&[b'X', b'0' + c, 0xff])), []).unwrap();
                    std::fs::write(dir.join(format!("Árbol {c}")), []).unwrap();
                }
            }
            std::fs::write(root.path().join(format!("suelto {a}")), []).unwrap();
        }
        let all = |threads| {
            let index = Index::build_with(root.path(), &Options::default(), threads, || false).unwrap();
            let hits = index.find_only("", |_, _| true, usize::MAX).hits;
            let one = index.find("arbol 7", 99).total;
            (hits.into_iter().map(|h| (h.path, h.is_dir)).collect::<Vec<_>>(), index.stats(), one)
        };
        let one = all(1);
        assert!(one.0.len() > 500 && one.2 == 6, "{} {}", one.0.len(), one.2);
        // El reparto cambia cada vez; lo que sale, no.
        for _ in 0..30 {
            assert_eq!(all(6), one);
        }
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

    #[test]
    fn filtra_y_entiende_expresiones() {
        let root = tempdir().unwrap();
        std::fs::create_dir(root.path().join("Fotos.jpg")).unwrap();
        for name in ["Camión 2024.JPG", "camion.txt", "IMG_12.jpg", "img_7.png"] {
            std::fs::write(root.path().join(name), "").unwrap();
        }
        let index = Index::build(root.path(), &Options::default(), &AtomicBool::new(false)).unwrap();
        let names = |found: Found| {
            let name = |h: Hit| h.path.file_name().unwrap().to_str().unwrap().to_string();
            let mut names: Vec<_> = found.hits.into_iter().map(name).collect();
            names.sort();
            assert_eq!(names.len(), found.total);
            names
        };
        let photo = |name: &str, is_dir: bool| !is_dir && (name.ends_with(".jpg") || name.ends_with(".png"));
        assert_eq!(names(index.find_only("camion", photo, 9)), ["Camión 2024.JPG"]);
        assert_eq!(names(index.find_only(" ", photo, 9)), ["Camión 2024.JPG", "IMG_12.jpg", "img_7.png"]);
        assert_eq!(names(index.find_only("", |_, is_dir| is_dir, 9)), ["Fotos.jpg"]);
        assert!(index.find("", 9).hits.is_empty());
        let regex = |pattern: &str| names(index.find_regex(pattern, |_, _| true, 9).unwrap());
        assert_eq!(regex(r"^img_\d+\.(jpg|png)$"), ["IMG_12.jpg", "img_7.png"]);
        assert_eq!(regex(r"(?-i)^img"), ["img_7.png"]);
        // Mira el nombre de verdad, con sus acentos.
        assert_eq!(regex("CAMIÓN"), ["Camión 2024.JPG"]);
        assert_eq!(regex(r"^\w+ \d{4}"), ["Camión 2024.JPG"]);
        assert_eq!(names(index.find_regex("jpg$", photo, 9).unwrap()), ["Camión 2024.JPG", "IMG_12.jpg"]);
        assert!(index.find_regex("(sin cerrar", |_, _| true, 9).is_err());
        assert!(matches!(
            index.find_regex(r"(\w{999}){99}", |_, _| true, 9),
            Err(regex::Error::CompiledTooBig(_))
        ));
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
            let start = std::time::Instant::now();
            let photos = |name: &str, _| name.ends_with(".jpg");
            print!("fotos: {} en {:.0?}; ", index.find_only("", photos, 300).total, start.elapsed());
            for query in [r"^factura.*\.pdf$", r"\d{4}-\d{2}", r"(a+)+$", "."] {
                let start = std::time::Instant::now();
                let found = index.find_regex(query, |_, _| true, 300).unwrap();
                print!("/{query}/ {} en {:.0?}; ", found.total, start.elapsed());
            }
            for query in ["factra", "a"] {
                let start = std::time::Instant::now();
                let found = index.find(query, 300);
                print!("«{query}» {} en {:.0?}; ", found.total, start.elapsed());
            }
            println!();
        }
    }
}
