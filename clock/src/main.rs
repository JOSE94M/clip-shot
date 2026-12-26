//! clock-rs: cuentas atrás y alarmas.

mod alerts;
mod ring;
mod schedule;
mod settings;
mod window;

use alerts::{Kind, Store, digits, local, now, parse_duration, spoken};
use anyhow::{Context, Result, bail};
use ui_kit::Placement;

const HELP: &str = "clock-rs: cuentas atrás y alarmas

Uso: clock-rs [orden]

  (sin orden)              abre la ventana
  timer <tiempo> [nombre]  empieza una cuenta atrás: 10 (minutos), 45s, «1h 30m»
  list                     muestra lo que hay programado
  version                  muestra la versión

Los avisos los lanza systemd: suenan aunque la ventana esté cerrada.
Con el equipo suspendido o apagado, avisan al volver.";

fn main() -> Result<()> {
    ui_kit::load_theme("clock-rs");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let store = Store::open();
    match args.as_slice() {
        [] => {
            let (width, height) = window::SIZE;
            let placement = Placement::Toplevel { title: "Reloj".into(), app_id: "clock-rs".into(), width, height };
            ui_kit::run(&mut window::Clock::new(store), placement, None)
        }
        ["timer", time, name @ ..] => {
            let total = parse_duration(time).context("tiempo no válido: usa 10, 45s o «1h 30m»")?;
            store.update(|l| alerts::add(l, &name.join(" "), Kind::Timer { total, left: total }, now()))?;
            schedule::sync(&store)?;
            println!("Sonará en {}.", spoken(total));
            Ok(())
        }
        ["list"] => {
            for a in store.load()? {
                let when = match (&a.kind, a.at) {
                    (_, Some(at)) => local(at).format("%d/%m/%Y %H:%M:%S").to_string(),
                    (Kind::Timer { left, .. }, None) => format!("en pausa, quedan {}", digits(*left)),
                    (Kind::Alarm { .. }, None) => "apagada".into(),
                };
                println!("{when}\t{}", a.title());
            }
            Ok(())
        }
        // Orden interna: la lanza systemd.
        ["due"] => ring::run(store),
        ["version" | "--version" | "-V"] => {
            println!("clock-rs {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["help" | "--help" | "-h"] => {
            println!("{HELP}");
            Ok(())
        }
        other => bail!("orden desconocida: {}\n\n{HELP}", other.join(" ")),
    }
}
