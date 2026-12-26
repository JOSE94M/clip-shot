//! Vista previa con la barra espaciadora: imagen, primera página, un momento
//! del vídeo o principio de un texto.

use crate::{Waker, background, folder::Kind, open::is_text, thumbs};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc::Receiver,
};
use ui_kit::egui::{ColorImage, Context, TextureHandle, TextureOptions};

/// Lo que se lee de un texto: nadie repasa más en una vista previa.
const TEXT: usize = 256 << 10;
/// Una línea de un megabyte haría lento cada fotograma.
const LINE: usize = 400;

pub enum Content {
    Loading,
    Image(TextureHandle),
    Text { lines: Vec<String>, cut: bool },
    Nothing(String),
}

enum Found {
    Image(ColorImage),
    Text { lines: Vec<String>, cut: bool },
    Nothing(String),
}

pub struct Preview {
    pub path: PathBuf,
    pub content: Content,
    incoming: Receiver<Found>,
}

impl Preview {
    /// `max`: píxeles que caben en la ventana.
    pub fn new(path: PathBuf, kind: Kind, max: [u32; 2], waker: &Waker) -> Self {
        let file = path.clone();
        let incoming = background(waker, move || read(&file, kind, max));
        Self { path, content: Content::Loading, incoming }
    }

    pub fn receive(&mut self, ctx: &Context) {
        if let Ok(read) = self.incoming.try_recv() {
            self.content = match read {
                Found::Image(i) => Content::Image(ctx.load_texture("vista previa", i, TextureOptions::LINEAR)),
                Found::Text { lines, cut } => Content::Text { lines, cut },
                Found::Nothing(why) => Content::Nothing(why),
            };
        }
    }
}

fn read(path: &Path, kind: Kind, max: [u32; 2]) -> Found {
    let nothing = |why: &str| Found::Nothing(why.into());
    match fs::metadata(path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return nothing("Esto no se puede previsualizar."),
        Err(_) => return nothing("El archivo ya no existe o no se puede leer."),
    }
    if kind.is_media()
        && let Ok(image) = thumbs::fit(path, max)
    {
        return Found::Image(image);
    }
    let mut start = Vec::new();
    if File::open(path).and_then(|f| f.take(TEXT as u64 + 1).read_to_end(&mut start)).is_err() {
        return nothing("No tienes permiso para leer este archivo.");
    }
    if start.is_empty() {
        return nothing("El archivo está vacío.");
    }
    let cut = start.len() > TEXT;
    start.truncate(TEXT);
    if !is_text(&start) {
        return nothing("No hay vista previa para este tipo de archivo.");
    }
    let short = |line: &str| match line.char_indices().nth(LINE) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line.to_string(),
    };
    Found::Text { lines: String::from_utf8_lossy(&start).lines().map(|l| short(&l.replace('\t', "    "))).collect(), cut }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lo_enorme_se_corta_y_lo_danado_se_explica() {
        let dir = crate::test_dir("previa");
        let see = |name: &str, kind: Kind, data: &[u8]| {
            fs::write(dir.join(name), data).unwrap();
            read(&dir.join(name), kind, [800, 600])
        };
        let Found::Text { lines, cut } = see("largo.log", Kind::Text, "ñandú\n".repeat(200_000).as_bytes()) else { panic!() };
        assert!(cut && lines[0] == "ñandú" && lines.len() < 40_000);
        let Found::Text { lines, cut } = see("linea.json", Kind::Code, "ñ".repeat(100_000).as_bytes()) else { panic!() };
        assert!(!cut && lines.len() == 1 && lines[0].chars().count() == LINE + 1);
        assert!(matches!(see("rota.png", Kind::Photo, &[0x89, b'P', 0, 1, 2]), Found::Nothing(_)));
        assert!(matches!(see("vacio", Kind::Other, b""), Found::Nothing(_)));
        assert!(matches!(read(Path::new("/dev/zero"), Kind::Other, [8, 8]), Found::Nothing(_)));
        image::RgbImage::from_pixel(3000, 1000, image::Rgb([9, 9, 9])).save(dir.join("ancha.jpg")).unwrap();
        let Found::Image(image) = read(&dir.join("ancha.jpg"), Kind::Photo, [800, 600]) else { panic!() };
        assert_eq!(image.resolution(), [800, 267]);
        fs::remove_dir_all(dir).unwrap();
    }
}
