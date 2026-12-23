//! Captura de monitores y ventanas.
//!
//! Orden: `ext-image-copy-capture` (COSMIC, KDE, wlroots recientes),
//! `wlr-screencopy` (Hyprland, Sway) y, si no hay ninguno, el portal de
//! escritorio, que puede pedir confirmación.

mod portal;
mod wayland;

use anyhow::{Context, Result, bail};

/// Imagen RGBA opaca de un monitor o de una ventana.
#[derive(Clone)]
pub struct Frame {
    /// Nombre del monitor (`HDMI-A-1`); vacío si es una ventana.
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    /// Posición y tamaño lógicos en el escritorio.
    pub logical: [i32; 4],
}

pub fn outputs(cursor: bool) -> Result<Vec<Frame>> {
    let mut session = wayland::Session::connect()?;
    let frames = match session.capture_outputs(cursor) {
        Ok(frames) => frames,
        Err(direct) => {
            let areas = session.areas();
            portal::capture(&areas).with_context(|| format!("captura directa no disponible ({direct:#})"))?
        }
    };
    if frames.is_empty() {
        bail!("no hay ningún monitor");
    }
    Ok(frames)
}

pub fn active_window(cursor: bool) -> Result<Frame> {
    wayland::Session::connect()?.capture_active_window(cursor)
}

/// Une varios monitores en una sola imagen, según su posición.
pub fn stitch(mut frames: Vec<Frame>) -> Frame {
    if frames.len() == 1 {
        return frames.remove(0);
    }
    let scale = |f: &Frame| f.width as f32 / f.logical[2].max(1) as f32;
    let k = frames.iter().map(scale).fold(1.0, f32::max);
    let x0 = frames.iter().map(|f| f.logical[0]).min().unwrap_or(0);
    let y0 = frames.iter().map(|f| f.logical[1]).min().unwrap_or(0);
    let px = |v: i32| (v as f32 * k).round() as u32;
    let width = frames.iter().map(|f| px(f.logical[0] - x0 + f.logical[2])).max().unwrap_or(1);
    let height = frames.iter().map(|f| px(f.logical[1] - y0 + f.logical[3])).max().unwrap_or(1);
    let mut out = image::RgbaImage::from_pixel(width, height, image::Rgba([0, 0, 0, 255]));
    for f in frames {
        let (w, h) = (px(f.logical[2]).max(1), px(f.logical[3]).max(1));
        let (x, y) = (px(f.logical[0] - x0) as i64, px(f.logical[1] - y0) as i64);
        let Some(mut img) = image::RgbaImage::from_raw(f.width, f.height, f.pixels) else { continue };
        if (w, h) != img.dimensions() {
            img = image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle);
        }
        image::imageops::replace(&mut out, &img, x, y);
    }
    let logical = [x0, y0, (width as f32 / k) as i32, (height as f32 / k) as i32];
    Frame { name: String::new(), width, height, pixels: out.into_raw(), logical }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(x: i32, w: u32, h: u32, scale: u32, color: u8) -> Frame {
        Frame {
            name: String::new(),
            width: w * scale,
            height: h * scale,
            pixels: [color, 0, 0, 255].repeat((w * h * scale * scale) as usize),
            logical: [x, 0, w as i32, h as i32],
        }
    }

    #[test]
    fn une_monitores_con_distinta_escala_y_origen_negativo() {
        let out = stitch(vec![frame(-10, 10, 8, 1, 50), frame(0, 6, 4, 2, 200)]);
        assert_eq!((out.width, out.height), (32, 16));
        let at = |x: usize, y: usize| out.pixels[(y * 32 + x) * 4];
        assert_eq!((at(0, 0), at(19, 15), at(20, 0), at(31, 7)), (50, 50, 200, 200));
        assert_eq!(at(25, 12), 0, "hueco sin monitor");
    }
}
