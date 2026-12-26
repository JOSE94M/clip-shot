//! files-rs: ver y abrir carpetas. No modifica ningún archivo del usuario.

mod folder;
mod look;
mod mosaic;
mod open;
mod pane;
mod place;
mod places;
mod preview;
mod settings;
mod thumbs;
mod view;
mod watch;
mod window;

use anyhow::{Context as _, Result, bail};
use std::{
    path::PathBuf,
    sync::{
        Arc, OnceLock,
        mpsc::{Receiver, channel},
    },
};
use ui_kit::{Placement, egui::Context};

const HELP: &str = "files-rs: ver y abrir carpetas

Uso: files-rs [carpeta o archivo]

  (sin nada)     abre tu carpeta personal
  <carpeta>      la abre
  <archivo>      abre su carpeta y lo deja elegido
  version        muestra la versión";

/// Despierta la ventana desde otro hilo cuando hay algo nuevo que enseñar.
#[derive(Clone, Default)]
pub struct Waker(Arc<OnceLock<Context>>);

impl Waker {
    pub fn wake(&self) {
        // Antes del primer fotograma no hace falta: ese ya lo recogerá.
        if let Some(ctx) = self.0.get() {
            ctx.request_repaint();
        }
    }
}

/// Hace algo lento sin parar la ventana. Soltar el receptor descarta el resultado.
pub fn background<T: Send + 'static>(waker: &Waker, work: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = channel();
    let waker = waker.clone();
    std::thread::spawn(move || {
        let _ = tx.send(work());
        waker.wake();
    });
    rx
}

/// Lo grande (fotos sin reducir) se devuelve al sistema en cuanto se suelta.
fn save_memory() {
    // SAFETY: solo cambia ajustes del asignador, antes de crear ningún hilo.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 256 << 10);
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

fn main() -> Result<()> {
    save_memory();
    // El de la maqueta elegida («Noche»).
    ui_kit::load_theme_or(settings::APP, ui_kit::Theme::preset(4));
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let start = match args.as_slice() {
        [] => places::home(),
        [one] => match one.to_str() {
            Some("version" | "--version" | "-V") => {
                println!("files-rs {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some("help" | "--help" | "-h") => {
                println!("{HELP}");
                return Ok(());
            }
            text => {
                let path = text.and_then(places::from_uri).unwrap_or_else(|| PathBuf::from(one));
                path.canonicalize().or_else(|_| std::path::absolute(&path)).context("ruta no válida")?
            }
        },
        _ => bail!("solo se puede abrir un sitio cada vez\n\n{HELP}"),
    };
    let config = settings::Config::load().unwrap_or_else(|e| {
        eprintln!("Ajustes de fábrica: {e:#}");
        Default::default()
    });
    let cache = places::xdg("XDG_CACHE_HOME", ".cache").join("thumbnails");
    let (width, height) = window::SIZE;
    let placement = Placement::Toplevel { title: "Archivos".into(), app_id: settings::APP.into(), width, height };
    ui_kit::run(&mut window::Files::new(start, config, cache), placement, None)
}

/// Carpeta temporal vacía para una prueba.
#[cfg(test)]
pub fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("files-rs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
