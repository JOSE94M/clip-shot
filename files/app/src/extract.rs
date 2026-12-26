//! Descomprimir con las herramientas del sistema. Se extrae en una carpeta
//! oculta al lado del archivo, fuera de la cual el núcleo no les deja escribir
//! nada, y solo si todo va bien pasa a su sitio sin pisar lo que haya.

use crate::{Waker, background, confine};
use anyhow::{Context as _, Result, bail, ensure};
use rustix::{
    fs::{CWD, RenameFlags, renameat_with},
    process::{Pid, Signal, kill_process_group},
};
use std::{
    fs::{self, File},
    io::{Read, Seek},
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::Receiver,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tool {
    /// Con la opción que dice cómo está comprimido, si lo está.
    Tar(&'static str),
    Seven,
    Rar,
    /// Un solo archivo, sin nombre dentro.
    Single(&'static str),
}

/// Por cómo acaba el nombre; las terminaciones dobles van antes.
const KINDS: [(&str, Tool); 16] = [
    (".tar.gz", Tool::Tar("-z")),
    (".tgz", Tool::Tar("-z")),
    (".tar.xz", Tool::Tar("-J")),
    (".txz", Tool::Tar("-J")),
    (".tar.bz2", Tool::Tar("-j")),
    (".tbz2", Tool::Tar("-j")),
    (".tar.zst", Tool::Tar("--zstd")),
    (".tzst", Tool::Tar("--zstd")),
    (".tar", Tool::Tar("")),
    (".zip", Tool::Seven),
    (".7z", Tool::Seven),
    (".rar", Tool::Rar),
    (".gz", Tool::Single("gzip")),
    (".xz", Tool::Single("xz")),
    (".bz2", Tool::Single("bzip2")),
    (".zst", Tool::Single("zstd")),
];

/// Cómo se extrae y el nombre sin la terminación.
fn kind(path: &Path) -> Option<(Tool, String)> {
    let name = path.file_name()?.to_string_lossy();
    let lower = name.to_lowercase();
    let (end, tool) = KINDS.iter().find(|(end, _)| lower.ends_with(end) && lower.len() > end.len())?;
    // Las terminaciones son ASCII: pasar a minúsculas no las cambia de largo.
    Some((*tool, name.get(..name.len() - end.len())?.to_string()))
}

pub fn can(path: &Path) -> bool {
    kind(path).is_some()
}

/// Algo que se está extrayendo o comprimiendo.
pub struct Extraction {
    /// Lo que lee y dónde escribe.
    pub paths: Vec<PathBuf>,
    pub title: String,
    /// Qué decir al acabar: «Extraído en».
    pub verb: &'static str,
    /// En tanto por mil.
    done: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    result: Receiver<Result<PathBuf>>,
    started: Instant,
}

impl Extraction {
    pub fn start(path: PathBuf, waker: &Waker) -> Self {
        let title = format!("Extrayendo «{}»", path.file_name().unwrap_or_default().to_string_lossy());
        Self::new(vec![path.clone()], title, "Extraído en", waker, move |done, cancel| extract(&path, done, cancel))
    }

    pub fn new(
        paths: Vec<PathBuf>,
        title: String,
        verb: &'static str,
        waker: &Waker,
        work: impl FnOnce(&AtomicU32, &AtomicBool) -> Result<PathBuf> + Send + 'static,
    ) -> Self {
        let (done, cancel) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(false)));
        let (part, stop) = (done.clone(), cancel.clone());
        let result = background(waker, move || work(&part, &stop));
        Self { paths, title, verb, done, cancel, result, started: Instant::now() }
    }

    pub fn fraction(&self) -> f32 {
        self.done.load(Ordering::Relaxed) as f32 / 1000.0
    }

    pub fn is_shown(&self) -> bool {
        self.started.elapsed() > Duration::from_millis(300)
    }

    pub fn is_recent(&self) -> bool {
        self.started.elapsed() < Duration::from_secs(5)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Lo que ha salido, una vez. `None` dentro si se ha parado.
    pub fn finished(&self) -> Option<Result<Option<PathBuf>>> {
        let result = self.result.try_recv().ok()?;
        Some(if result.is_err() && self.cancel.load(Ordering::Relaxed) { Ok(None) } else { result.map(Some) })
    }

    /// Espera a que recoja, hasta `limit`.
    pub fn wait(&self, limit: Instant) {
        let _ = self.result.recv_timeout(limit.saturating_duration_since(Instant::now()));
    }
}

fn extract(path: &Path, done: &AtomicU32, cancel: &AtomicBool) -> Result<PathBuf> {
    let (tool, stem) = kind(path).context("No se sabe extraer este tipo de archivo")?;
    let path = path.canonicalize().context("El archivo ya no existe")?;
    let dir = path.parent().context("El archivo no está en ninguna carpeta")?;
    beside(dir, ".extrayendo", |temp| {
        run(tool, &path, &stem, temp, done, cancel)?;
        place(temp, dir, &stem)
    })
}

/// Trabaja en una carpeta oculta dentro de `dir`, que después no queda.
pub fn beside<T>(dir: &Path, name: &str, work: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    let temp = free(|n| {
        let temp = dir.join(format!("{name}-{}-{n}", std::process::id()));
        fs::create_dir(&temp).map(|_| temp)
    })
    .context("No se puede escribir en esta carpeta")?;
    let result = work(&temp);
    if temp.exists() && fs::remove_dir_all(&temp).is_err() {
        // Puede traer carpetas en las que ni su dueño puede escribir.
        open_up(&temp);
        let _ = fs::remove_dir_all(&temp);
    }
    result
}

/// Prueba con 1, 2, 3… mientras el nombre esté cogido.
fn free<T>(mut try_name: impl FnMut(u32) -> std::io::Result<T>) -> std::io::Result<T> {
    let mut n = 1;
    loop {
        match try_name(n) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 10_000 => n += 1,
            other => return other,
        }
    }
}

fn run(tool: Tool, path: &Path, stem: &str, temp: &Path, done: &AtomicU32, cancel: &AtomicBool) -> Result<()> {
    let mut file = File::open(path).context("No tienes permiso para leerlo")?;
    let size = file.metadata()?.len().max(1);
    let (name, package) = match tool {
        Tool::Tar(_) => ("tar", "tar"),
        Tool::Seven => ("7z", "7zip"),
        Tool::Rar => ("unrar", "unrar"),
        Tool::Single(name) => (name, name),
    };
    let mut command = Command::new(name);
    // Leen de aquí mismo: por dónde va la lectura es por dónde va el trabajo.
    let mut talks = false;
    match tool {
        Tool::Tar(how) => {
            command.args(["-x", "-f", "-"]).args(Some(how).filter(|h| !h.is_empty())).stdin(file.try_clone()?);
        }
        Tool::Single(_) => {
            let out = File::create_new(temp.join(stem))?;
            command.arg("-dc").stdin(file.try_clone()?).stdout(out);
        }
        // Estas saltan por el archivo, pero dicen el tanto por ciento. Sin
        // contraseña, que si no la pedirían por una terminal que no hay, y con
        // los enlaces como `../a`: a través de ellos tampoco se sale de aquí.
        Tool::Seven => {
            command.args(["x", "-y", "-p", "-bsp1", "-bso0", "-spd", "-snld", "--"]).arg(path).stdin(Stdio::null()).stdout(Stdio::piped());
            talks = true;
        }
        Tool::Rar => {
            command.args(["x", "-y", "-cfg-", "-p-", "--"]).arg(path).arg("./").stdin(Stdio::null()).stdout(Stdio::piped());
            talks = true;
        }
    }
    if matches!(tool, Tool::Tar(_)) {
        command.stdout(Stdio::null());
    }
    command.current_dir(temp);
    let child = match launch(command, temp)? {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!("Falta el programa «{name}». Se instala con: sudo apt install {package}"),
        other => other.with_context(|| format!("No se pudo abrir «{name}»"))?,
    };

    let hear = |text: &str| {
        if let Some(part) = percent(text) {
            done.store(part * 10, Ordering::Relaxed);
        }
    };
    let (status, said) = watch(child, cancel, hear, || {
        if !talks && let Ok(at) = file.stream_position() {
            done.store((at * 1000 / size).min(1000) as u32, Ordering::Relaxed);
        }
    })?;
    // 7z acaba con 1 si solo hay avisos.
    if status.success() || (tool == Tool::Seven && status.code() == Some(1)) {
        return Ok(());
    }
    let lower = said.to_lowercase();
    if lower.contains("password") || lower.contains("encrypted") {
        bail!("Tiene contraseña, y eso todavía no se puede extraer desde aquí");
    }
    if lower.contains("dangerous link") {
        bail!("Tiene enlaces a sitios de fuera y no se puede extraer entero");
    }
    if lower.contains("no space left") {
        bail!("No queda sitio en el disco");
    }
    let why = said.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no dice por qué");
    bail!("El archivo está dañado o no se puede extraer ({name}: {why})");
}

/// Lanza la orden sin que pueda escribir fuera de `temp`.
pub fn launch(mut command: Command, temp: &Path) -> Result<std::io::Result<Child>> {
    command.stderr(Stdio::piped()).env("LC_ALL", "C.UTF-8").process_group(0);
    confine::writing_in(command, temp)
}

/// Espera a que acabe o a que se pare. `hear` recibe lo que dice, y `each` se
/// llama cada poco. Devuelve cómo ha acabado y de qué se ha quejado.
pub fn watch(mut child: Child, cancel: &AtomicBool, hear: impl FnMut(&str) + Send, mut each: impl FnMut()) -> Result<(ExitStatus, String)> {
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let ended = std::thread::scope(|s| {
        if let Some(out) = out {
            s.spawn(move || listen(out, hear));
        }
        let said = s.spawn(move || {
            let mut said = String::new();
            if let Some(err) = err {
                listen(err, |text| {
                    // Con lo primero basta para saber qué ha pasado.
                    if said.len() < 4096 {
                        said.push_str(text);
                    }
                });
            }
            said
        });
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if cancel.load(Ordering::Relaxed) {
                // Con lo que haya abierto por su cuenta, como el gzip de tar.
                kill(&mut child);
                break child.wait()?;
            }
            each();
            std::thread::sleep(Duration::from_millis(20));
        };
        anyhow::Ok((status, said.join().unwrap_or_default()))
    })?;
    ensure!(!cancel.load(Ordering::Relaxed), "Se ha parado");
    Ok(ended)
}

fn kill(child: &mut Child) {
    if let Some(group) = i32::try_from(child.id()).ok().and_then(Pid::from_raw) {
        let _ = kill_process_group(group, Signal::KILL);
    }
    let _ = child.kill();
}

fn listen(mut from: impl Read, mut hear: impl FnMut(&str)) {
    let mut chunk = [0; 4096];
    while let Ok(n @ 1..) = from.read(&mut chunk) {
        hear(&String::from_utf8_lossy(&chunk[..n]));
    }
}

/// El último «37%» de un texto.
pub fn percent(text: &str) -> Option<u32> {
    let before = &text[..text.rfind('%')?];
    let start = before.rfind(|c: char| !c.is_ascii_digit()).map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8));
    before[start..].parse().ok().filter(|p| *p <= 100)
}

/// Pasa lo hecho a su sitio: tal cual si es una sola cosa, o en una carpeta
/// con el nombre del archivo.
pub fn place(temp: &Path, dir: &Path, stem: &str) -> Result<PathBuf> {
    let mut entries = fs::read_dir(temp)?.flatten();
    let first = entries.next().context("El archivo está vacío")?;
    let (from, name) = match entries.next() {
        None => (first.path(), first.file_name().to_string_lossy().into_owned()),
        Some(_) => (temp.to_path_buf(), stem.to_string()),
    };
    let meta = fs::symlink_metadata(&from)?;
    if meta.is_dir() {
        // Para cambiarla de sitio hay que poder escribir en ella.
        fs::set_permissions(&from, fs::Permissions::from_mode(meta.permissions().mode() | 0o700))?;
    }
    let (base, end) = match name.rfind('.').filter(|i| *i > 0 && !meta.is_dir()) {
        Some(i) => name.split_at(i),
        None => (&*name, ""),
    };
    free(|n| {
        // El nombre de dentro, sin tocar, puede no ser UTF-8.
        let to = match n {
            1 if from != temp => dir.join(from.file_name().unwrap_or_default()),
            1 => dir.join(stem),
            n => dir.join(format!("{base} ({n}){end}")),
        };
        match renameat_with(CWD, &from, CWD, &to, RenameFlags::NOREPLACE) {
            // Hay discos que no saben hacerlo de una vez.
            Err(rustix::io::Errno::INVAL | rustix::io::Errno::NOTSUP) if fs::symlink_metadata(&to).is_err() => fs::rename(&from, &to)?,
            Err(rustix::io::Errno::INVAL | rustix::io::Errno::NOTSUP) => return Err(std::io::ErrorKind::AlreadyExists.into()),
            other => other?,
        }
        Ok(to)
    })
    .context("No se ha podido dejar en su sitio")
}

fn open_up(dir: &Path) {
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            open_up(&entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(dir: &Path, script: &str) {
        let status = Command::new("bash").args(["-ec", script]).current_dir(dir).stdout(Stdio::null()).status().unwrap();
        assert!(status.success(), "{script}");
    }

    fn run_on(path: &Path) -> Result<PathBuf> {
        extract(path, &AtomicU32::new(0), &AtomicBool::new(false))
    }

    /// Lo que hay en una carpeta, también lo oculto.
    fn names(dir: &Path) -> Vec<String> {
        let mut out: Vec<_> = fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        out.sort();
        out
    }

    #[test]
    fn extrae_cada_tipo_en_su_sitio_y_sin_pisar_nada() {
        let dir = crate::test_dir("extraer");
        shell(
            &dir,
            "mkdir -p una/dentro; echo uno > una/a.txt; echo dos > 'una/dentro/ñ b.txt'; chmod 755 una/a.txt; echo tres > suelto.txt
             for z in z:tar.gz J:tar.xz j:tar.bz2; do tar -c${z%%:*}f carpeta.${z##*:} una; done; tar -cf carpeta.tar una; tar -c --zstd -f carpeta.tar.zst una
             7z a -bso0 carpeta.zip una; 7z a -bso0 carpeta.7z una; 7z a -bso0 varios.zip una suelto.txt; gzip -k suelto.txt; rm -r una",
        );
        let before = names(&dir);
        for end in ["tar", "tar.gz", "tar.xz", "tar.bz2", "tar.zst", "zip", "7z"] {
            let made = run_on(&dir.join(format!("carpeta.{end}"))).unwrap();
            assert_eq!(made, dir.join("una"), "{end}");
            assert_eq!(fs::read_to_string(made.join("dentro/ñ b.txt")).unwrap(), "dos\n");
            assert_eq!(fs::metadata(made.join("a.txt")).unwrap().permissions().mode() & 0o777, 0o755, "{end}");
            fs::remove_dir_all(made).unwrap();
        }
        let made = run_on(&dir.join("varios.zip")).unwrap();
        assert_eq!((made.file_name().unwrap().to_str(), names(&made)), (Some("varios"), vec!["suelto.txt".into(), "una".into()]));
        assert_eq!(run_on(&dir.join("varios.zip")).unwrap(), dir.join("varios (2)"));
        assert_eq!(run_on(&dir.join("suelto.txt.gz")).unwrap(), dir.join("suelto (2).txt"));
        assert_eq!(names(&dir).len(), before.len() + 3);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nada_sale_de_su_carpeta() {
        let dir = crate::test_dir("extraer-malo");
        fs::create_dir(dir.join("dentro")).unwrap();
        shell(
            &dir,
            "echo mio > victima.txt
             python3 -I - <<'P'
import tarfile, zipfile, io, stat
def add(t, name, data=None, link=None):
    i = tarfile.TarInfo(name)
    if link: i.type, i.linkname = tarfile.SYMTYPE, link
    else: i.size = len(data)
    t.addfile(i, io.BytesIO(data) if data else None)
with tarfile.open('dentro/sube.tar', 'w') as t: add(t, '../victima.txt', b'malo'); add(t, 'x', b'x')
with tarfile.open('dentro/enlace.tar', 'w') as t: add(t, 'e', link='../..'); add(t, 'e/victima.txt', b'malo')
with zipfile.ZipFile('dentro/sube.zip', 'w') as z: z.writestr('../../victima.txt', 'malo'); z.writestr('../victima.txt', 'malo')
with zipfile.ZipFile('dentro/enlace.zip', 'w') as z:
    i = zipfile.ZipInfo('e'); i.create_system = 3; i.external_attr = (stat.S_IFLNK | 0o777) << 16
    z.writestr(i, '../..'); z.writestr('e/victima.txt', 'malo')
P",
        );
        for name in ["sube.tar", "enlace.tar", "sube.zip", "enlace.zip"] {
            let _ = run_on(&dir.join("dentro").join(name));
            assert_eq!(fs::read_to_string(dir.join("victima.txt")).unwrap(), "mio\n", "{name}");
            assert_eq!(names(&dir), ["dentro", "victima.txt"], "{name}");
        }
        // Y aunque la herramienta quisiera, el núcleo no la deja.
        let inside = dir.join("dentro");
        let mut command = Command::new("bash");
        command.args(["-c", "echo bien > a; echo malo > ../victima.txt; rm ../victima.txt; echo x > /dev/null"]).current_dir(&inside).stderr(Stdio::null());
        assert!(confine::writing_in(command, &inside).unwrap().unwrap().wait().unwrap().success());
        assert_eq!(fs::read_to_string(dir.join("victima.txt")).unwrap(), "mio\n");
        assert_eq!(fs::read_to_string(inside.join("a")).unwrap(), "bien\n");
        // El límite era solo para ella.
        fs::write(dir.join("otro.txt"), "x").unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn si_falla_o_se_para_no_deja_nada() {
        let dir = crate::test_dir("extraer-fallo");
        shell(
            &dir,
            "mkdir una; echo hola > una/a.txt; 7z a -bso0 -psecreta clave.zip una; 7z a -bso0 -mhe -psecreta clave.7z una
             head -c 40000000 /dev/urandom > una/grande; tar -czf grande.tar.gz una; head -c 9000000 grande.tar.gz > roto.tar.gz
             mkdir una/fija; echo x > una/fija/x; chmod 555 una/fija; tar -cf fija.tar una/fija una/a.txt; head -c 1300 fija.tar > fija-rota.tar
             chmod 755 una/fija; rm -r una; echo nada > falso.zip; : > vacio.tar",
        );
        let before = names(&dir);
        let why = |name: &str| run_on(&dir.join(name)).unwrap_err().to_string();
        assert!(why("clave.zip").contains("contraseña") && why("clave.7z").contains("contraseña"));
        for name in ["roto.tar.gz", "fija-rota.tar", "falso.zip"] {
            assert!(why(name).contains("dañado"), "{}", why(name));
        }
        assert!(run_on(&dir.join("vacio.tar")).is_err());
        assert_eq!(names(&dir), before);
        // A medio camino: avanza, se para enseguida y recoge.
        let extraction = Extraction::start(dir.join("grande.tar.gz"), &Waker::default());
        let start = Instant::now();
        while extraction.fraction() < 0.05 && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(1));
        }
        extraction.cancel();
        let result = loop {
            if let Some(result) = extraction.finished() {
                break result;
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        assert!(matches!(result, Ok(None)), "{result:?}");
        assert_eq!(names(&dir), before);
        // Una carpeta en la que ni su dueño puede escribir también llega a su sitio.
        let made = run_on(&dir.join("fija.tar")).unwrap();
        assert_eq!(names(&made), ["a.txt", "fija"]);
        open_up(&made);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reconoce_los_nombres_y_el_avance() {
        let of = |name: &str| kind(Path::new(name)).map(|(_, stem)| stem);
        assert_eq!(of("/a/Fotos.TAR.GZ").as_deref(), Some("Fotos"));
        assert_eq!((of("a.b.zip").as_deref(), of(".zip"), of("ñ.txt")), (Some("a.b"), None, None));
        assert_eq!((percent("  7%\u{8}\u{8} 42% 3 - ñ"), percent("nada"), percent("ñ100%")), (Some(42), None, Some(100)));
    }

    /// Hace falta uno: `RAR=/ruta/a.rar`. Así se ve también que `unrar` no toma
    /// esa variable por sus opciones, que es lo que hace por su cuenta.
    #[test]
    #[ignore]
    fn extrae_un_rar() {
        let Ok(rar) = std::env::var("RAR") else { return };
        let dir = crate::test_dir("extraer-rar");
        fs::copy(rar, dir.join("a.rar")).unwrap();
        let made = run_on(&dir.join("a.rar")).unwrap();
        println!("{} {:?}", made.display(), if made.is_dir() { names(&made) } else { vec![] });
        assert_eq!(names(&dir).len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }
}
