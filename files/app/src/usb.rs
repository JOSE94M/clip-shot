//! Discos que se pueden quitar. Cuáles hay lo cuenta el núcleo; montarlos y
//! expulsarlos se le pide a UDisks2, como hacen los escritorios.

use crate::{places, view::size};
use anyhow::{Context as _, Result, bail};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

#[derive(Clone, PartialEq, Debug)]
pub struct Volume {
    pub name: String,
    /// Como lo llama el núcleo: `sdb1`.
    device: String,
    /// La partición cifrada en la que está, si lo está.
    locked_in: Option<String>,
    /// El disco entero: `sdb`.
    drive: String,
    /// Cortarle la corriente al expulsarlo. A un lector de tarjetas que va
    /// dentro del equipo, no: no volvería hasta reiniciar.
    power: bool,
    pub mount: Option<PathBuf>,
}

#[cfg(test)]
impl Volume {
    /// Uno que no existe para UDisks2.
    pub fn fake(name: &str, mount: Option<PathBuf>) -> Self {
        Self { name: name.into(), device: "noexiste9".into(), locked_in: None, drive: "noexiste".into(), power: false, mount }
    }
}

pub fn volumes() -> Vec<Volume> {
    scan(Path::new("/"), &fs::read_to_string("/proc/self/mountinfo").unwrap_or_default())
}

fn scan(root: &Path, mountinfo: &str) -> Vec<Volume> {
    let blocks = root.join("sys/class/block");
    let read = |path: PathBuf| fs::read_to_string(path).map(|t| t.trim().to_string()).unwrap_or_default();
    let mut out = Vec::new();
    // Los que llevan algo del sistema: esos no se quitan.
    let mut fixed = Vec::new();
    for entry in fs::read_dir(&blocks).into_iter().flatten().flatten() {
        let device = entry.file_name().to_string_lossy().into_owned();
        let own = blocks.join(&device);
        // Lo cifrado, una vez abierto, es otro disco encima de la partición.
        let under = fs::read_dir(own.join("slaves")).into_iter().flatten().flatten().next();
        let locked_in = under.map(|e| e.file_name().to_string_lossy().into_owned());
        let Ok(real) = blocks.join(locked_in.as_ref().unwrap_or(&device)).canonicalize() else { continue };
        let whole = if real.join("partition").exists() { real.parent().unwrap_or(&real) } else { &real };
        let drive = whole.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let is_usb = real.iter().any(|part| {
            let number = part.to_str().and_then(|p| p.strip_prefix("usb"));
            number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        });
        let is_card = drive.starts_with("mmcblk") && read(whole.join("device/type")) == "SD";
        if !is_usb && !is_card && !drive.starts_with("sr") {
            continue;
        }

        let number = read(own.join("dev"));
        let mapped = format!("/dev/mapper/{}", read(own.join("dm/name")));
        let node = format!("/dev/{device}");
        // Btrfs no dice el número del disco, pero sí su nombre.
        let is_here = |l: &&str| {
            let source = l.split_once(" - ").and_then(|(_, end)| end.split(' ').nth(1));
            l.split(' ').nth(2) == Some(&number) || source.is_some_and(|s| s == node || s == mapped)
        };
        let mounts: Vec<_> = mountinfo.lines().filter(is_here).flat_map(places::all_mounts).collect();
        if mounts.iter().any(|m| !places::is_for_disks(m)) {
            fixed.push(drive.clone());
        }
        let about = read(root.join("run/udev/data").join(format!("b{number}")));
        let about = |key: &str| about.lines().find_map(|l| l.strip_prefix("E:")?.strip_prefix(key)?.strip_prefix('='));
        if mounts.is_empty() && (about("ID_FS_USAGE") != Some("filesystem") || about("UDISKS_IGNORE") == Some("1")) {
            continue;
        }
        let bytes = read(own.join("size")).parse::<u64>().unwrap_or(0) * 512;
        let label = about("ID_FS_LABEL_ENC").map(unescape).filter(|l| !l.trim().is_empty());
        let name = label.unwrap_or_else(|| if bytes > 0 { format!("Disco de {}", size(bytes)) } else { "Disco".into() });
        // El dispositivo USB más cercano dice si está soldado dentro.
        let place = real.ancestors().map(|p| read(p.join("removable"))).find(|r| ["removable", "fixed", "unknown"].contains(&&**r));
        let power = is_usb && place.as_deref() != Some("fixed");
        out.push(Volume { name, device, locked_in, drive, power, mount: mounts.into_iter().next() });
    }
    out.retain(|v| !fixed.contains(&v.drive));
    out.sort_by(|a, b| a.device.cmp(&b.device));
    out
}

/// udev escribe así lo que no es una letra corriente: `MI\x20USB`.
fn unescape(text: &str) -> String {
    let (mut out, mut rest) = (Vec::new(), text.as_bytes());
    while let Some((&first, after)) = rest.split_first() {
        let code = rest.strip_prefix(b"\\x").and_then(|r| u8::from_str_radix(std::str::from_utf8(r.get(..2)?).ok()?, 16).ok());
        out.push(code.unwrap_or(first));
        rest = if code.is_some() { &rest[4..] } else { after };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Lo monta y dice dónde.
pub fn mount(volume: &Volume) -> Result<PathBuf> {
    call(&block(&volume.device), "Filesystem", "Mount")?;
    let now = volumes().into_iter().find(|v| v.device == volume.device);
    now.and_then(|v| v.mount).context("Se ha montado, pero no aparece dónde")
}

/// Todo lo montado del mismo disco: se quita entero.
pub fn together(volume: &Volume) -> Vec<Volume> {
    let mut all = volumes();
    all.retain(|v| v.drive == volume.drive && v.mount.is_some());
    all
}

/// Al acabar bien, se puede quitar: ya está todo escrito.
pub fn eject(volumes: &[Volume]) -> Result<()> {
    for volume in volumes {
        unmount(volume)?;
        if let Some(outside) = &volume.locked_in {
            call(&block(outside), "Encrypted", "Lock")?;
        }
    }
    let Some(volume) = volumes.first() else { return Ok(()) };
    let last = if volume.device.starts_with("sr") { "Eject" } else { "PowerOff" };
    if volume.power || last == "Eject" {
        // Desmontado ya se puede quitar: esto es solo para que se apague.
        let _ = drive(&volume.drive).and_then(|drive| call(&drive, "Drive", last));
    }
    Ok(())
}

fn unmount(volume: &Volume) -> Result<()> {
    let mut tries = 0;
    loop {
        match call(&block(&volume.device), "Filesystem", "Unmount") {
            // Una miniatura a medias lo suelta enseguida.
            Err(e) if e.to_string().contains("busy") && tries < 5 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(300));
            }
            Err(e) if e.to_string().contains("busy") => {
                let users = volume.mount.as_deref().map(users).unwrap_or_default();
                match users.is_empty() {
                    true => bail!("lo está usando otro programa"),
                    false => bail!("lo está usando {}", users.join(", ")),
                }
            }
            other => return other.map(drop),
        }
    }
}

/// Los programas que tienen algo abierto ahí, de los que se dejan mirar.
fn users(mount: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for process in fs::read_dir("/proc").into_iter().flatten().flatten().map(|e| e.path()) {
        let open = fs::read_dir(process.join("fd")).into_iter().flatten().flatten().map(|e| e.path());
        if open.chain(["cwd", "exe"].map(|l| process.join(l))).any(|l| fs::read_link(l).is_ok_and(|to| to.starts_with(mount))) {
            let name = fs::read_to_string(process.join("comm")).unwrap_or_default();
            out.push(format!("«{}»", name.trim()));
        }
    }
    out.sort();
    out.dedup();
    out.truncate(3);
    out
}

fn block(device: &str) -> String {
    let mut out = String::from("/org/freedesktop/UDisks2/block_devices/");
    for b in device.bytes() {
        if b.is_ascii_alphanumeric() { out.push(b as char) } else { out += &format!("_{b:02x}") }
    }
    out
}

/// El objeto de UDisks2 del aparato en el que está un disco.
fn drive(device: &str) -> Result<String> {
    let out = busctl(&["get-property", SERVICE, &block(device), "org.freedesktop.UDisks2.Block", "Drive"])?;
    Ok(out.trim().trim_start_matches("o ").trim_matches('"').to_string())
}

const SERVICE: &str = "org.freedesktop.UDisks2";

/// Llama a un método que solo admite opciones, sin ninguna. Si hace falta
/// permiso, lo pregunta el escritorio.
fn call(object: &str, interface: &str, method: &str) -> Result<String> {
    // Terminar de escribir en un USB lento puede llevar minutos.
    busctl(&["--timeout=3600", "call", SERVICE, object, &format!("{SERVICE}.{interface}"), method, "a{sv}", "0"])
}

fn busctl(args: &[&str]) -> Result<String> {
    let out = Command::new("busctl").arg("--system").args(args).env("LC_ALL", "C.UTF-8").output().context("falta el programa «busctl»")?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        if said.contains("ot authorized") {
            bail!("no hay permiso para hacerlo");
        }
        bail!("{}", said.trim().trim_start_matches("Call failed: "));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// Un disco de mentira: `path` es su sitio en `/sys/devices`.
    fn disk(root: &Path, path: &str, number: &str, partition: bool, udev: &str) {
        let (dir, blocks) = (root.join("sys/devices").join(path), root.join("sys/class/block"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&blocks).unwrap();
        fs::create_dir_all(root.join("run/udev/data")).unwrap();
        fs::write(dir.join("dev"), format!("{number}\n")).unwrap();
        fs::write(dir.join("size"), "62500000\n").unwrap();
        if partition {
            fs::write(dir.join("partition"), "1\n").unwrap();
        }
        symlink(&dir, blocks.join(dir.file_name().unwrap())).unwrap();
        fs::write(root.join(format!("run/udev/data/b{number}")), udev).unwrap();
    }

    #[test]
    fn encuentra_los_que_se_pueden_quitar_y_ninguno_mas() {
        let root = crate::test_dir("discos").canonicalize().unwrap();
        let fs_of = |label: &str| format!("S:disk/x\nE:ID_FS_USAGE=filesystem\nE:ID_FS_LABEL_ENC={label}\n");
        let usb = "pci0/usb1/1-2/host0/block/sdb";
        disk(&root, usb, "8:16", false, "");
        disk(&root, &format!("{usb}/sdb1"), "8:17", true, &fs_of("MI\\x20ÑU"));
        disk(&root, &format!("{usb}/sdb2"), "8:18", true, "E:ID_FS_USAGE=filesystem\n");
        fs::write(root.join("sys/devices/pci0/usb1/1-2/removable"), "removable\n").unwrap();
        fs::write(root.join("sys/devices").join(usb).join("removable"), "1\n").unwrap();
        // Un lector soldado, con una partición cifrada ya abierta.
        let reader = "pci0/usb1/1-3/host1/block/sdc";
        disk(&root, reader, "8:32", false, "");
        disk(&root, &format!("{reader}/sdc1"), "8:33", true, "E:ID_FS_USAGE=crypto\n");
        fs::write(root.join("sys/devices/pci0/usb1/1-3/removable"), "fixed\n").unwrap();
        disk(&root, "virtual/block/dm-3", "252:3", false, &fs_of("Secreto"));
        fs::create_dir_all(root.join("sys/devices/virtual/block/dm-3/slaves/sdc1")).unwrap();
        // El sistema arrancado desde un USB, y discos de dentro.
        disk(&root, "pci0/usb2/2-1/host2/block/sdd", "8:48", false, "");
        disk(&root, "pci0/usb2/2-1/host2/block/sdd/sdd1", "8:49", true, &fs_of("raiz"));
        disk(&root, "pci0/usb2/2-1/host2/block/sdd/sdd2", "8:50", true, &fs_of("datos"));
        disk(&root, "pci0/ata1/block/sda", "8:0", false, &fs_of("dentro"));
        disk(&root, "pci0/mmc_host/mmc0/block/mmcblk0", "179:0", false, &fs_of("interna"));

        let info = "1 0 8:49 / / rw - ext4 /dev/sdd1 rw\n2 1 0:44 / /run/media/ana/MI\\040ÑU rw - btrfs /dev/sdb1 rw\n\
                    3 1 252:3 / /run/media/ana/Secreto rw - ext4 /dev/mapper/luks-1 rw\n4 1 8:0 / /mnt/dentro rw - ext4 /dev/sda rw\n";
        let found = scan(&root, info);
        let short: Vec<_> = found.iter().map(|v| (&*v.device, &*v.name, &*v.drive, v.power, v.mount.is_some())).collect();
        assert_eq!(
            short,
            [
                ("dm-3", "Secreto", "sdc", false, true),
                ("sdb1", "MI ÑU", "sdb", true, true),
                ("sdb2", "Disco de 29,8 GB", "sdb", true, false)
            ]
        );
        assert_eq!((found[0].locked_in.as_deref(), found[1].mount.clone().unwrap()), (Some("sdc1"), "/run/media/ana/MI ÑU".into()));
        assert_eq!(block("dm-3"), "/org/freedesktop/UDisks2/block_devices/dm_2d3");
        assert_eq!(unescape("a\\x2fb\\xzz\\x"), "a/b\\xzz\\x");
        fs::remove_dir_all(root).unwrap();
    }

    /// Con un disco de verdad para UDisks2, pero hecho de un archivo:
    /// `DISCO=loop9`, ya montado.
    #[test]
    #[ignore]
    fn desmonta_de_verdad_y_dice_quien_lo_impide() {
        let Ok(device) = std::env::var("DISCO") else { return };
        let info = fs::read_to_string("/proc/self/mountinfo").unwrap();
        let mounted = info.lines().find(|l| l.contains(&format!("/dev/{device} "))).map(places::all_mounts).unwrap();
        let mut volume = Volume { name: "Prueba".into(), drive: device.clone(), device, locked_in: None, power: false, mount: mounted.into_iter().next() };
        let file = fs::File::create(volume.mount.as_ref().unwrap().join("abierto")).unwrap();
        let error = eject(std::slice::from_ref(&volume)).unwrap_err().to_string();
        assert!(error.starts_with("lo está usando «"), "{error}");
        // Lo que se suelta mientras lo intenta no estorba.
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            drop(file);
        });
        eject(std::slice::from_ref(&volume)).unwrap();
        release.join().unwrap();
        let find = || fs::read_to_string("/proc/self/mountinfo").unwrap().contains(&format!("/dev/{} ", volume.device));
        assert!(!find());
        // Y otra vez dentro; `mount` no lo encontraría porque no es un USB.
        call(&block(&volume.device), "Filesystem", "Mount").unwrap();
        assert!(find());
        eject(std::slice::from_ref(&volume)).unwrap();
        volume.device = "noexiste9".into();
        assert!(!eject(&[volume]).unwrap_err().to_string().is_empty());
    }
}
