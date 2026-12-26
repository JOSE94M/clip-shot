//! Por dónde anda una pestaña: una carpeta y, como mucho, otra abierta al lado.

use std::path::{Path, PathBuf};

const HISTORY: usize = 100;

#[derive(Clone, PartialEq, Debug)]
pub struct Place {
    pub main: PathBuf,
    pub side: Option<PathBuf>,
}

impl Place {
    pub fn new(main: PathBuf) -> Self {
        Self { main, side: None }
    }

    /// Entrar en una carpeta de la vista principal la abre al lado.
    pub fn beside(&self, dir: PathBuf) -> Self {
        Self { main: self.main.clone(), side: Some(dir) }
    }

    /// Entrar en una carpeta de la vista de al lado avanza un nivel.
    pub fn advance(&self, dir: PathBuf) -> Self {
        Self { main: self.side.clone().unwrap_or_else(|| self.main.clone()), side: Some(dir) }
    }

    /// Vuelve a una carpeta superior y deja al lado la que lleva a donde estaba.
    pub fn back_to(&self, ancestor: &Path) -> Self {
        let next = self.main.strip_prefix(ancestor).ok().and_then(|rest| rest.components().next());
        match next {
            Some(next) => Self { main: ancestor.to_path_buf(), side: Some(ancestor.join(next)) },
            None => self.clone(),
        }
    }
}

/// Los sitios visitados, para ir atrás y adelante.
pub struct History {
    places: Vec<Place>,
    at: usize,
}

impl History {
    pub fn new(place: Place) -> Self {
        Self { places: vec![place], at: 0 }
    }

    pub fn now(&self) -> &Place {
        &self.places[self.at]
    }

    pub fn go(&mut self, place: Place) {
        if &place == self.now() {
            return;
        }
        self.places.truncate(self.at + 1);
        self.places.push(place);
        if self.places.len() > HISTORY {
            self.places.remove(0);
        }
        self.at = self.places.len() - 1;
    }

    /// Cierra la de al lado sin que cuente como un paso más.
    pub fn close_side(&mut self) {
        self.places[self.at].side = None;
    }

    pub fn can_move(&self, forward: bool) -> bool {
        if forward { self.at + 1 < self.places.len() } else { self.at > 0 }
    }

    pub fn step(&mut self, forward: bool) {
        if self.can_move(forward) {
            self.at = if forward { self.at + 1 } else { self.at - 1 };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(main: &str, side: &str) -> Place {
        Place { main: main.into(), side: (!side.is_empty()).then(|| side.into()) }
    }

    #[test]
    fn subir_deshace_exactamente_el_avance() {
        let mut seen = vec![Place::new("/a".into()).beside("/a/b".into())];
        for dir in ["/a/b/c", "/a/b/c/d", "/a/b/c/d/e"] {
            seen.push(seen.last().unwrap().advance(dir.into()));
        }
        let mut now = seen.pop().unwrap();
        assert_eq!(now, place("/a/b/c/d", "/a/b/c/d/e"));
        while let Some(expected) = seen.pop() {
            now = now.back_to(now.main.parent().unwrap());
            assert_eq!(now, expected);
        }
    }

    #[test]
    fn saltar_a_una_carpeta_que_no_es_superior_no_hace_nada() {
        let now = place("/a/b", "");
        assert_eq!(now.back_to(Path::new("/x")), now);
        assert_eq!(now.back_to(Path::new("/a/b")), now);
    }

    #[test]
    fn atras_y_adelante() {
        let mut h = History::new(place("/a", ""));
        h.go(place("/a", "/a/b"));
        h.go(place("/a", "/a/b"));
        h.go(place("/a/b", "/a/b/c"));
        h.step(false);
        assert_eq!(h.now(), &place("/a", "/a/b"));
        h.step(true);
        h.step(true);
        assert_eq!(h.now(), &place("/a/b", "/a/b/c"));
        h.step(false);
        h.step(false);
        h.step(false);
        assert_eq!(h.now(), &place("/a", ""));
        // Ir a otro sitio olvida lo que quedaba por delante.
        h.go(place("/z", ""));
        assert!(!h.can_move(true) && h.can_move(false));
        for i in 0..300 {
            h.go(place(&format!("/{i}"), ""));
        }
        assert_eq!((h.places.len(), h.now()), (HISTORY, &place("/299", "")));
    }
}
