//! Carpetas de red ya conectadas. Si un servidor deja de contestar, cualquier
//! consulta a un archivo suyo puede tardar minutos: la ventana nunca pregunta
//! directamente, y aquí se sabe qué es de red sin tocarla.

use crate::places::{self, all_mounts};
use anyhow::{Context as _, Result, bail};
use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{LazyLock, Mutex, RwLock, mpsc::channel},
    time::Duration,
};

/// Lo que la ventana espera como mucho a la red.
const PATIENCE: Duration = Duration::from_millis(300);

/// Dónde hay algo montado que puede dejar de contestar.
static MOUNTS: LazyLock<RwLock<Vec<PathBuf>>> = LazyLock::new(|| RwLock::new(mounts(&mountinfo())));
/// Lo que se ha conectado con GVfs, la última vez que se miró.
static SHARES: RwLock<Vec<Share>> = RwLock::new(vec![]);
/// Las que han dejado una pregunta sin contestar.
static SILENT: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

#[derive(Clone, Copy, PartialEq, Debug)]
enum By {
    /// Los escritorios: `smb://`, `sftp://`, teléfonos…
    Gvfs,
    /// Un programa del usuario, como `sshfs`.
    Fuse,
    /// El sistema: desconectarla es cosa del administrador.
    System,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Share {
    pub name: String,
    pub path: PathBuf,
    by: By,
}

impl Share {
    pub fn can_disconnect(&self) -> bool {
        self.by != By::System
    }

    pub fn disconnect(&self) -> Result<()> {
        let path = self.path.to_str().context("nombre raro")?;
        match self.by {
            By::System => bail!("la ha conectado el sistema"),
            By::Fuse => run(&["fusermount3", "-u", path]).map(drop),
            // Si no contesta, no hay nada que esperar de ella.
            By::Gvfs => match run(&["timeout", "15", "gio", "mount", "-u", path])? {
                true => Ok(()),
                false => run(&["timeout", "15", "gio", "mount", "-u", "-f", path])?.then_some(()).context("no contesta"),
            },
        }
    }
}

/// Devuelve `false` si se ha acabado el tiempo.
fn run(command: &[&str]) -> Result<bool> {
    let out = Command::new(command[0]).args(&command[1..]).env("LC_ALL", "C.UTF-8").output();
    let out = out.with_context(|| format!("falta el programa «{}»", command[0]))?;
    if out.status.code() == Some(124) {
        return Ok(false);
    }
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if said.contains("busy") {
            bail!("la está usando otro programa");
        }
        bail!("{said}");
    }
    Ok(true)
}

fn mountinfo() -> String {
    fs::read_to_string("/proc/self/mountinfo").unwrap_or_default()
}

fn gvfs() -> PathBuf {
    let user = || format!("/run/user/{}", rustix::process::getuid().as_raw()).into();
    std::env::var_os("XDG_RUNTIME_DIR").map_or_else(user, PathBuf::from).join("gvfs")
}

/// El tipo de lo montado, si depende de la red.
fn remote_kind(line: &str) -> Option<&str> {
    let kind = line.split_once(" - ")?.1.split(' ').next()?;
    const REMOTE: [&str; 17] = [
        "nfs", "nfs4", "cifs", "smb3", "9p", "ceph", "afs", "autofs", "fuse.sshfs", "fuse.rclone", "fuse.gvfsd-fuse", "fuse.davfs",
        "fuse.davfs2", "fuse.s3fs", "fuse.curlftpfs", "fuse.glusterfs", "fuse.smbnetfs",
    ];
    REMOTE.contains(&kind).then_some(kind)
}

pub fn mounts(info: &str) -> Vec<PathBuf> {
    let mut out: Vec<_> = info.lines().filter(|l| remote_kind(l).is_some()).flat_map(all_mounts).collect();
    out.push(gvfs());
    out
}

/// Las que ha montado el sistema o un programa suelto.
fn mounted(info: &str) -> Vec<Share> {
    let mut out: Vec<Share> = vec![];
    for line in info.lines() {
        let (Some(kind), Some(path)) = (remote_kind(line), all_mounts(line).pop()) else { continue };
        // Un `autofs` es solo el sitio donde aparecerá, y hay muchos del sistema.
        if (kind == "autofs" && !places::is_for_disks(&path)) || kind == "fuse.gvfsd-fuse" || out.iter().any(|s| s.path == path) {
            continue;
        }
        let name = path.file_name().map_or("/".into(), |n| n.to_string_lossy().into_owned());
        out.push(Share { name, path, by: if kind.starts_with("fuse.") { By::Fuse } else { By::System } });
    }
    out
}

/// Todas las conocidas. No pregunta nada a la red.
pub fn shares() -> Vec<Share> {
    let info = mountinfo();
    *MOUNTS.write().unwrap() = mounts(&info);
    let mut out = mounted(&info);
    out.extend(SHARES.read().unwrap().iter().cloned());
    out
}

/// Mira qué hay conectado con GVfs. Para otro hilo. Devuelve si ha cambiado.
pub fn look() -> bool {
    let list = fs::read_dir(gvfs()).into_iter().flatten().flatten();
    let mut found: Vec<_> = list.map(|e| Share { name: readable(&e.file_name().to_string_lossy()), path: e.path(), by: By::Gvfs }).collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    let mut known = SHARES.write().unwrap();
    let changed = *known != found;
    *known = found;
    changed
}

/// De `smb-share:server=nas,share=fotos` a «fotos en nas».
fn readable(name: &str) -> String {
    let Some((kind, rest)) = name.split_once(':') else { return name.into() };
    let get = |key: &str| {
        let value = rest.split(',').find_map(|part| part.strip_prefix(key)?.strip_prefix('='))?;
        // Van escritos como en una dirección.
        let path = places::from_uri(&format!("file:///{value}"))?;
        Some(path.to_string_lossy()[1..].to_string()).filter(|v| !v.is_empty())
    };
    match (kind, get("share"), get("server").or(get("host"))) {
        (_, Some(share), Some(server)) => format!("{share} en {server}"),
        ("mtp" | "gphoto2" | "afc", _, Some(device)) => device.replace('_', " "),
        (_, _, Some(server)) => get("user").map_or(server.clone(), |user| format!("{server} ({user})")),
        _ => name.into(),
    }
}

/// La carpeta de red en la que cae una ruta, siguiendo enlaces por el camino
/// pero sin preguntar nada una vez en ella.
pub fn share_of(path: &Path) -> Option<PathBuf> {
    let mounts = MOUNTS.read().unwrap();
    let gvfs = gvfs();
    let (mut at, mut left) = (PathBuf::from("/"), path.components().rev().map(own).collect::<Vec<_>>());
    let mut links = 0;
    while let Some(part) = left.pop() {
        match Path::new(&part).components().next() {
            Some(Component::ParentDir) => drop(at.pop()),
            Some(Component::Normal(name)) => at.push(name),
            _ => continue,
        }
        if at == gvfs {
            // Cada conexión falla por su cuenta.
            return Some(left.pop().map_or(at.clone(), |share| at.join(share)));
        }
        if let Some(mount) = mounts.iter().find(|m| **m == at) {
            return Some(mount.clone());
        }
        if let Ok(to) = fs::read_link(&at) {
            links += 1;
            if links > 40 {
                return None;
            }
            at.pop();
            if to.is_absolute() {
                at = "/".into();
            }
            left.extend(to.components().rev().map(own));
        }
    }
    None
}

fn own(part: Component) -> PathBuf {
    PathBuf::from(part.as_os_str())
}

pub fn is_remote(path: &Path) -> bool {
    share_of(path).is_some()
}

/// Pregunta algo de un archivo sin arriesgarse a parar la ventana. `None` si es
/// de red y no contesta.
pub fn ask<T: Send + 'static>(path: &Path, question: impl FnOnce(&Path) -> T + Send + 'static) -> Option<T> {
    let Some(share) = share_of(path) else { return Some(question(path)) };
    // Mientras haya una pregunta en el aire no se hacen más.
    if SILENT.lock().unwrap().contains(&share) {
        return None;
    }
    let (tx, rx) = channel();
    let (path, asked) = (path.to_path_buf(), share.clone());
    std::thread::spawn(move || {
        let answer = question(&path);
        let mut silent = SILENT.lock().unwrap();
        if tx.send(answer).is_err() {
            silent.remove(&asked);
        }
    });
    if let Ok(answer) = rx.recv_timeout(PATIENCE) {
        return Some(answer);
    }
    let mut silent = SILENT.lock().unwrap();
    // Con el cerrojo ya no puede estar contestando: o ha llegado, o es tarde.
    let answer = rx.try_recv().ok();
    if answer.is_none() {
        silent.insert(share);
    }
    drop(rx);
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn entiende_lo_conectado() {
        assert_eq!(readable("smb-share:server=nas.local,share=mis%20fotos"), "mis fotos en nas.local");
        assert_eq!(readable("sftp:host=equipo,user=ana"), "equipo (ana)");
        assert_eq!(readable("dav:host=nube.es,ssl=true,prefix=%2Fdav"), "nube.es");
        assert_eq!(readable("mtp:host=Google_Pixel_8"), "Google Pixel 8");
        assert_eq!((readable("raro"), readable("x:y")), ("raro".into(), "x:y".into()));
        let info = "1 0 0:1 / /mnt/nas rw shared:1 - autofs systemd-1 rw\n2 0 0:2 / /mnt/nas rw - nfs4 nas:/x rw\n\
                    3 0 0:3 / /home/ana/server rw - fuse.sshfs ana@s:/ rw\n4 0 0:4 / /run/user/1/doc rw - fuse.portal portal rw\n\
                    5 0 0:5 / /proc/sys/fs/binfmt_misc rw - autofs systemd-1 rw\n6 0 8:1 / /mnt/usb rw - fuseblk /dev/sdb1 rw\n\
                    7 0 0:7 / /home/ana/raro rw - fuse.otro x rw\n";
        let short: Vec<_> = mounted(info).into_iter().map(|s| (s.name, s.by)).collect();
        assert_eq!(short, [("nas".into(), By::System), ("server".into(), By::Fuse)]);
        let slow = mounts(info);
        assert!(["/mnt/nas", "/home/ana/server"].iter().all(|p| slow.contains(&p.into())));
        assert!(!["/mnt/usb", "/run/user/1/doc", "/home/ana/raro"].iter().any(|p| slow.contains(&p.into())));
    }

    #[test]
    fn sabe_que_es_de_red_sin_tocarla() {
        let dir = crate::test_dir("red").canonicalize().unwrap();
        fs::create_dir_all(dir.join("a/b")).unwrap();
        let share = gvfs().join("sftp:host=x");
        symlink(share.join("fotos"), dir.join("a/nas")).unwrap();
        symlink("../a/nas/2024", dir.join("a/enlace")).unwrap();
        symlink("bucle", dir.join("bucle")).unwrap();
        for path in [share.join("f"), dir.join("a/nas"), dir.join("a/nas/x/y"), dir.join("a/enlace/z"), dir.join("a/b/../nas")] {
            assert_eq!(share_of(&path).as_ref(), Some(&share), "{path:?}");
        }
        for path in [dir.join("a/b"), dir.join("bucle/x"), dir.join("no/existe"), "/".into()] {
            assert_eq!(share_of(&path), None, "{path:?}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn no_espera_a_quien_no_contesta() {
        let path = gvfs().join("sftp:host=mudo/x");
        assert_eq!(ask(&path, |_| 1), Some(1));
        let (free, blocked) = channel::<()>();
        let start = std::time::Instant::now();
        assert_eq!(ask(&path, move |_| blocked.recv().is_ok()), None);
        assert!(start.elapsed() < PATIENCE * 2);
        // Las siguientes ya ni esperan, y otro servidor contesta igual.
        let start = std::time::Instant::now();
        assert!((0..100).all(|_| ask(&path, |_| 1).is_none()));
        assert_eq!(ask(&gvfs().join("sftp:host=otro"), |_| 1), Some(1));
        assert!(start.elapsed() < PATIENCE / 2);
        // En cuanto contesta, vuelve a contar con él.
        drop(free);
        while ask(&path, |_| 1).is_none() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
