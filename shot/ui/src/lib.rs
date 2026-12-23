//! Interfaz de shot-rs: selector y editor, captura fijada y ajustes.

mod overlay;
mod pin;
mod settings;
mod toolbar;

pub use overlay::{Outcome, Overlay};
pub use pin::Pin;
pub use settings::Settings;

/// Recorte terminado, con su sitio en pantalla.
pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub output: String,
    /// Esquina y tamaño en puntos.
    pub x: i32,
    pub y: i32,
    pub logical: (u32, u32),
}

#[cfg(test)]
mod tests;
