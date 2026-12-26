//! Comprimir con las herramientas del sistema. Antes se comprueba que todo
//! cabe tal cual: `7z` cambia nombres y se salta archivos casi sin decirlo. Se
//! hace en una carpeta oculta y solo pasa a su sitio si está completo.

use crate::{
    Waker,
    extract::{self, Extraction},
    open,
};
use anyhow::{Context as _, Result, bail, ensure};
use rustix::fs::{Access, access};
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Zip,
    TarGz,
    Seven,
}

impl Format {
    pub const ALL: [Self; 3] = [Self::Zip, Self::TarGz, Self::Seven];

    pub fn end(self) -> &'static str {
        match self {
            Self::Zip => ".zip",
            Self::TarGz => ".tar.gz",
            Self::Seven => ".7z",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Zip => "Se abre en cualquier equipo.",
            Self::TarGz => "Guarda todo como está en Linux: permisos, enlaces y cualquier nombre.",
            Self::Seven => "El que menos ocupa. Tarda más.",
        }
    }
}

/// Mete `paths` en `to`, que no existe. Si aparece antes de acabar, no se pisa.
pub fn start(paths: Vec<PathBuf>, to: PathBuf, format: Format, waker: &Waker) -> Extraction {
    let title = format!("Comprimiendo en «{}»", to.file_name().unwrap_or_default().to_string_lossy());
    let touched = paths.iter().chain([&to]).cloned().collect();
    Extraction::new(touched, title, "Comprimido en", waker, move |done, cancel| pack(&paths, &to, format, done, cancel))
}

fn pack(paths: &[PathBuf], to: &Path, format: Format, done: &AtomicU32, cancel: &AtomicBool) -> Result<PathBuf> {
    let (base, names) = relative(paths)?;
    let bytes = check(&base, paths, format, cancel)?;
    let dir = to.parent().context("No se sabe dónde dejarlo")?;
    extract::beside(dir, ".comprimiendo", |temp| {
        let out = temp.join(to.file_name().context("Falta el nombre")?);
        run(&base, &names, &out, format, bytes, done, cancel)?;
        fs::File::open(&out)?.sync_all()?;
        extract::place(temp, dir, "")
    })
}

/// La carpeta que lo contiene todo y cada ruta vista desde ella. Lo que ya va
/// dentro de otra cosa elegida no se repite.
fn relative(paths: &[PathBuf]) -> Result<(PathBuf, Vec<PathBuf>)> {
    let inside = |p: &&PathBuf| !paths.iter().any(|o| o != *p && p.starts_with(o));
    let kept: Vec<_> = paths.iter().filter(inside).collect();
    let mut base = kept.first().and_then(|p| p.parent()).context("No hay nada que comprimir")?;
    while !kept.iter().all(|p| p.parent().is_some_and(|up| up.starts_with(base))) {
        base = base.parent().context("No hay nada que comprimir")?;
    }
    let names = kept.iter().filter_map(|p| p.strip_prefix(base).ok()).map(Path::to_path_buf).collect();
    Ok((base.to_path_buf(), names))
}

/// Lo que ocupa todo, o qué es lo que no se puede guardar.
fn check(base: &Path, paths: &[PathBuf], format: Format, cancel: &AtomicBool) -> Result<u64> {
    let (mut bytes, mut pending) = (0, paths.to_vec());
    while let Some(path) = pending.pop() {
        ensure!(!cancel.load(Ordering::Relaxed), "Se ha parado");
        let name = path.file_name().unwrap_or_default();
        let shown = name.to_string_lossy();
        let unreadable = |e: io::Error| match e.kind() {
            io::ErrorKind::NotFound => format!("«{shown}» ya no existe"),
            _ => format!("No se puede leer «{shown}»"),
        };
        if format != Format::TarGz && name.to_str().is_none_or(|n| n.contains(char::is_control)) {
            bail!("El nombre de «{}» tiene letras que solo caben en un .tar.gz", shown.replace(char::is_control, "�"));
        }
        let meta = fs::symlink_metadata(&path).with_context(|| format!("No se puede leer «{shown}»"))?;
        // Cada cosa lleva también su cabecera.
        bytes += 512;
        if meta.is_dir() {
            for entry in fs::read_dir(&path).map_err(|e| anyhow::anyhow!(unreadable(e)))? {
                pending.push(entry?.path());
            }
        } else if meta.is_file() {
            access(&path, Access::READ_OK).map_err(|e| anyhow::anyhow!(unreadable(e.into())))?;
            bytes += meta.len();
        } else if meta.is_symlink() {
            // `7z` los guarda, pero al extraer no los pone.
            if format != Format::TarGz && leaves(base, &path, &fs::read_link(&path)?) {
                bail!("«{shown}» es un enlace a algo de fuera y solo se conserva en un .tar.gz");
            }
        } else {
            // Leer un canal puede no acabar nunca.
            bail!("«{shown}» no es un archivo normal y no se puede comprimir");
        }
    }
    Ok(bytes.max(1))
}

/// Si un enlace lleva fuera de `base`.
fn leaves(base: &Path, link: &Path, target: &Path) -> bool {
    let mut depth = link.strip_prefix(base).map_or(0, |p| p.components().count() - 1);
    for part in target.components() {
        match part {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir if depth > 0 => depth -= 1,
            _ => return true,
        }
    }
    false
}

fn run(base: &Path, names: &[PathBuf], out: &Path, format: Format, bytes: u64, done: &AtomicU32, cancel: &AtomicBool) -> Result<()> {
    let (name, package) = if format == Format::TarGz { ("tar", "tar") } else { ("7z", "7zip") };
    ensure!(open::find_program(name).is_some(), "Falta el programa «{name}». Se instala con: sudo apt install {package}");
    // Usa todo el procesador, pero solo el que no necesite nadie más.
    let mut command = Command::new("nice");
    command.arg(name);
    if format == Format::TarGz {
        // Un punto por cada 100 bloques de 10 KiB: así se sabe por dónde va.
        let gzip = if open::find_program("pigz").is_some() { "pigz" } else { "gzip" };
        command.args(["-c", "--no-unquote", "-I", gzip, "--checkpoint=100", "--checkpoint-action=dot", "-f"]).arg(out).arg("--").args(names);
    } else {
        // Los enlaces, como enlaces; los nombres, sin interpretar.
        command.args(["a", "-snl", "-spd", "-bsp1", "-bso0"]);
        command.args(if format == Format::Zip { &["-tzip", "-mcu=on"][..] } else { &["-t7z"] });
        command.arg("--").arg(out).args(names.iter().map(|n| Path::new(".").join(n)));
    }
    command.current_dir(base).stdin(Stdio::null()).stdout(Stdio::piped());
    let temp = out.parent().context("ruta sin carpeta")?;
    let child = extract::launch(command, temp)?.with_context(|| format!("No se pudo abrir «{name}»"))?;
    let mut dots = 0;
    let hear = |text: &str| {
        let part = if format == Format::TarGz {
            dots += text.matches('.').count() as u64;
            Some((dots * 1_024_000 * 1000 / bytes).min(990) as u32)
        } else {
            extract::percent(text).map(|p| p * 10)
        };
        if let Some(part) = part {
            done.store(part, Ordering::Relaxed);
        }
    };
    let (status, said) = extract::watch(child, cancel, hear, || {})?;
    // Aquí un aviso también es un fallo: quiere decir que falta algo.
    if status.success() {
        return Ok(());
    }
    if said.to_lowercase().contains("no space left") {
        bail!("No queda sitio en el disco");
    }
    if said.contains("file changed as we read it") {
        bail!("Algo ha cambiado mientras se comprimía. Vuelve a intentarlo");
    }
    let why = said.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no dice por qué");
    bail!("No se ha podido comprimir ({name}: {why})");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        ffi::OsStr,
        os::unix::{ffi::OsStrExt, fs::{PermissionsExt, symlink}},
        time::{Duration, Instant},
    };

    fn run_on(paths: &[PathBuf], to: &Path, format: Format) -> Result<PathBuf> {
        pack(paths, to, format, &AtomicU32::new(0), &AtomicBool::new(false))
    }

    /// Todo lo que hay dentro: ruta, permisos y contenido o destino del enlace.
    fn tree(dir: &Path) -> Vec<(PathBuf, u32, Vec<u8>)> {
        let (mut out, mut pending) = (vec![], vec![dir.to_path_buf()]);
        while let Some(path) = pending.pop() {
            let meta = fs::symlink_metadata(&path).unwrap();
            let data = if meta.is_dir() {
                pending.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
                vec![]
            } else if meta.is_symlink() {
                fs::read_link(&path).unwrap().into_os_string().as_encoded_bytes().to_vec()
            } else {
                fs::read(&path).unwrap()
            };
            out.push((path.strip_prefix(dir).unwrap().to_path_buf(), meta.permissions().mode(), data));
        }
        out.sort();
        out
    }

    #[test]
    fn lo_comprimido_vuelve_igual() {
        let dir = crate::test_dir("comprimir");
        let from = dir.join("cosas");
        fs::create_dir_all(from.join("d/vacía")).unwrap();
        for name in ["-raro", "@lista", "con*", "conX", "a:b", " esp ", "ñ á.txt", ".oculto", "$HOME", "a\\b", "d/x.sh", "d/q?"] {
            fs::write(from.join(name), format!("dentro de {name}")).unwrap();
        }
        fs::write(from.join("d/grande"), vec![7; 3_000_000]).unwrap();
        fs::set_permissions(from.join("d/x.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        for (to, link) in [("x.sh", "d/enlace"), ("../con*", "d/arriba"), (".", "d/bucle"), ("no-existe", "roto"), ("d/../d/x.sh", "vuelta")] {
            symlink(to, from.join(link)).unwrap();
        }
        let before = tree(&from);
        let paths: Vec<_> = fs::read_dir(&from).unwrap().map(|e| e.unwrap().path()).collect();
        for format in Format::ALL {
            let to = dir.join(format!("-Mi copia: 1{}", format.end()));
            assert_eq!(run_on(&paths, &to, format).unwrap(), to);
            let made = Extraction::start(to.clone(), &Waker::default());
            let made = loop {
                if let Some(result) = made.finished() {
                    break result.unwrap().unwrap();
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            assert_eq!(tree(&made), before, "{format:?}");
            fs::remove_dir_all(made).unwrap();
        }
        // Lo que solo cabe en uno se dice, y en ese vuelve igual.
        for bad in [OsStr::new("dos\nlíneas"), OsStr::from_bytes(b"mal\xff")] {
            fs::write(from.join(bad), "x").unwrap();
            for format in [Format::Zip, Format::Seven] {
                let e = run_on(std::slice::from_ref(&from), &dir.join("no"), format).unwrap_err().to_string();
                assert!(e.contains(".tar.gz"), "{e}");
            }
            let to = run_on(std::slice::from_ref(&from), &dir.join("raro.tar.gz"), Format::TarGz).unwrap();
            let list = Command::new("tar").arg("--quoting-style=literal").arg("-tzf").arg(&to).output().unwrap().stdout;
            assert!(list.windows(bad.len()).any(|w| w == bad.as_bytes()));
            fs::remove_file(to).unwrap();
            fs::remove_file(from.join(bad)).unwrap();
        }
        for to in ["/etc/hostname", "../../x"] {
            let link = from.join("fuera");
            symlink(to, &link).unwrap();
            for format in [Format::Zip, Format::Seven] {
                let e = run_on(std::slice::from_ref(&from), &dir.join("no"), format).unwrap_err().to_string();
                assert!(e.contains("«fuera» es un enlace"), "{e}");
            }
            fs::remove_file(run_on(std::slice::from_ref(&from), &dir.join("raro.tar.gz"), Format::TarGz).unwrap()).unwrap();
            fs::remove_file(link).unwrap();
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 4, "sin restos");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn si_no_cabe_todo_no_deja_nada() {
        let dir = crate::test_dir("comprimir-fallo");
        let from = dir.join("cosas");
        fs::create_dir_all(&from).unwrap();
        fs::write(from.join("a"), "a").unwrap();
        fs::write(from.join("cerrado"), "x").unwrap();
        fs::set_permissions(from.join("cerrado"), fs::Permissions::from_mode(0o000)).unwrap();
        let why = |path: &Path, format| run_on(&[path.to_path_buf()], &dir.join("no.x"), format).unwrap_err().to_string();
        for format in Format::ALL {
            assert_eq!(why(&from, format), "No se puede leer «cerrado»");
        }
        fs::remove_file(from.join("cerrado")).unwrap();
        assert!(Command::new("mkfifo").arg(from.join("canal")).status().unwrap().success());
        for format in Format::ALL {
            assert!(why(&from, format).contains("«canal» no es un archivo normal"));
        }
        fs::remove_file(from.join("canal")).unwrap();
        assert!(why(&dir.join("nada"), Format::Zip).contains("«nada»"));
        // Aunque algo se escape a la primera mirada, un aviso de 7z o tar es un fallo.
        for (format, name) in [(Format::Zip, "x.zip"), (Format::TarGz, "x.tar.gz")] {
            let out = dir.join(name);
            assert!(run(&dir, &["cosas".into(), "falta".into()], &out, format, 1, &AtomicU32::new(0), &AtomicBool::new(false)).is_err());
            let _ = fs::remove_file(out);
        }
        // Lo que haya con ese nombre no se pisa.
        fs::write(dir.join("ya.zip"), "mío").unwrap();
        assert_eq!(run_on(std::slice::from_ref(&from), &dir.join("ya.zip"), Format::Zip).unwrap(), dir.join("ya (2).zip"));
        assert_eq!(fs::read_to_string(dir.join("ya.zip")).unwrap(), "mío");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn se_para_y_recoge() {
        let dir = crate::test_dir("comprimir-parar");
        let mut data = vec![0u8; 60 << 20];
        io::Read::read_exact(&mut fs::File::open("/dev/urandom").unwrap(), &mut data).unwrap();
        fs::write(dir.join("grande"), data).unwrap();
        for format in Format::ALL {
            let work = start(vec![dir.join("grande")], dir.join("g").with_extension(&format.end()[1..]), format, &Waker::default());
            let begin = Instant::now();
            while work.fraction() < 0.05 && begin.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(work.fraction() < 1.0, "{format:?}");
            work.cancel();
            let asked = Instant::now();
            let result = loop {
                if let Some(result) = work.finished() {
                    break result;
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            assert!(matches!(result, Ok(None)), "{format:?} {result:?}");
            assert!(asked.elapsed() < Duration::from_millis(500), "{format:?}");
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "{format:?}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rutas_de_varias_carpetas() {
        let of = |paths: &[&str]| relative(&paths.iter().map(PathBuf::from).collect::<Vec<_>>()).unwrap();
        let list = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert_eq!(of(&["/a/b/1", "/a/b/2"]), ("/a/b".into(), list(&["1", "2"])));
        // Con el mismo nombre en dos sitios, y uno dentro de otro.
        assert_eq!(of(&["/a/b/1", "/a/c/1", "/a/c", "/a/bc"]), ("/a".into(), list(&["b/1", "c", "bc"])));
        assert_eq!(of(&["/a", "/b/c"]), ("/".into(), list(&["a", "b/c"])));
        assert!(relative(&["/".into()]).is_err());
    }
}
