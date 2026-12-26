//! Avisos con systemd de usuario: un temporizador con las próximas horas
//! despierta a `clock-rs due`. Con la ventana cerrada no queda nada en marcha.

use crate::alerts::{Store, now};
use anyhow::{Context, Result, bail};
use std::{fs, io::ErrorKind, path::PathBuf, process::Command, thread::JoinHandle};

const TIMER: &str = "clock-rs.timer";
const SERVICE: &str = "clock-rs.service";

fn units_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    config.unwrap_or_else(|| home.join(".config")).join("systemd/user")
}

fn systemctl(args: &[&str]) -> Result<()> {
    let out = Command::new("systemctl").arg("--user").args(args).output().context("no se encuentra systemctl")?;
    if !out.status.success() {
        bail!("systemd no ha programado el aviso: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

fn service_unit(exe: &str) -> String {
    let exe = exe.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('$', "$$");
    format!(
        "[Unit]\nDescription=Aviso de clock-rs\nPartOf=graphical-session.target\nAfter=graphical-session.target\n\n\
         [Service]\nExecStart=\"{exe}\" due\nRestart=on-failure\nRestartSec=5\n"
    )
}

fn timer_unit(times: &[i64]) -> String {
    // `Persistent` avisa al volver de lo que tocó con el equipo apagado.
    // Va con la sesión gráfica: antes no habría dónde mostrar el aviso.
    let calendar: String = times.iter().map(|t| format!("OnCalendar=@{t}\n")).collect();
    format!(
        "[Unit]\nDescription=Próximos avisos de clock-rs\nPartOf=graphical-session.target\n\n\
         [Timer]\n{calendar}AccuracySec=100ms\nPersistent=true\n\n[Install]\nWantedBy=graphical-session.target\n"
    )
}

/// Deja systemd de acuerdo con lo guardado.
pub fn sync(store: &Store) -> Result<()> {
    let _lock = store.lock("sync.lock")?;
    let mut times: Vec<i64> = store.load()?.iter().filter_map(|a| a.at).collect();
    times.sort_unstable();
    times.dedup();
    let dir = units_dir();
    let (timer, service) = (dir.join(TIMER), dir.join(SERVICE));
    if times.is_empty() {
        if timer.exists() {
            systemctl(&["disable", "--now", TIMER])?;
            for path in [timer, service] {
                match fs::remove_file(path) {
                    Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
                    _ => {}
                }
            }
            systemctl(&["daemon-reload"])?;
        }
        return Ok(());
    }
    let exe = std::env::current_exe()?;
    let units = [(&service, service_unit(&exe.to_string_lossy())), (&timer, timer_unit(&times))];
    if units.iter().any(|(path, text)| fs::read_to_string(path).ok().as_ref() != Some(text)) {
        fs::create_dir_all(&dir)?;
        for (path, text) in &units {
            fs::write(path, text)?;
        }
        systemctl(&["daemon-reload"])?;
        systemctl(&["enable", TIMER])?;
        systemctl(&["restart", TIMER])?;
    }
    // Lo que venció mientras se programaba.
    if times[0] <= now() {
        systemctl(&["start", "--no-block", SERVICE])?;
    }
    Ok(())
}

/// Programaciones en segundo plano: systemd tarda unas décimas y la ventana
/// no debe esperar. Al soltarlo se espera a que terminen.
#[derive(Default)]
pub struct Syncs(Vec<JoinHandle<Result<()>>>);

impl Syncs {
    pub fn start(&mut self, store: &Store) {
        // Las pruebas no tocan el systemd de quien las lanza.
        if cfg!(test) {
            return;
        }
        let store = store.clone();
        self.0.push(std::thread::spawn(move || sync(&store)));
    }

    pub fn take_error(&mut self) -> Option<String> {
        let i = self.0.iter().position(JoinHandle::is_finished)?;
        self.0.swap_remove(i).join().ok()?.err().map(|e| format!("{e:#}"))
    }
}

impl Drop for Syncs {
    fn drop(&mut self) {
        for job in self.0.drain(..) {
            if let Ok(Err(e)) = job.join() {
                eprintln!("{e:#}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unidades() {
        assert!(timer_unit(&[10, 20]).contains("[Timer]\nOnCalendar=@10\nOnCalendar=@20\nAccuracySec"));
        assert!(service_unit("/opt/a b/100%/clock-rs").contains("ExecStart=\"/opt/a b/100%%/clock-rs\" due\n"));
    }
}
