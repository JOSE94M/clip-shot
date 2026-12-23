//! Último recurso: `org.freedesktop.portal.Screenshot`.

use crate::Frame;
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use zbus::{
    blocking::{Connection, MessageIterator, Proxy},
    message::Type,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

/// `areas`: nombre y rectángulo lógico de cada monitor. El portal entrega el
/// escritorio entero, así que hay que recortarlo.
pub fn capture(areas: &[(String, [i32; 4])]) -> Result<Vec<Frame>> {
    let conn = Connection::session()?;
    // Se escucha antes de pedir: la respuesta puede llegar enseguida.
    let rule = zbus::MatchRule::builder()
        .msg_type(Type::Signal)
        .interface("org.freedesktop.portal.Request")?
        .member("Response")?
        .build();
    let responses = MessageIterator::for_match_rule(rule, &conn, None)?;
    let portal = Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Screenshot",
    )?;
    let options = HashMap::from([("interactive", Value::from(false)), ("modal", Value::from(false))]);
    let handle: OwnedObjectPath = portal.call("Screenshot", &("", options))?;

    for msg in responses {
        let msg = msg?;
        if msg.header().path().map(|p| p.as_str()) != Some(handle.as_str()) {
            continue;
        }
        let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize()?;
        if code != 0 {
            bail!("el portal ha denegado la captura");
        }
        let uri = results.get("uri").context("el portal no ha devuelto la imagen")?;
        let uri: &str = uri.downcast_ref()?;
        let path = decode_uri(uri).context("ruta del portal no válida")?;
        let img = image::open(&path)?.into_rgba8();
        // El portal deja su propia copia en disco; no hace falta conservarla.
        let _ = std::fs::remove_file(&path);
        return Ok(split(&img, areas));
    }
    bail!("el portal no ha respondido")
}

fn decode_uri(uri: &str) -> Option<String> {
    let path = uri.strip_prefix("file://")?.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < path.len() {
        if path[i] == b'%' {
            out.push(u8::from_str_radix(std::str::from_utf8(path.get(i + 1..i + 3)?).ok()?, 16).ok()?);
            i += 3;
        } else {
            out.push(path[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn split(img: &image::RgbaImage, areas: &[(String, [i32; 4])]) -> Vec<Frame> {
    let x0 = areas.iter().map(|a| a.1[0]).min().unwrap_or(0);
    let y0 = areas.iter().map(|a| a.1[1]).min().unwrap_or(0);
    let total = areas.iter().map(|a| a.1[0] - x0 + a.1[2]).max().unwrap_or(1).max(1);
    let k = img.width() as f32 / total as f32;
    let px = |v: i32| (v as f32 * k).round() as u32;
    areas
        .iter()
        .map(|(name, r)| {
            let crop = image::imageops::crop_imm(img, px(r[0] - x0), px(r[1] - y0), px(r[2]), px(r[3])).to_image();
            Frame {
                name: name.clone(),
                width: crop.width(),
                height: crop.height(),
                pixels: crop.into_raw(),
                logical: *r,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorta_cada_monitor_del_escritorio_completo() {
        let img = image::RgbaImage::from_fn(300, 100, |x, _| image::Rgba([if x < 200 { 1 } else { 2 }, 0, 0, 255]));
        let areas = [("A".to_string(), [0, 0, 100, 50]), ("B".to_string(), [100, 0, 50, 50])];
        let frames = split(&img, &areas);
        assert_eq!((frames[0].width, frames[0].height, frames[0].pixels[0]), (200, 100, 1));
        assert_eq!((frames[1].width, frames[1].height, frames[1].pixels[0]), (100, 100, 2));
    }

    #[test]
    fn uri_con_espacios() {
        assert_eq!(decode_uri("file:///a%20b.png").as_deref(), Some("/a b.png"));
        assert_eq!(decode_uri("http://x"), None);
    }
}
