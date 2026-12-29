//! Leer y ordenar carpetas. Solo lectura.

use crate::{
    Waker, net,
    watch::{Watch, Watcher},
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Receiver, SendError, Sender, channel},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

/// Cada cuánto se enseña lo que se lleva leído de una carpeta lenta.
const BATCH: Duration = Duration::from_millis(120);
/// Los datos de cada archivo se piden por grupos, entre varios hilos.
const GROUP: usize = 512;
const READERS: usize = 4;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Folder,
    Photo,
    Video,
    Pdf,
    Document,
    Text,
    Sheet,
    Code,
    Archive,
    Program,
    Music,
    Other,
}

impl Kind {
    pub fn of(name: &str) -> Self {
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
        match ext.as_str() {
            "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "svg" | "heic" | "avif" | "jxl" | "tif" | "tiff" | "heif" => Self::Photo,
            "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "mpg" | "mpeg" | "ogv" | "wmv" | "flv" | "3gp" => Self::Video,
            "pdf" => Self::Pdf,
            "odt" | "doc" | "docx" | "rtf" | "epub" | "mobi" | "odp" | "ppt" | "pptx" => Self::Document,
            "txt" | "md" | "log" | "srt" => Self::Text,
            "ods" | "xls" | "xlsx" | "csv" => Self::Sheet,
            "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "html" | "css" | "sh" | "toml" | "json" | "yaml" | "yml" | "xml"
            | "c" | "h" | "cpp" | "go" | "kt" | "java" | "sql" | "lua" | "php" | "rb" | "cs" | "kts" | "swift" | "scss" | "vue" | "ipynb" => Self::Code,
            "zip" | "gz" | "xz" | "zst" | "bz2" | "7z" | "rar" | "tar" | "tgz" | "txz" => Self::Archive,
            "deb" | "rpm" | "appimage" | "apk" | "iso" | "flatpak" | "flatpakref" | "exe" | "msi" => Self::Program,
            "ogg" | "mp3" | "flac" | "opus" | "wav" | "m4a" | "aac" | "oga" | "wma" => Self::Music,
            _ => Self::Other,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Folder => "Carpeta",
            Self::Photo => "Imagen",
            Self::Video => "Vídeo",
            Self::Pdf => "Documento PDF",
            Self::Document => "Documento",
            Self::Text => "Texto",
            Self::Sheet => "Hoja de cálculo",
            Self::Code => "Código",
            Self::Archive => "Archivo comprimido",
            Self::Program => "Programa",
            Self::Music => "Música",
            Self::Other => "Archivo",
        }
    }

    pub fn is_media(self) -> bool {
        matches!(self, Self::Photo | Self::Video | Self::Pdf)
    }
}

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub kind: Kind,
    pub hidden: bool,
    pub size: u64,
    pub modified: i64,
    /// Elementos que contiene, si es una carpeta y ya se han contado.
    pub count: Option<usize>,
    /// Nombre sin mayúsculas ni acentos, para ordenar y buscar.
    pub key: String,
}

impl Entry {
    pub fn read(path: PathBuf) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy().into_owned();
        // Un enlace roto sigue siendo una entrada de la carpeta.
        let meta = fs::metadata(&path).or_else(|_| fs::symlink_metadata(&path)).ok()?;
        let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
        // Leer una tubería o un dispositivo puede no acabar nunca: que no pasen por fotos.
        let kind = if meta.is_dir() {
            Kind::Folder
        } else if meta.is_file() {
            Kind::of(&name)
        } else {
            Kind::Other
        };
        let hidden = name.starts_with('.');
        Some(Self { key: fold(&name), name, path, kind, hidden, size: meta.len(), modified, count: None })
    }
}

pub enum Message {
    /// Desde ahora se avisa de lo que cambie en la carpeta.
    Watching(Watch),
    Entries(Vec<Entry>),
    /// Lista completa, con el espacio libre y total del disco.
    Listed(Result<(u64, u64), String>),
    /// Cuántos elementos tiene la carpeta que salió en esa posición.
    Count(usize, usize),
}

/// Lee la carpeta en otro hilo. Soltar el receptor cancela lo que falte.
pub fn read(dir: PathBuf, watcher: Arc<Watcher>, waker: Waker) -> Receiver<Message> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = send(&dir, &watcher, &waker, &tx);
        waker.wake();
    });
    rx
}

fn send(dir: &Path, watcher: &Arc<Watcher>, waker: &Waker, tx: &Sender<Message>) -> Result<(), SendError<Message>> {
    // La red no avisa de lo que cambia, y ponerse a vigilarla puede no acabar.
    let remote = net::is_remote(dir);
    // Antes de leer: lo que cambie mientras tanto también se verá.
    if !remote && let Some(watch) = watcher.add(dir) {
        tx.send(Message::Watching(watch))?;
    }
    let list = match fs::read_dir(dir) {
        Ok(list) => list,
        Err(e) => return tx.send(Message::Listed(Err(explain(&e)))),
    };
    let (mut batch, mut folders, mut total, mut last) = (Vec::new(), Vec::new(), 0, Instant::now());
    let mut paths = list.flatten().map(|e| e.path());
    // En la red cada archivo puede tardar: se enseñan según llegan.
    let group = if remote { 1 } else { GROUP };
    loop {
        let paths: Vec<_> = paths.by_ref().take(group).collect();
        if paths.is_empty() {
            break;
        }
        for entry in read_all(paths) {
            // Contar lo que hay en cada una sería otra vuelta al servidor por carpeta.
            if entry.kind == Kind::Folder && !remote {
                folders.push((total, entry.path.clone()));
            }
            total += 1;
            batch.push(entry);
        }
        if last.elapsed() > BATCH {
            tx.send(Message::Entries(std::mem::take(&mut batch)))?;
            waker.wake();
            last = Instant::now();
        }
    }
    tx.send(Message::Entries(batch))?;
    tx.send(Message::Listed(Ok(free_space(dir))))?;
    waker.wake();
    for (i, path) in folders {
        let count = fs::read_dir(path).map(|d| d.flatten().filter(|e| !is_hidden(&e.file_name())).count());
        tx.send(Message::Count(i, count.unwrap_or(0)))?;
        if last.elapsed() > BATCH {
            waker.wake();
            last = Instant::now();
        }
    }
    Ok(())
}

/// Los datos de cada uno, en el mismo orden.
fn read_all(paths: Vec<PathBuf>) -> Vec<Entry> {
    // Para unos pocos no compensa abrir hilos.
    if paths.len() < GROUP / READERS {
        return paths.into_iter().filter_map(Entry::read).collect();
    }
    let share = paths.len().div_ceil(READERS);
    std::thread::scope(|s| {
        let read = |part: &[PathBuf]| part.iter().cloned().filter_map(Entry::read).collect::<Vec<_>>();
        let parts: Vec<_> = paths.chunks(share).map(|part| s.spawn(move || read(part))).collect();
        parts.into_iter().flat_map(|part| part.join().expect("leer no falla")).collect()
    })
}

fn explain(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::PermissionDenied => "No tienes permiso para ver esta carpeta.".into(),
        io::ErrorKind::NotFound => "Esta carpeta ya no existe.".into(),
        io::ErrorKind::NotADirectory => "Esto no es una carpeta.".into(),
        _ => format!("No se puede leer esta carpeta: {e}"),
    }
}

fn free_space(dir: &Path) -> (u64, u64) {
    rustix::fs::statvfs(dir).map_or((0, 0), |s| (s.f_bavail * s.f_frsize, s.f_blocks * s.f_frsize))
}

fn is_hidden(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".")
}

pub fn fold(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            c => c,
        })
        .collect()
}

/// `foto2` antes que `foto10`, y la eñe entre la ene y la o.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        let (Some(&x), Some(&y)) = (a.first(), b.first()) else { return a.len().cmp(&b.len()) };
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let take = |s: &[u8]| s.iter().take_while(|c| c.is_ascii_digit()).count();
            let ((na, ra), (nb, rb)) = (a.split_at(take(a)), b.split_at(take(b)));
            let trim = |s: &[u8]| s.iter().take_while(|c| **c == b'0').count();
            let (va, vb) = (&na[trim(na)..], &nb[trim(nb)..]);
            match va.len().cmp(&vb.len()).then_with(|| va.cmp(vb)) {
                Ordering::Equal => (a, b) = (ra, rb),
                other => return other,
            }
            continue;
        }
        let rank = |s: &[u8]| match s {
            [0xc3, 0xb1, ..] => (b'n', 1, 2),
            _ => (s[0], 0, 1),
        };
        let ((xa, ta, la), (xb, tb, lb)) = (rank(a), rank(b));
        match (xa, ta).cmp(&(xb, tb)) {
            Ordering::Equal => (a, b) = (&a[la..], &b[lb..]),
            other => return other,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum By {
    #[serde(rename = "nombre")]
    Name,
    #[serde(rename = "tipo")]
    Kind,
    #[serde(rename = "tamaño")]
    Size,
    #[serde(rename = "fecha")]
    Date,
}

/// Posiciones de `entries` ya ordenadas, con las carpetas delante.
pub fn order(entries: &[Entry], by: By, descending: bool, keep: impl Fn(&Entry) -> bool) -> Vec<u32> {
    let mut out: Vec<u32> = (0..entries.len() as u32).filter(|i| keep(&entries[*i as usize])).collect();
    out.sort_by(|a, b| {
        let (a, b) = (&entries[*a as usize], &entries[*b as usize]);
        let main = match by {
            By::Name => Ordering::Equal,
            By::Kind => a.kind.name().cmp(b.kind.name()),
            By::Size => a.size.cmp(&b.size),
            By::Date => a.modified.cmp(&b.modified),
        };
        // El nombre exacto desempata, para que el orden no baile al releer.
        let main = main.then_with(|| natural(&a.key, &b.key)).then_with(|| a.name.cmp(&b.name));
        let main = if descending { main.reverse() } else { main };
        (b.kind == Kind::Folder).cmp(&(a.kind == Kind::Folder)).then(main)
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordena_como_lo_haria_una_persona() {
        let mut names = ["foto10", "Ñu", "foto2", "Ábaco", "nz", "oso", "foto02b", "abeto"].map(fold);
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["abaco", "abeto", "foto2", "foto02b", "foto10", "nz", "ñu", "oso"]);
    }

    #[test]
    fn muchos_a_la_vez_salen_todos_y_en_orden() {
        let dir = crate::test_dir("muchos");
        let paths: Vec<_> = (0..700).map(|n| dir.join(format!("{n}.txt"))).collect();
        paths.iter().for_each(|p| fs::write(p, "x").unwrap());
        fs::remove_file(&paths[300]).unwrap();
        let read: Vec<_> = read_all(paths.clone()).into_iter().map(|e| e.path).collect();
        let left: Vec<_> = paths.iter().filter(|p| **p != paths[300]).cloned().collect();
        assert_eq!(read, left);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn una_tuberia_con_nombre_de_foto_no_se_abre() {
        let dir = crate::test_dir("tuberia");
        let status = std::process::Command::new("mkfifo").arg(dir.join("falsa.jpg")).status().unwrap();
        assert!(status.success());
        std::os::unix::fs::symlink("/no/existe", dir.join("roto.jpg")).unwrap();
        let mut found: Vec<_> = fs::read_dir(&dir).unwrap().flatten().filter_map(|e| Entry::read(e.path())).collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(found.iter().map(|e| (&*e.name, e.kind)).collect::<Vec<_>>(), [
            ("falsa.jpg", Kind::Other),
            ("roto.jpg", Kind::Other)
        ]);
        fs::remove_dir_all(dir).unwrap();
    }
}
