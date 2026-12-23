//! Arranque automático: servicio de systemd y, como respaldo, XDG autostart.
//! Si arrancan los dos, el segundo ve el bloqueo y termina sin hacer nada.

use anyhow::{Context, Result};
use std::{fs, path::PathBuf, process::Command};

const NAME: &str = "clip-rs";

fn config_home() -> PathBuf {
    clip_core::config_dir().parent().map(PathBuf::from).unwrap_or_default()
}

fn paths() -> (PathBuf, PathBuf) {
    let base = config_home();
    (base.join(format!("systemd/user/{NAME}.service")), base.join(format!("autostart/{NAME}.desktop")))
}

fn systemctl(args: &[&str]) -> bool {
    Command::new("systemctl").arg("--user").args(args).status().is_ok_and(|s| s.success())
}

pub fn enable() -> Result<()> {
    let exe = std::env::current_exe()?;
    let exe = exe.to_str().context("la ruta del programa no es UTF-8")?;
    let (unit, desktop) = paths();
    for (path, template) in [
        (&unit, include_str!("../../../packaging/clip-rs.service")),
        (&desktop, include_str!("../../../packaging/clip-rs-autostart.desktop")),
    ] {
        fs::create_dir_all(path.parent().context("ruta sin carpeta")?)?;
        fs::write(path, template.replace("/usr/bin/clip-rs", exe))?;
        println!("Creado {}", path.display());
    }
    if systemctl(&["daemon-reload"]) && systemctl(&["enable", "--now", NAME]) {
        println!("clip-rs está en marcha y arrancará al iniciar sesión.");
    } else {
        println!("systemd no está disponible: arrancará por XDG autostart en la próxima sesión.");
    }
    Ok(())
}

pub fn disable() -> Result<()> {
    systemctl(&["disable", "--now", NAME]);
    let (unit, desktop) = paths();
    for path in [unit, desktop] {
        if path.exists() {
            fs::remove_file(&path)?;
            println!("Borrado {}", path.display());
        }
    }
    systemctl(&["daemon-reload"]);
    Ok(())
}
