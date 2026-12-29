//! term-rs: la terminal.

#![forbid(unsafe_code)]

mod grid;
mod history;
mod keys;
mod layout;
mod orders;
mod saved;
mod session;
mod settings;
#[cfg(test)]
mod tests;
mod window;

use anyhow::{Context, Result, bail};
use session::Launch;
use settings::{APP, Config};
use std::path::PathBuf;
use ui_kit::{Placement, Theme};

const HELP: &str = "term-rs: terminal para Wayland

Uso: term-rs [opciones] [-e orden argumentos…]

  -w, --working-directory <carpeta>  empieza en esa carpeta
  -e, --                             ejecuta esa orden en lugar del shell
  -h, --help                         muestra esta ayuda
  -V, --version                      muestra la versión";

enum Order {
    Open(Option<PathBuf>, Vec<String>),
    Say(String),
}

fn order(mut args: impl Iterator<Item = String>) -> Result<Order> {
    let mut dir = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-w" | "--working-directory" => {
                let path = args.next().context("falta la carpeta")?;
                dir = Some(std::fs::canonicalize(&path).with_context(|| format!("no se puede abrir {path}"))?);
            }
            "-e" | "--" => {
                let command: Vec<_> = args.collect();
                if command.is_empty() {
                    bail!("falta la orden");
                }
                return Ok(Order::Open(dir, command));
            }
            "help" | "-h" | "--help" => return Ok(Order::Say(HELP.into())),
            "version" | "-V" | "--version" => return Ok(Order::Say(format!("term-rs {}", env!("CARGO_PKG_VERSION")))),
            other => bail!("opción desconocida: {other}\n\n{HELP}"),
        }
    }
    Ok(Order::Open(dir, vec![]))
}

fn main() -> Result<()> {
    let (dir, command) = match order(std::env::args().skip(1))? {
        Order::Say(text) => {
            println!("{text}");
            return Ok(());
        }
        Order::Open(dir, command) => (dir, command),
    };
    ui_kit::save_memory();
    let usual = ["#1B1B1D", "#29292D", "#C9C8CE", "#EAE6FA"];
    ui_kit::load_theme_or(APP, Theme { colors: usual.map(String::from) });
    let config = Config::load().unwrap_or_else(|e| {
        eprintln!("Ajustes de fábrica: {e:#}");
        Config::default()
    });
    let launch = Launch { dir, command, history: config.history };
    let mut app = window::Window::new(config, launch)?;
    let (width, height) = window::SIZE;
    let placement = Placement::Toplevel { title: "Terminal".into(), app_id: APP.into(), width, height };
    let result = ui_kit::run(&mut app, placement, None);
    app.config.keep(&app.saved)?;
    result
}
