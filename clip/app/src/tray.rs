use crate::daemon::Daemon;
use clip_core::Config;
use ksni::{MenuItem, blocking::TrayMethods, menu::StandardItem};
use std::{
    process::{Command, Stdio},
    sync::Arc,
};

struct Tray(Arc<Daemon>);

/// Icono en la bandeja. Si el escritorio no tiene bandeja, no pasa nada.
pub fn start(daemon: Arc<Daemon>) {
    let _ = std::thread::Builder::new().name("bandeja".into()).stack_size(256 * 1024).spawn(move || {
        if let Err(e) = Tray(daemon).assume_sni_available(true).spawn() {
            eprintln!("sin icono en la bandeja: {e}");
        }
    });
}

/// Lanza un programa y recoge su salida para no dejar procesos zombis.
fn launch(program: &str, args: &[&std::ffi::OsStr]) {
    let child = Command::new(program).args(args).stdin(Stdio::null()).spawn();
    match child {
        Ok(mut c) => drop(std::thread::spawn(move || c.wait())),
        Err(e) => eprintln!("no se puede abrir {program}: {e}"),
    }
}

fn open_popup() {
    if let Ok(exe) = std::env::current_exe() {
        launch(&exe.to_string_lossy(), &["toggle".as_ref()]);
    }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "clip-rs".into()
    }

    fn title(&self) -> String {
        "Portapapeles".into()
    }

    fn icon_name(&self) -> String {
        if self.0.paused() { "media-playback-pause-symbolic" } else { "clip-rs" }.into()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        open_popup();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let item = |label: &str, run: fn(&mut Self)| {
            StandardItem { label: label.into(), activate: Box::new(run), ..Default::default() }.into()
        };
        let pause = if self.0.paused() { "Reanudar" } else { "Pausar" };
        vec![
            item("Abrir historial", |_| open_popup()),
            item(pause, |t| t.0.set_paused(!t.0.paused())),
            item("Vaciar historial", |t| {
                if let Err(e) = t.0.clear() {
                    eprintln!("no se ha podido vaciar: {e:#}");
                }
            }),
            MenuItem::Separator,
            item("Editar configuración", |_| launch("xdg-open", &[Config::path().as_os_str()])),
        ]
    }
}
