//! Tipos, configuración e interfaz de portapapeles de clip-rs.

mod config;
pub use config::{Config, config_dir, data_dir};

use anyhow::Result;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Files,
    Image,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Files => "files",
            Kind::Image => "image",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "files" => Kind::Files,
            "image" => Kind::Image,
            _ => Kind::Text,
        }
    }
}

/// Contenido copiado.
#[derive(Clone, Debug, PartialEq)]
pub enum Clip {
    Text { text: String, html: Option<String> },
    /// Lista `text/uri-list` tal cual.
    Files(String),
    Image { mime: String, bytes: Vec<u8> },
}

impl Clip {
    pub fn kind(&self) -> Kind {
        match self {
            Clip::Text { .. } => Kind::Text,
            Clip::Files(_) => Kind::Files,
            Clip::Image { .. } => Kind::Image,
        }
    }

    /// Identidad del contenido. El HTML no cuenta: el mismo texto copiado con
    /// y sin formato es la misma entrada.
    pub fn hash(&self) -> String {
        let mut h = blake3::Hasher::new();
        h.update(self.kind().as_str().as_bytes());
        h.update(match self {
            Clip::Text { text, .. } | Clip::Files(text) => text.as_bytes(),
            Clip::Image { bytes, .. } => bytes,
        });
        h.finalize().to_hex().to_string()
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Clip::Text { text, .. } | Clip::Files(text) => text.trim().is_empty(),
            Clip::Image { bytes, .. } => bytes.is_empty(),
        }
    }

    /// Tipos MIME con los que se ofrece. `plain` quita el formato.
    pub fn mimes(&self, plain: bool) -> Vec<String> {
        const TEXT: [&str; 5] = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING", "TEXT"];
        let list: Vec<&str> = match self {
            Clip::Text { html: Some(_), .. } if !plain => ["text/html"].into_iter().chain(TEXT).collect(),
            Clip::Text { .. } => TEXT.to_vec(),
            Clip::Files(_) if plain => TEXT.to_vec(),
            Clip::Files(_) => {
                ["text/uri-list", "x-special/gnome-copied-files"].into_iter().chain(TEXT).collect()
            }
            Clip::Image { mime, .. } => vec![mime],
        };
        list.into_iter().map(Into::into).collect()
    }

    /// Bytes que corresponden a un tipo ofrecido por [`Clip::mimes`].
    pub fn data(self, mime: &str) -> Vec<u8> {
        match self {
            Clip::Text { html: Some(html), .. } if mime == "text/html" => html.into_bytes(),
            Clip::Text { text, .. } => text.into_bytes(),
            Clip::Files(uris) if mime == "text/uri-list" => uris.into_bytes(),
            Clip::Files(uris) => {
                let lines: Vec<&str> = uri_lines(&uris).collect();
                if mime == "x-special/gnome-copied-files" {
                    format!("copy\n{}", lines.join("\n")).into_bytes()
                } else {
                    lines.iter().map(|u| uri_to_path(u)).collect::<Vec<_>>().join("\n").into_bytes()
                }
            }
            Clip::Image { bytes, .. } => bytes,
        }
    }
}

fn uri_lines(list: &str) -> impl Iterator<Item = &str> {
    list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'))
}

/// `file:///a%20b` → `/a b`. Lo que no sea un archivo local queda igual.
pub fn uri_to_path(uri: &str) -> String {
    let Some(path) = uri.strip_prefix("file://") else { return uri.to_owned() };
    let (bytes, mut out, mut i) = (path.as_bytes(), Vec::new(), 0);
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| bytes.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(bytes[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Rutas legibles de una lista de URIs.
pub fn file_paths(list: &str) -> Vec<String> {
    uri_lines(list).map(uri_to_path).collect()
}

/// Lo que comunica un backend al demonio.
#[derive(Debug)]
pub enum ClipEvent {
    Copied { clip: Clip, app: Option<String>, secret: bool },
    /// Contenido vacío, demasiado grande o de un tipo que no se guarda.
    Ignored,
    /// El portapapeles se ha quedado vacío: su dueño se ha cerrado, o está
    /// soltando lo que tenía para poner otra cosa.
    Cleared,
}

/// Entrega los bytes de un tipo MIME cuando alguien pega.
pub type Provider = Arc<dyn Fn(&str) -> Vec<u8> + Send + Sync>;

/// Portapapeles del sistema, sea cual sea el servidor gráfico.
pub trait ClipboardBackend: Send + Sync {
    /// Toma el portapapeles y sirve los datos bajo demanda.
    fn set(&self, mimes: Vec<String>, provider: Provider) -> Result<()>;
    /// Pulsa la combinación de pegar en la ventana activa.
    fn paste(&self, with_shift: bool) -> Result<()>;
    /// Si ahora mismo no hay nada copiado.
    fn is_empty(&self) -> bool;
    /// Identificador de la última aplicación activa.
    fn focused_app(&self) -> Option<String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn los_archivos_se_ofrecen_como_uri_y_como_ruta() {
        let clip = Clip::Files("file:///home/a%20b.txt\r\nfile:///c%C3%B1.png\r\n".into());
        assert_eq!(clip.clone().data("text/plain"), "/home/a b.txt\n/cñ.png".as_bytes());
        assert_eq!(
            clip.data("x-special/gnome-copied-files"),
            b"copy\nfile:///home/a%20b.txt\nfile:///c%C3%B1.png"
        );
    }

    #[test]
    fn uri_mal_codificada_no_rompe() {
        assert_eq!(uri_to_path("file:///x%"), "/x%");
        assert_eq!(uri_to_path("file:///x%zz%4"), "/x%zz%4");
        assert_eq!(uri_to_path("file:///ñ%a"), "/ñ%a");
    }

    #[test]
    fn texto_plano_no_ofrece_html() {
        let clip = Clip::Text { text: "a".into(), html: Some("<b>a</b>".into()) };
        assert!(clip.mimes(false).contains(&"text/html".to_string()));
        assert!(!clip.mimes(true).contains(&"text/html".to_string()));
    }

    #[test]
    fn el_hash_distingue_tipo_pero_no_formato() {
        let t = |html: Option<&str>| Clip::Text { text: "a".into(), html: html.map(Into::into) };
        assert_eq!(t(None).hash(), t(Some("<i>a</i>")).hash());
        assert_ne!(t(None).hash(), Clip::Files("a".into()).hash());
    }
}
