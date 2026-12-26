//! Los sitios de la barra lateral: carpetas del usuario, favoritos y discos.

use crate::{
    look::{self, Icon},
    net::{self, Share},
    usb::{self, Volume},
};
use std::{
    ffi::OsString,
    fs,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
};

pub struct Location {
    pub name: String,
    pub icon: Icon,
    pub path: PathBuf,
    /// Empieza un grupo nuevo: lleva un hueco delante.
    pub first: bool,
    /// Si es un disco que se puede quitar. Sin montar todavía no tiene carpeta.
    pub volume: Option<Volume>,
    pub share: Option<Share>,
}

pub fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(|| "/".into())
}

/// Carpeta de una variable XDG, o la habitual si no está puesta.
pub fn xdg(variable: &str, usual: &str) -> PathBuf {
    std::env::var_os(variable).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(usual))
}

pub fn load() -> Vec<Location> {
    let home = home();
    let config = xdg("XDG_CONFIG_HOME", ".config");
    let read = |path: PathBuf| fs::read_to_string(path).unwrap_or_default();
    let own = user_dirs(&read(config.join("user-dirs.dirs")), &home);
    let marks = bookmarks(&read(config.join("gtk-3.0/bookmarks")));
    let shares = net::shares();
    let mut disks = disks();
    disks.retain(|d| !shares.iter().any(|s| s.path == *d));
    let trash = trash().join("files");

    let mut out = vec![Location { name: "Inicio".into(), icon: look::HOME, path: home, first: false, volume: None, share: None }];
    let known = |out: &[Location], path: &Path| out.iter().any(|l| l.path == path);
    for (icon, path) in own {
        if net::ask(&path, Path::is_dir).unwrap_or(true) && !known(&out, &path) {
            out.push(Location { name: name(&path), icon, path, first: false, volume: None, share: None });
        }
    }
    // De favoritos y discos no se mira si existen: una red caída tardaría en contestar.
    let marks = marks.into_iter().map(|(path, label)| (look::STAR, label.unwrap_or_else(|| name(&path)), path));
    let disks = disks.into_iter().map(|path| (look::DISK, name(&path), path)).collect::<Vec<_>>();
    let trash = trash.is_dir().then(|| (look::TRASH, "Papelera".to_string(), trash));
    let online = shares.iter().map(|s| (look::NETWORK, s.name.clone(), s.path.clone())).collect();
    for group in [marks.collect::<Vec<_>>(), disks, online, trash.into_iter().collect()] {
        let mut first = true;
        for (icon, name, path) in group {
            if !known(&out, &path) {
                out.push(Location { name, icon, path, first, volume: None, share: None });
                first = false;
            }
        }
    }
    for share in shares {
        if let Some(place) = out.iter_mut().find(|l| l.path == share.path) {
            place.share = Some(share);
        }
    }
    let mut waiting = vec![];
    for volume in usb::volumes() {
        match out.iter_mut().find(|l| volume.mount.as_ref() == Some(&l.path)) {
            Some(place) if place.icon == look::DISK => (place.name, place.volume) = (volume.name.clone(), Some(volume)),
            Some(place) => place.volume = Some(volume),
            None if volume.mount.is_none() => waiting.push(volume),
            None => {}
        }
    }
    // Los que están sin montar, con los demás discos.
    let at = out.iter().rposition(|l| l.icon == look::DISK).map(|i| i + 1);
    let groups = |l: &Location| [look::NETWORK, look::TRASH].contains(&l.icon);
    let end = out.iter().position(groups).unwrap_or(out.len());
    let (at, mut first) = at.map_or((end, true), |i| (i, false));
    for (i, volume) in waiting.into_iter().enumerate() {
        out.insert(at + i, Location { name: volume.name.clone(), icon: look::DISK, path: PathBuf::new(), first, volume: Some(volume), share: None });
        first = false;
    }
    out
}

fn name(path: &Path) -> String {
    path.file_name().map_or("/".into(), |n| n.to_string_lossy().into_owned())
}

fn user_dirs(text: &str, home: &Path) -> Vec<(Icon, PathBuf)> {
    let wanted = [
        ("XDG_DOCUMENTS_DIR", look::TEXT),
        ("XDG_DOWNLOAD_DIR", look::DOWN),
        ("XDG_PICTURES_DIR", look::PHOTO),
        ("XDG_MUSIC_DIR", look::MUSIC),
        ("XDG_VIDEOS_DIR", look::VIDEO),
        ("XDG_DESKTOP_DIR", look::DESKTOP),
    ];
    let find = |key: &str| {
        let value = text.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='))?.trim().trim_matches('"');
        match value.strip_prefix("$HOME") {
            Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
            None => Some(PathBuf::from(value)).filter(|p| p.is_absolute()),
        }
    };
    wanted.into_iter().filter_map(|(key, icon)| Some((icon, find(key)?))).collect()
}

/// Los marcadores de GTK, que también usan otros gestores.
fn bookmarks(text: &str) -> Vec<(PathBuf, Option<String>)> {
    text.lines()
        .filter_map(|line| {
            let (uri, label) = line.split_once(' ').map_or((line, None), |(u, l)| (u, Some(l.trim().to_string())));
            Some((from_uri(uri)?, label.filter(|l| !l.is_empty())))
        })
        .collect()
}

pub fn from_uri(uri: &str) -> Option<PathBuf> {
    let text = uri.strip_prefix("file://")?.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'%' {
            let digits = std::str::from_utf8(text.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(digits, 16).ok()?);
            i += 3;
        } else {
            out.push(text[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(OsString::from_vec(out))).filter(|p| p.is_absolute())
}

pub fn disks() -> Vec<PathBuf> {
    mounts(&fs::read_to_string("/proc/self/mountinfo").unwrap_or_default())
}

/// La papelera personal, exista o no.
pub fn trash() -> PathBuf {
    let data = xdg("XDG_DATA_HOME", ".local/share");
    data.canonicalize().unwrap_or(data).join("Trash")
}

pub fn is_for_disks(mount: &Path) -> bool {
    ["/media", "/run/media", "/mnt"].iter().any(|up| mount.starts_with(up) && mount != Path::new(up))
}

/// Discos conectados: lo montado donde los escritorios ponen los USB y demás.
fn mounts(text: &str) -> Vec<PathBuf> {
    let mut out = all_mounts(text);
    out.retain(|p| is_for_disks(p));
    out.sort();
    out.dedup();
    out
}

/// Lo montado que no es un disco: el sistema, contenedores y carpetas de red.
/// Se dejan los que tienen un disco dentro, como `/run` con los USB.
pub fn not_disks(text: &str) -> Vec<PathBuf> {
    const DISKS: [&str; 16] = [
        "ext2", "ext3", "ext4", "btrfs", "xfs", "f2fs", "zfs", "bcachefs", "jfs", "vfat", "exfat", "ntfs", "ntfs3", "fuseblk",
        "iso9660", "udf",
    ];
    let is_disk = |l: &str| l.split_once(" - ").and_then(|(_, end)| end.split(' ').next()).is_some_and(|kind| DISKS.contains(&kind));
    let (disks, others): (Vec<_>, Vec<_>) = text.lines().map(|l| (is_disk(l), all_mounts(l))).partition(|(disk, _)| *disk);
    let disks: Vec<_> = disks.into_iter().flat_map(|(_, path)| path).collect();
    let mut out: Vec<_> = others.into_iter().flat_map(|(_, path)| path).collect();
    out.retain(|p| !disks.iter().any(|d| d.starts_with(p)));
    out
}

/// Todo lo que hay montado, según `/proc/self/mountinfo`.
pub fn all_mounts(text: &str) -> Vec<PathBuf> {
    let clean = |p: &str| p.replace("\\040", " ").replace("\\011", "\t").replace("\\012", "\n").replace("\\134", "\\");
    text.lines().filter_map(|l| l.split(' ').nth(4)).map(|p| PathBuf::from(clean(p))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entiende_los_archivos_del_sistema() {
        let dirs = user_dirs(
            "# nota\nXDG_MUSIC_DIR=\"$HOME/Música\"\nXDG_DOCUMENTS_DIR=\"/datos/Docs\"\nXDG_VIDEOS_DIR=\"$HOME/\"\n",
            Path::new("/home/ana"),
        );
        let dirs: Vec<_> = dirs.into_iter().map(|(_, p)| p).collect();
        assert_eq!(dirs, ["/datos/Docs", "/home/ana/Música", "/home/ana/"].map(PathBuf::from));

        let marks = bookmarks("file:///home/ana/M%C3%BAsica\nfile:///x%20y Mis cosas\nsftp://otro/\nfile:///mal%2\n");
        assert_eq!(marks, [("/home/ana/Música".into(), None), ("/x y".into(), Some("Mis cosas".into()))]);

        let info = "36 35 8:1 / / rw - ext4 /dev/a rw\n90 36 8:17 / /run/media/ana/MI\\040USB rw - vfat /dev/b rw\n\
                    91 36 0:5 / /run/media/ana/MI\\040USB rw - vfat /dev/b rw\n92 36 0:6 / /mediateca rw - ext4 /dev/c rw\n";
        assert_eq!(mounts(info), [PathBuf::from("/run/media/ana/MI USB")]);
        let info = format!("{info}1 0 0:1 / /proc rw - proc proc rw\n2 0 0:2 / /run rw shared:5 - tmpfs tmpfs rw\n\
                            3 0 0:3 / /run/user/1 rw - tmpfs t rw\n4 0 0:4 / /home/ana/nas rw - cifs //nas rw\n");
        assert_eq!(not_disks(&info), ["/proc", "/run/user/1", "/home/ana/nas"].map(PathBuf::from));
    }

    #[test]
    fn la_uri_va_y_vuelve() {
        let path = Path::new("/a/100% ñ #1/b;c?.txt");
        assert_eq!(from_uri(&crate::thumbs::uri(path)).unwrap(), path);
    }
}
