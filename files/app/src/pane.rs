//! Lo que se ve de una carpeta: su contenido, el orden y lo elegido.

use crate::{
    Waker,
    folder::{self, By, Entry, Message},
    mosaic::Mosaic,
    watch::{Watch, Watcher},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError},
    },
    time::Instant,
};
use ui_kit::egui::Key;

/// Filas que salta Av Pág.
const PAGE: usize = 12;

/// Cómo se enseña cualquier carpeta.
#[derive(Clone, Copy, PartialEq)]
pub struct Order {
    pub by: By,
    pub descending: bool,
    pub tiles: bool,
    pub hidden: bool,
}

pub struct Pane {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    /// Posiciones en `entries`: lo que va en grande y lo que va en la lista.
    pub media: Vec<u32>,
    pub rows: Vec<u32>,
    pub error: Option<String>,
    /// Ya se ha leído entera alguna vez.
    pub listed: bool,
    pub opened: Instant,
    /// Todas las fotos a la vista, aunque haya ficheros debajo.
    pub expanded: bool,
    pub picked: Option<PathBuf>,
    /// Hay que desplazarse hasta lo elegido.
    pub reveal: bool,
    /// Espacio libre y total del disco.
    pub disk: (u64, u64),
    /// El mosaico y cuántas piezas enseñaba el último fotograma.
    pub mosaic: Mosaic,
    pub shown: usize,
    incoming: Option<Receiver<Message>>,
    /// Al releer, la lista nueva se junta aquí para no dejar la vista en blanco.
    fresh: Option<Vec<Entry>>,
    watch: Option<Watch>,
    stale: bool,
}

impl Pane {
    pub fn open(dir: PathBuf, watcher: &Arc<Watcher>, waker: &Waker) -> Self {
        Self {
            incoming: Some(folder::read(dir.clone(), watcher.clone(), waker.clone())),
            dir,
            entries: vec![],
            media: vec![],
            rows: vec![],
            error: None,
            listed: false,
            opened: Instant::now(),
            expanded: false,
            picked: None,
            reveal: false,
            disk: (0, 0),
            mosaic: Mosaic::Narrow,
            shown: 0,
            fresh: None,
            watch: None,
            stale: false,
        }
    }

    pub fn sort(&mut self, o: Order) {
        let seen = |e: &Entry| o.hidden || !e.hidden;
        let big = |e: &Entry| o.tiles && e.kind.is_media();
        self.media = folder::order(&self.entries, o.by, o.descending, |e| seen(e) && big(e));
        self.rows = folder::order(&self.entries, o.by, o.descending, |e| seen(e) && !big(e));
    }

    pub fn len(&self) -> usize {
        self.media.len() + self.rows.len()
    }

    /// Si `id` es el aviso de esta carpeta (o de cualquiera), queda por releer.
    pub fn changed(&mut self, id: Option<i32>) {
        self.stale |= id.is_none_or(|id| self.watch.as_ref().is_some_and(|w| w.is(id)));
    }

    /// Recoge lo que ya se ha leído y relee si ha cambiado. Devuelve si falta algo.
    pub fn receive(&mut self, order: Order, watcher: &Arc<Watcher>, waker: &Waker) -> bool {
        let mut dirty = false;
        while let Some(rx) = &self.incoming {
            match rx.try_recv() {
                Ok(Message::Watching(watch)) => self.watch = Some(watch),
                Ok(Message::Entries(mut more)) => match &mut self.fresh {
                    Some(fresh) => fresh.append(&mut more),
                    None => {
                        self.entries.append(&mut more);
                        dirty = true;
                    }
                },
                Ok(Message::Listed(result)) => {
                    self.listed = true;
                    if let Some(fresh) = self.fresh.take() {
                        // Los recuentos llegan después: mientras, valen los de antes.
                        let old: HashMap<_, _> = self.entries.drain(..).filter_map(|e| Some((e.path, e.count?))).collect();
                        self.entries = fresh;
                        self.entries.iter_mut().for_each(|e| e.count = old.get(&e.path).copied());
                    }
                    match result {
                        Ok(disk) => (self.disk, self.error) = (disk, None),
                        Err(e) => {
                            self.entries.clear();
                            self.error = Some(e);
                        }
                    }
                    if self.picked.as_ref().is_some_and(|p| !self.entries.iter().any(|e| &e.path == p)) {
                        self.picked = None;
                    }
                    dirty = true;
                }
                Ok(Message::Count(i, count)) => self.entries[i].count = Some(count),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.incoming = None,
            }
        }
        if dirty {
            self.sort(order);
        }
        if self.stale && self.incoming.is_none() {
            self.stale = false;
            self.fresh = Some(Vec::with_capacity(self.entries.len()));
            self.incoming = Some(folder::read(self.dir.clone(), watcher.clone(), waker.clone()));
        }
        self.incoming.is_some()
    }

    pub fn entry(&self) -> Option<&Entry> {
        let picked = self.picked.as_ref()?;
        self.entries.iter().find(|e| &e.path == picked)
    }

    /// Lo que se ve, en orden: primero las piezas y después las filas.
    pub fn at(&self, i: usize) -> Option<&Entry> {
        let n = if i < self.shown { self.media.get(i) } else { self.rows.get(i - self.shown) };
        Some(&self.entries[*n? as usize])
    }

    fn position(&self) -> Option<usize> {
        let picked = self.picked.as_ref()?;
        (0..self.shown + self.rows.len()).find(|i| self.at(*i).is_some_and(|e| &e.path == picked))
    }

    pub fn pick(&mut self, path: PathBuf) {
        self.picked = Some(path);
        self.reveal = true;
    }

    /// Mueve lo elegido con el teclado. Devuelve `false` si no hay adónde ir.
    pub fn step(&mut self, key: Key) -> bool {
        let total = self.shown + self.rows.len();
        let to = match (self.position(), key) {
            _ if total == 0 => None,
            (None, Key::ArrowLeft | Key::ArrowRight) => None,
            (None, Key::End) | (_, Key::End) => Some(total - 1),
            (None, _) | (_, Key::Home) => Some(0),
            (Some(i), Key::PageDown) => Some((i + PAGE).min(total - 1)),
            (Some(i), Key::PageUp) => Some(i.saturating_sub(PAGE)),
            (Some(i), _) => self.neighbour(i, key).filter(|n| *n < total),
        };
        let Some(path) = to.and_then(|i| self.at(i)).map(|e| e.path.clone()) else { return false };
        self.pick(path);
        true
    }

    fn neighbour(&self, i: usize, key: Key) -> Option<usize> {
        if i >= self.shown {
            return match key {
                Key::ArrowDown => Some(i + 1),
                Key::ArrowUp => i.checked_sub(1),
                _ => None,
            };
        }
        let [x, y, w, h] = self.mosaic.tile(i);
        let covers = |x: usize, y: usize| {
            (0..self.shown).find(|n| {
                let [a, b, w, h] = self.mosaic.tile(*n);
                (a..a + w).contains(&x) && (b..b + h).contains(&y)
            })
        };
        match key {
            Key::ArrowLeft => covers(x.checked_sub(1)?, y),
            Key::ArrowRight => covers(x + w, y),
            Key::ArrowUp => covers(x, y.checked_sub(1)?),
            // Debajo puede no haber pieza si la última fila está a medias.
            _ => covers(x, y + h).or(Some(self.shown)),
        }
    }

    /// Elige lo primero que empieza por `text`, que ya viene sin acentos.
    pub fn find(&mut self, text: &str) {
        let all = self.media.iter().chain(&self.rows).map(|i| &self.entries[*i as usize]);
        if let Some(path) = all.into_iter().find(|e| e.key.starts_with(text)).map(|e| e.path.clone()) {
            self.expanded |= self.is_folded(&path);
            self.pick(path);
        }
    }

    fn is_folded(&self, path: &Path) -> bool {
        self.media.iter().skip(self.shown).any(|i| self.entries[*i as usize].path == path)
    }
}
