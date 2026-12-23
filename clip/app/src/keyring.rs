//! Clave del historial en el llavero del escritorio (Secret Service).

use anyhow::{Context, Result, bail};
use clip_storage::{Key, new_key};
use std::collections::HashMap;
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

const SERVICE: &str = "org.freedesktop.secrets";
const COLLECTION: &str = "/org/freedesktop/secrets/aliases/default";
/// (sesión, parámetros, valor, tipo de contenido)
type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

/// Lee la clave del llavero. La primera vez la crea.
pub fn history_key() -> Result<Key> {
    let conn = Connection::session()?;
    let service = proxy(&conn, "/org/freedesktop/secrets", "Service")?;
    // La clave viaja por el bus privado del usuario, sin salir del equipo.
    let (_, session): (OwnedValue, OwnedObjectPath) = service.call("OpenSession", &("plain", Value::from("")))?;
    let attributes = HashMap::from([("application", "clip-rs"), ("purpose", "history-key")]);

    unlock(&conn, &service, &[ObjectPath::try_from(COLLECTION)?.into()])?;
    let (found, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) = service.call("SearchItems", &(&attributes,))?;
    unlock(&conn, &service, &locked)?;
    if let Some(item) = found.first().or(locked.first()) {
        let (_, _, value, _): Secret = proxy(&conn, item.as_str(), "Item")?.call("GetSecret", &(&session,))?;
        return Key::try_from(value).ok().context("la clave guardada en el llavero no es válida");
    }

    let key = new_key();
    let properties = HashMap::from([
        ("org.freedesktop.Secret.Item.Label", Value::from("Clave del historial de clip-rs")),
        ("org.freedesktop.Secret.Item.Attributes", Value::from(attributes)),
    ]);
    let secret = (&session, Vec::<u8>::new(), key.to_vec(), "application/octet-stream");
    let (_, prompt): (OwnedObjectPath, OwnedObjectPath) =
        proxy(&conn, COLLECTION, "Collection")?.call("CreateItem", &(properties, secret, false))?;
    answer(&conn, &prompt)?;
    Ok(key)
}

fn proxy<'a>(conn: &Connection, path: &'a str, interface: &str) -> Result<Proxy<'a>> {
    Ok(Proxy::new(conn, SERVICE, path, format!("org.freedesktop.Secret.{interface}"))?)
}

fn unlock(conn: &Connection, service: &Proxy, paths: &[OwnedObjectPath]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let (_, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) = service.call("Unlock", &(paths,))?;
    answer(conn, &prompt)
}

/// Si el llavero necesita preguntar algo al usuario, espera su respuesta.
fn answer(conn: &Connection, prompt: &OwnedObjectPath) -> Result<()> {
    if prompt.as_str() == "/" {
        return Ok(());
    }
    let prompt = proxy(conn, prompt.as_str(), "Prompt")?;
    let mut done = prompt.receive_signal("Completed")?;
    prompt.call_method("Prompt", &("",))?;
    let reply = done.next().context("el llavero no ha respondido")?;
    let (dismissed, _): (bool, OwnedValue) = reply.body().deserialize()?;
    if dismissed {
        bail!("no se ha desbloqueado el llavero");
    }
    Ok(())
}
