//! Las terminales guardadas: un nombre y una carpeta para volver a abrirlas.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Place {
    pub id: u64,
    pub name: String,
    pub dir: PathBuf,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Contents {
    terminal: Vec<Place>,
}

pub struct Saved {
    path: PathBuf,
    /// Cuándo cambió y cuánto ocupaba al leerlo.
    read: Option<(SystemTime, u64)>,
    pub all: Vec<Place>,
}

impl Saved {
    pub fn new(path: PathBuf) -> Self {
        Self { path, read: None, all: vec![] }
    }

    /// Lo vuelve a leer si ha cambiado: puede haber sido otra ventana.
    pub fn refresh(&mut self) -> bool {
        let now = self.path.metadata().ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        if now == self.read {
            return false;
        }
        self.read = now;
        self.all = self.load().unwrap_or_else(|e| {
            eprintln!("Terminales guardadas: {e:#}");
            vec![]
        });
        true
    }

    fn load(&self) -> Result<Vec<Place>> {
        if !self.path.try_exists()? {
            return Ok(vec![]);
        }
        let text = std::fs::read_to_string(&self.path)?;
        let contents: Contents = toml::from_str(&text).with_context(|| format!("no se entiende {}", self.path.display()))?;
        Ok(contents.terminal)
    }

    /// Cambia lo que hay ahora en el archivo. Si no se entiende, no lo toca.
    fn change(&mut self, change: impl FnOnce(&mut Vec<Place>)) -> Result<()> {
        let mut terminal = self.load()?;
        change(&mut terminal);
        ui_kit::write_config(&self.path, &Contents { terminal }).context("no se ha podido guardar")?;
        self.refresh();
        Ok(())
    }

    pub fn add(&mut self, name: String, dir: PathBuf) -> Result<u64> {
        // La hora no se repite, aunque se quiten unas y se guarden otras.
        let id = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() as u64;
        self.change(|all| all.push(Place { id, name, dir }))?;
        Ok(id)
    }

    pub fn rename(&mut self, id: u64, name: String) -> Result<()> {
        self.change(|all| all.iter_mut().filter(|p| p.id == id).for_each(|p| p.name = name.clone()))
    }

    pub fn remove(&mut self, id: u64) -> Result<()> {
        self.change(|all| all.retain(|p| p.id != id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dos_ventanas_guardan_sin_pisarse_y_lo_roto_no_se_toca() {
        let path = std::env::temp_dir().join(format!("term-guardadas-{}.toml", std::process::id()));
        let (mut a, mut b) = (Saved::new(path.clone()), Saved::new(path.clone()));
        let one = a.add("servidor".into(), "/srv".into()).unwrap();
        let two = b.add("notas \"raras\"".into(), "/tmp/ñ".into()).unwrap();
        a.rename(one, "web".into()).unwrap();
        b.refresh();
        assert_eq!(b.all.iter().map(|p| (p.id, p.name.as_str())).collect::<Vec<_>>(), [(one, "web"), (two, "notas \"raras\"")]);
        b.remove(one).unwrap();
        a.refresh();
        assert_eq!(a.all, [Place { id: two, name: "notas \"raras\"".into(), dir: "/tmp/ñ".into() }]);
        std::fs::write(&path, "esto no es").unwrap();
        assert!(a.refresh() && a.all.is_empty() && a.add("x".into(), "/".into()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "esto no es");
        std::fs::remove_file(path).unwrap();
    }
}
