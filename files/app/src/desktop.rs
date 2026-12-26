//! El sitio de files-rs en el escritorio: ser quien abre las carpetas y atender
//! «Mostrar en la carpeta» de otros programas (`org.freedesktop.FileManager1`).

use crate::{open, places};
use anyhow::{Context as _, Result, bail};
use std::{
    ffi::OsString,
    fs,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::Command,
};
use zbus::{
    blocking,
    fdo::{self, RequestNameFlags},
    interface,
};

const ID: &str = "files-rs.desktop";
const UNIT: &str = "files-rs.service";
const NAME: &str = "org.freedesktop.FileManager1";
const SECTION: &str = "[Default Applications]";
const FOLDERS: &str = "inode/directory";
/// Donde lo deja el paquete, que ya trae su entrada en el menú y su servicio.
const INSTALLED: &str = "/usr/bin/files-rs";
const ENTRY: &str = include_str!("../../../packaging/files-rs.desktop");
const SERVICE: &str = include_str!("../../../packaging/files-rs.service");

/// Quién abre ahora las carpetas: si es files-rs y, si no, cómo se llama.
pub fn opens_folders() -> (bool, Option<String>) {
    let (id, name) = open::default_for(FOLDERS).unzip();
    (id.as_deref() == Some(ID), name)
}

/// Pone o quita files-rs. Quitarlo deja todo como estaba.
pub fn set_default(on: bool) -> Result<()> {
    let config = places::xdg("XDG_CONFIG_HOME", ".config");
    let app = places::xdg("XDG_DATA_HOME", ".local/share").join("applications").join(ID);
    let unit = config.join("systemd/user").join(UNIT);
    let remove = || {
        for path in [&app, &unit] {
            if path.try_exists()? {
                fs::remove_file(path)?;
            }
        }
        anyhow::Ok(())
    };
    if !on {
        edit_lists(&config, without_us)?;
        let _ = systemctl(&["disable", "--now", UNIT]);
        remove()?;
        let _ = systemctl(&["daemon-reload"]);
        return Ok(());
    }
    let exe = program()?;
    if exe == INSTALLED {
        // Los de una copia suelta de antes taparían los del paquete.
        remove()?;
    } else {
        replace(&app, &entry(&exe))?;
        // Con `default.target` arranca antes que el escritorio: COSMIC se queda
        // con el nombre al entrar en la sesión, y ya no lo suelta.
        replace(&unit, &SERVICE.replace(INSTALLED, &quoted(&exe)))?;
    }
    edit_lists(&config, with_us)?;
    systemctl(&["daemon-reload"])
        .and_then(|_| systemctl(&["enable", UNIT]))
        // Si ya estaba en marcha, que sea con este programa.
        .and_then(|_| systemctl(&["restart", UNIT]))
        .context("Las carpetas ya se abren aquí, pero «Mostrar en la carpeta» no")
}

/// `xdg-open` no entiende las comillas: solo si hacen falta.
fn quoted(exe: &str) -> String {
    let plain = exe.chars().all(|c| c.is_alphanumeric() || "/._-+".contains(c));
    if plain { exe.into() } else { format!("\"{exe}\"") }
}

/// La entrada del menú para una copia que no está instalada.
fn entry(exe: &str) -> String {
    let line = |text: &str| match text.split_once('=') {
        Some(("TryExec", _)) => format!("TryExec={exe}\n"),
        Some(("Exec", _)) => format!("Exec={} %F\n", quoted(exe)),
        // El suyo solo lo pone el paquete.
        Some(("Icon", _)) => "Icon=system-file-manager\n".into(),
        _ => format!("{text}\n"),
    };
    ENTRY.lines().map(line).collect()
}

/// La ruta de este programa, si se puede escribir en esos archivos.
fn program() -> Result<String> {
    let exe = std::env::current_exe()?;
    // Al compilarlo otra vez, el que está en marcha ya no tiene archivo.
    if !exe.is_file() {
        bail!("El programa ha cambiado desde que lo abriste. Ciérralo y ábrelo otra vez.");
    }
    match exe.to_str() {
        Some(exe) if !exe.contains(|c: char| c.is_control() || "\"\\$`%'".contains(c)) => Ok(exe.into()),
        _ => bail!("La carpeta donde está files-rs tiene letras que el sistema no admite."),
    }
}

fn systemctl(args: &[&str]) -> Result<()> {
    let out = Command::new("timeout").args(["10", "systemctl", "--user", "--quiet"]).args(args).output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Cambia un archivo de una vez, sin que nadie lo vea a medias.
fn replace(path: &Path, text: &str) -> Result<()> {
    // Si es un enlace, se cambia el archivo al que lleva.
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let dir = path.parent().context("ruta sin carpeta")?;
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".files-rs-{}", std::process::id()));
    let write = || {
        fs::write(&tmp, text)?;
        if let Ok(meta) = fs::metadata(&path) {
            fs::set_permissions(&tmp, meta.permissions())?;
        }
        fs::rename(&tmp, &path)
    };
    write().inspect_err(|_| drop(fs::remove_file(&tmp))).with_context(|| format!("No se pudo escribir {}", path.display()))
}

/// Cambia las listas de aplicaciones predeterminadas: la común y las de cada
/// escritorio (`cosmic-mimeapps.list`), que mandan más.
fn edit_lists(config: &Path, edit: fn(&str, bool) -> String) -> Result<()> {
    let common = config.join("mimeapps.list");
    let mut lists = vec![common.clone()];
    for entry in fs::read_dir(config).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().ends_with("-mimeapps.list") {
            lists.push(entry.path());
        }
    }
    for list in lists {
        let old = match fs::read_to_string(&list) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e).with_context(|| format!("No se pudo leer {}", list.display())),
        };
        let new = edit(&old, list == common);
        if new != old {
            replace(&list, &new)?;
        }
    }
    Ok(())
}

/// Cambia lo que abre las carpetas en una lista, sin tocar nada más. `change`
/// devuelve `None` para quitar la línea. Dice también si había alguna.
fn edit_folders(text: &str, change: impl Fn(&str) -> Option<String>) -> (String, bool) {
    let (mut out, mut inside, mut found) = (String::new(), false, false);
    for line in text.split_inclusive('\n') {
        let bare = line.trim();
        if bare.starts_with('[') {
            inside = bare == SECTION;
        }
        match bare.split_once('=').filter(|(key, _)| inside && key.trim() == FOLDERS) {
            Some((_, value)) => {
                found = true;
                if let Some(value) = change(value.trim()) {
                    out += &format!("{FOLDERS}={value}\n");
                }
            }
            None => out += line,
        }
    }
    (out, found)
}

/// Quita files-rs de un valor como `uno.desktop;otro.desktop`.
fn others(value: &str) -> String {
    value.split_inclusive(';').filter(|id| id.trim_end_matches(';').trim() != ID).collect()
}

/// Delante del que hubiera, que queda de reserva por si files-rs falta.
fn with_us(text: &str, add: bool) -> String {
    let (mut out, found) = edit_folders(text, |value| Some(format!("{ID};{}", others(value))));
    if found || !add {
        return out;
    }
    let line = format!("{FOLDERS}={ID};\n");
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    let mut at = 0;
    for l in out.split_inclusive('\n') {
        at += l.len();
        if l.trim() == SECTION {
            out.insert_str(at, &line);
            return out;
        }
    }
    out + SECTION + "\n" + &line
}

fn without_us(text: &str, _: bool) -> String {
    edit_folders(text, |value| Some(others(value)).filter(|rest| !rest.is_empty())).0
}

struct FileManager {
    program: PathBuf,
}

impl FileManager {
    /// Abre una ventana con esto. La abre systemd, que sabe en qué pantalla
    /// está el escritorio: este servicio arranca antes que él.
    fn show(&self, how: Option<&str>, uris: &[String]) -> fdo::Result<()> {
        let paths: Vec<PathBuf> = uris.iter().filter_map(|uri| places::from_uri(uri)).filter(|p| p.is_absolute()).collect();
        if paths.is_empty() {
            return Err(fdo::Error::InvalidArgs("no hay ninguna ruta de este equipo".into()));
        }
        let out = Command::new("systemd-run")
            // Al cerrar la ventana, lo que se abrió desde ella sigue.
            .args(["--user", "--quiet", "--collect", "--property=KillMode=process", "--description=Archivos (files-rs)", "--"])
            .arg(&self.program)
            .args(how)
            .args(paths.iter().map(|p| literal(p)))
            .output();
        match out {
            Ok(out) if out.status.success() => Ok(()),
            Ok(out) => Err(fdo::Error::Failed(String::from_utf8_lossy(&out.stderr).trim().into())),
            Err(e) => Err(fdo::Error::Failed(e.to_string())),
        }
    }
}

/// systemd cambia `$NOMBRE` por su valor; `$$` es un `$` normal.
fn literal(path: &Path) -> OsString {
    let bytes = path.as_os_str().as_bytes().iter();
    OsString::from_vec(bytes.flat_map(|b| if *b == b'$' { &b"$$"[..] } else { std::slice::from_ref(b) }).copied().collect())
}

#[interface(name = "org.freedesktop.FileManager1")]
impl FileManager {
    fn show_folders(&self, uris: Vec<String>, _startup_id: String) -> fdo::Result<()> {
        self.show(None, &uris)
    }

    fn show_items(&self, uris: Vec<String>, _startup_id: String) -> fdo::Result<()> {
        self.show(Some(crate::SELECT), &uris)
    }

    fn show_item_properties(&self, uris: Vec<String>, _startup_id: String) -> fdo::Result<()> {
        self.show(Some(crate::PROPERTIES), &uris)
    }
}

/// Atiende «Mostrar en la carpeta» hasta que acabe la sesión.
pub fn serve() -> Result<()> {
    let manager = FileManager { program: std::env::current_exe()? };
    let bus = blocking::connection::Builder::session()?.serve_at("/org/freedesktop/FileManager1", manager)?.build()?;
    // Si lo tiene otro, se queda a la cola por si lo suelta.
    // Eso es sin opciones, que no es lo que zbus pone por defecto.
    let none = RequestNameFlags::AllowReplacement & RequestNameFlags::DoNotQueue;
    bus.request_name_with_flags(NAME, none)?;
    blocking::MessageIterator::from(&bus).for_each(drop);
    bail!("se ha cortado la conexión con el escritorio")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poner_y_quitar_deja_la_lista_igual() {
        let cosmic = "[Default Applications]\nimage/png=a.desktop\ninode/directory=com.system76.CosmicFiles.desktop\ntext/plain=b.desktop\n\n[Added Associations]\ninode/directory=otro.desktop;\n";
        let on = with_us(cosmic, true);
        assert_eq!(on, cosmic.replacen("directory=com", "directory=files-rs.desktop;com", 1));
        assert_eq!(with_us(&on, true), on);
        assert_eq!(without_us(&on, true), cosmic);
        // Sin nada puesto para las carpetas.
        for (before, after) in [
            ("", "[Default Applications]\ninode/directory=files-rs.desktop;\n"),
            ("[Default Applications]\na/b=c.desktop", "[Default Applications]\ninode/directory=files-rs.desktop;\na/b=c.desktop\n"),
            ("[Added Associations]\na/b=c\n", "[Added Associations]\na/b=c\n[Default Applications]\ninode/directory=files-rs.desktop;\n"),
        ] {
            assert_eq!(with_us(before, true), after);
            assert!(!without_us(after, true).contains(FOLDERS));
            // La de un escritorio solo se cambia si ya decía algo.
            assert_eq!(with_us(before, false), before);
        }
        // Si después se eligió otro, no se toca.
        assert_eq!(without_us(cosmic, true), cosmic);
        assert_eq!(others("uno.desktop;files-rs.desktop;dos.desktop"), "uno.desktop;dos.desktop");
    }

    #[test]
    fn las_listas_en_disco() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = crate::test_dir("listas");
        let line = "[Default Applications]\ninode/directory=x.desktop\n";
        fs::write(dir.join("de-verdad"), line).unwrap();
        fs::set_permissions(dir.join("de-verdad"), fs::Permissions::from_mode(0o600)).unwrap();
        symlink("de-verdad", dir.join("mimeapps.list")).unwrap();
        fs::write(dir.join("cosmic-mimeapps.list"), line).unwrap();
        fs::write(dir.join("kde-mimeapps.list"), "[Default Applications]\n").unwrap();
        let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap();
        edit_lists(&dir, with_us).unwrap();
        let ours = line.replace("=x", "=files-rs.desktop;x");
        assert_eq!((read("de-verdad"), read("cosmic-mimeapps.list")), (ours.clone(), ours));
        assert_eq!(read("kde-mimeapps.list"), "[Default Applications]\n");
        assert!(dir.join("mimeapps.list").is_symlink());
        assert_eq!(fs::metadata(dir.join("de-verdad")).unwrap().permissions().mode() & 0o777, 0o600);
        edit_lists(&dir, without_us).unwrap();
        assert_eq!((read("de-verdad").as_str(), read("cosmic-mimeapps.list").as_str()), (line, line));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 4, "sin restos");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn una_copia_suelta_se_apunta_a_si_misma() {
        assert!(ENTRY.contains(&format!("Exec={INSTALLED} %F")) && SERVICE.contains(&format!("ExecStart={INSTALLED} service")));
        assert!(ENTRY.contains(&format!("MimeType={FOLDERS};")));
        let text = entry("/a b/files-rs");
        assert!(text.contains("\nTryExec=/a b/files-rs\nExec=\"/a b/files-rs\" %F\nIcon=system-file-manager\n"));
        assert!(!text.contains(INSTALLED));
        assert!(entry("/a/files-rs").contains("\nExec=/a/files-rs %F\n"));
    }

    #[test]
    fn un_dolar_llega_como_es() {
        assert_eq!(literal(Path::new("/a/$HOME/${x} $$")), "/a/$$HOME/$${x} $$$$");
    }
}
