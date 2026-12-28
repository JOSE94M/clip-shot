//! Salida de las capturas: portapapeles, disco y aviso de escritorio.

mod notify;
pub use notify::notify_saved;

use anyhow::{Context, Result};
use clip_core::{ClipEvent, ClipboardBackend};
use image::{ExtendedColorType, ImageEncoder, codecs};
use shot_config::{Config, Format};
use std::{
    io::{Read, Write},
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{Arc, mpsc},
};

/// Imagen RGBA terminada.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub fn encode(pic: &Picture, format: Format, jpeg_quality: u8) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let (w, h) = (pic.width, pic.height);
    let rgb = || pic.rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect::<Vec<u8>>();
    match format {
        Format::Png => {
            use codecs::png::{CompressionType, FilterType, PngEncoder};
            // Sin canal alfa: una captura siempre es opaca.
            PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive)
                .write_image(&rgb(), w, h, ExtendedColorType::Rgb8)?
        }
        Format::Jpeg => codecs::jpeg::JpegEncoder::new_with_quality(&mut out, jpeg_quality.clamp(1, 100))
            .write_image(&rgb(), w, h, ExtendedColorType::Rgb8)?,
        Format::Webp => {
            codecs::webp::WebPEncoder::new_lossless(&mut out).write_image(&rgb(), w, h, ExtendedColorType::Rgb8)?
        }
    }
    Ok(out)
}

pub fn save(pic: &Picture, config: &Config) -> Result<PathBuf> {
    let bytes = encode(pic, config.format, config.jpeg_quality)?;
    let dir = &config.save_dir;
    std::fs::create_dir_all(dir).with_context(|| format!("no se puede crear {}", dir.display()))?;
    let path = config.new_path();
    // `create_new`: nunca se pisa una captura anterior.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .with_context(|| format!("no se puede guardar {}", path.display()))?;
    file.write_all(&bytes)?;
    Ok(path)
}

/// Copia la imagen. clip-rs la guarda y se queda como dueño del portapapeles;
/// si no está en marcha, lo hace un proceso propio que vive hasta que se
/// copie otra cosa.
pub fn copy(pic: &Picture) -> Result<()> {
    let png = encode(pic, Format::Png, 0)?;
    if clip_ipc::push_image("image/png", "shot-rs", &png).is_ok() {
        return Ok(());
    }
    let mut child = Command::new(std::env::current_exe()?)
        .arg("serve-clipboard")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .process_group(0)
        .spawn()?;
    child.stdin.take().context("sin entrada")?.write_all(&png)?;
    Ok(())
}

/// Orden interna: sirve por el portapapeles el PNG que llega por la entrada.
pub fn serve_clipboard() -> Result<()> {
    let mut png = Vec::new();
    std::io::stdin().read_to_end(&mut png)?;
    let (tx, _events) = mpsc::channel::<ClipEvent>();
    let clipboard = clip_wayland::WaylandClipboard::start(|| 0, tx)?;
    // Al perder el portapapeles se suelta el proveedor y, con él, `alive`.
    let (alive, lost) = mpsc::channel::<()>();
    let provider = move |_: &str| {
        let _keep = &alive;
        png.clone()
    };
    clipboard.set(vec!["image/png".into()], Arc::new(provider))?;
    let _ = lost.recv();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture() -> Picture {
        let rgba = (0..40 * 30).flat_map(|i| [(i % 256) as u8, 100, 200, 255]).collect();
        Picture { width: 40, height: 30, rgba }
    }

    #[test]
    fn png_y_webp_no_pierden_calidad() {
        let pic = picture();
        for f in [Format::Png, Format::Webp] {
            let img = image::load_from_memory(&encode(&pic, f, 0).unwrap()).unwrap().into_rgba8();
            assert_eq!(img.into_raw(), pic.rgba, "{f:?}");
        }
        let jpeg = image::load_from_memory(&encode(&pic, Format::Jpeg, 90).unwrap()).unwrap();
        assert_eq!((jpeg.width(), jpeg.height()), (40, 30));
    }

    #[test]
    fn guardar_dos_veces_no_pisa() {
        let dir = std::env::temp_dir().join(format!("shot-export-test-{}", std::process::id()));
        let config = Config { save_dir: dir.clone(), filename: "fija".into(), ..Config::default() };
        let a = save(&picture(), &config).unwrap();
        let b = save(&picture(), &config).unwrap();
        assert_ne!(a, b);
        assert!(a.exists() && b.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
