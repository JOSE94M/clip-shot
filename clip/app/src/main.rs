//! clip-rs: historial del portapapeles.

mod autostart;
mod daemon;
mod keyring;
mod tray;

use anyhow::{Context, Result, bail};
use clip_core::{Config, data_dir};
use clip_ipc::{Reply, Request};
use clip_storage::Store;
use clip_ui::{Action, Popup};
use std::os::fd::AsFd;

const HELP: &str = "clip-rs: historial del portapapeles

Uso: clip-rs [orden]

  toggle        abre o cierra la ventana (también --toggle)
  daemon        vigila el portapapeles en segundo plano
  status        muestra si está en marcha y cuánto guarda
  pause         deja de guardar, o vuelve a hacerlo
  clear         borra todo lo que no esté fijado
  autostart on|off   arranque automático al iniciar sesión

Asigna «clip-rs toggle» a un atajo (p. ej. Super+V) en los ajustes de tu escritorio.
Configuración: ~/.config/clip-rs/config.toml";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(|a| a.trim_start_matches("--")).collect();
    match args.as_slice() {
        ["toggle"] => toggle(),
        ["daemon"] => daemon::run(),
        ["status"] => {
            let r = clip_ipc::call(&Request::Status)?;
            println!("En marcha{}. {} entradas.", if r.paused { ", en pausa" } else { "" }, r.count);
            Ok(())
        }
        ["pause"] => {
            let r = clip_ipc::call(&Request::Pause { paused: None })?;
            println!("{}", if r.paused { "En pausa: no se guarda nada." } else { "Guardando." });
            Ok(())
        }
        ["clear"] => clip_ipc::call(&Request::Clear).map(drop),
        ["autostart", "on"] => autostart::enable(),
        ["autostart", "off"] => autostart::disable(),
        ["version" | "V"] => {
            println!("clip-rs {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        [] | ["help" | "h" | "-h"] => {
            println!("{HELP}");
            Ok(())
        }
        other => bail!("orden desconocida: {}\n\n{HELP}", other.join(" ")),
    }
}

/// El propio proceso del atajo dibuja la ventana: al cerrarla termina y toda
/// su memoria se libera. El demonio solo lleva la cuenta de si hay una.
fn toggle() -> Result<()> {
    ui_kit::load_theme("clip-rs");
    let link = clip_ipc::connect()?;
    clip_ipc::send(&link, &Request::Toggle)?;
    let reply: Reply = clip_ipc::recv(&link)?;
    if !reply.open {
        return Ok(());
    }
    let config = Config::load().unwrap_or_default();
    let store = Store::open(&data_dir(), &reply.key.context("el demonio es de otra versión: reinícialo")?)?;
    let act = |action: Action| {
        let req = match action {
            Action::Activate { id, plain, paste } => Request::Activate { id, plain, paste },
            Action::Pin { id, pinned } => Request::Pin { id, pinned },
            Action::Delete { id } => Request::Delete { id },
            Action::Clear => Request::Clear,
            Action::Pause => Request::Pause { paused: None },
        };
        if let Err(e) = clip_ipc::call(&req) {
            eprintln!("{e:#}");
        }
    };
    let mut popup = Popup::new(&store, config.near_cursor, reply.paused, act)?;
    popup.configure(config);
    ui_kit::run(&mut popup, ui_kit::Placement::ActiveOutput, Some(link.as_fd()))
}
