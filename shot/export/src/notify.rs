use anyhow::Result;
use std::{
    collections::HashMap,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use zbus::{
    blocking::{Connection, MessageIterator, Proxy},
    message::Type,
    zvariant::Value,
};

const VISIBLE: Duration = Duration::from_secs(8);

/// Avisa de que se ha guardado y atiende los botones mientras se ve.
pub fn notify_saved(path: &Path) -> Result<()> {
    let conn = Connection::session()?;
    let rule = zbus::MatchRule::builder().msg_type(Type::Signal).interface("org.freedesktop.Notifications")?.build();
    let signals = MessageIterator::for_match_rule(rule, &conn, None)?;
    let service = Proxy::new(
        &conn,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )?;
    let actions = ["default", "Abrir", "open", "Abrir", "folder", "Mostrar en la carpeta"];
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let hints = HashMap::from([("image-path", Value::from(path.to_string_lossy().into_owned()))]);
    let id: u32 = service.call(
        "Notify",
        &("shot-rs", 0u32, "camera-photo", "Captura guardada", &*name, &actions[..], hints, VISIBLE.as_millis() as i32),
    )?;
    // Hay escritorios que no avisan del cierre: el proceso no debe quedarse.
    std::thread::spawn(|| {
        std::thread::sleep(VISIBLE + Duration::from_secs(4));
        std::process::exit(0);
    });
    for msg in signals {
        let msg = msg?;
        let header = msg.header();
        match header.member().map(|m| m.as_str()) {
            Some("ActionInvoked") => {
                let (target, action): (u32, String) = msg.body().deserialize()?;
                if target == id {
                    return if action == "folder" { show_in_folder(&conn, path) } else { open(path) };
                }
            }
            Some("NotificationClosed") => {
                let (target, _reason): (u32, u32) = msg.body().deserialize()?;
                if target == id {
                    break;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn open(path: &Path) -> Result<()> {
    Command::new("xdg-open").arg(path).stdin(Stdio::null()).status()?;
    Ok(())
}

fn show_in_folder(conn: &Connection, path: &Path) -> Result<()> {
    let shown = Proxy::new(
        conn,
        "org.freedesktop.FileManager1",
        "/org/freedesktop/FileManager1",
        "org.freedesktop.FileManager1",
    )
    .and_then(|p| p.call_method("ShowItems", &(vec![file_uri(path)], "")));
    match shown {
        Ok(_) => Ok(()),
        Err(_) => open(path.parent().unwrap_or(path)),
    }
}

fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    #[test]
    fn uri_codifica_espacios_y_acentos() {
        assert_eq!(super::file_uri("/Imágenes/a b.png".as_ref()), "file:///Im%C3%A1genes/a%20b.png");
    }
}
