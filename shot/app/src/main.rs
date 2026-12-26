//! shot-rs: capturas de pantalla con anotaciones.

use anyhow::{Result, bail};
use shot_capture::Frame;
use shot_config::Config;
use shot_export::Picture;
use shot_ui::{Outcome, Overlay, Pin, Settings, Shot};
use ui_kit::Placement;

const HELP: &str = "shot-rs: capturas de pantalla

Uso: shot-rs <orden>

  region        elige una zona, anótala y cópiala o guárdala (también --region)
  full          captura todos los monitores
  window        captura la ventana activa
  settings      ajustes

Con «--save», full y window guardan en disco en vez de copiar.

Asigna «shot-rs region» a un atajo (p. ej. Impr Pant) en los ajustes de tu escritorio.
Configuración: ~/.config/shot-rs/config.toml";

fn main() -> Result<()> {
    ui_kit::load_theme("shot-rs");
    let args: Vec<String> = std::env::args().skip(1).map(|a| a.trim_start_matches("--").to_owned()).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["region"] => region(),
        ["full"] => direct(shot_capture::stitch(shot_capture::outputs(config().show_cursor)?), false),
        ["full", "save"] => direct(shot_capture::stitch(shot_capture::outputs(config().show_cursor)?), true),
        ["window"] => direct(shot_capture::active_window(config().show_cursor)?, false),
        ["window", "save"] => direct(shot_capture::active_window(config().show_cursor)?, true),
        ["settings"] => {
            let (width, height) = Settings::SIZE;
            let placement =
                Placement::Toplevel { title: "Ajustes de capturas".into(), app_id: "shot-rs".into(), width, height };
            ui_kit::run(&mut Settings::new(Config::load()?), placement, None)
        }
        ["serve-clipboard"] => shot_export::serve_clipboard(),
        ["version" | "V"] => {
            println!("shot-rs {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        [] | ["help" | "h" | "-h"] => {
            println!("{HELP}");
            Ok(())
        }
        other => bail!("orden desconocida: {}\n\n{HELP}", other.join(" ")),
    }
}

/// Una configuración estropeada no debe impedir capturar.
fn config() -> Config {
    Config::load().unwrap_or_else(|e| {
        eprintln!("se usan los valores de fábrica: {e:#}");
        Config::default()
    })
}

fn region() -> Result<()> {
    // Una segunda pulsación del atajo capturaría esta misma interfaz.
    let lock = std::env::var_os("XDG_RUNTIME_DIR")
        .and_then(|dir| std::fs::File::create(std::path::Path::new(&dir).join("shot-rs.lock")).ok());
    if lock.as_ref().is_some_and(|f| matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock))) {
        return Ok(());
    }
    let initial = config();
    let mut overlay = Overlay::new(shot_capture::outputs(initial.show_cursor)?, &initial);
    ui_kit::run(&mut overlay, Placement::EveryOutput, None)?;
    drop(lock);
    match overlay.outcome() {
        Outcome::Cancel => Ok(()),
        Outcome::Copy(shot) => shot_export::copy(&picture(shot)),
        Outcome::Save(shot) => save(&picture(shot), &config()),
        Outcome::Pin(shot) => {
            let output = Some(shot.output.clone()).filter(|o| !o.is_empty());
            let (width, height) = shot.logical;
            ui_kit::run(&mut Pin::new(shot), Placement::Floating { output, width, height }, None)
        }
    }
}

fn direct(frame: Frame, to_disk: bool) -> Result<()> {
    let pic = Picture { width: frame.width, height: frame.height, rgba: frame.pixels };
    if to_disk { save(&pic, &config()) } else { shot_export::copy(&pic) }
}

fn picture(shot: Shot) -> Picture {
    Picture { width: shot.width, height: shot.height, rgba: shot.rgba }
}

fn save(pic: &Picture, config: &Config) -> Result<()> {
    let path = shot_export::save(pic, config)?;
    println!("{}", path.display());
    if config.copy_on_save {
        shot_export::copy(pic)?;
    }
    if config.notify
        && let Err(e) = shot_export::notify_saved(&path)
    {
        eprintln!("sin aviso de escritorio: {e:#}");
    }
    Ok(())
}
