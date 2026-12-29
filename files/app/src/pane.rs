//! Lo que se ve de una carpeta: su contenido, el orden y lo elegido.

use crate::{
    Waker,
    folder::{self, By, Entry, Kind, Message},
    net,
    view::Layout,
    watch::{Watch, Watcher},
    window::Keep,
};
use std::{
    collections::{HashMap, HashSet},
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
const EMPTY: &str = "Esta carpeta está vacía.";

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
    /// Donde está el teclado, y todo lo elegido.
    pub picked: Option<PathBuf>,
    pub chosen: HashSet<PathBuf>,
    /// Desde dónde se amplía la selección con Mayús.
    anchor: Option<PathBuf>,
    /// Lo que hay que elegir en cuanto aparezca: lo recién pegado, por ejemplo.
    awaited: Vec<PathBuf>,
    /// Son resultados de una búsqueda: guardan su orden y no se releen.
    pub found: bool,
    /// Es de red: puede no contestar, y no avisa de los cambios.
    pub remote: bool,
    /// Si solo se enseña una parte, cuál.
    keep: Option<Arc<Keep>>,
    /// Qué decir si no hay nada.
    pub empty: &'static str,
    /// Hay que desplazarse hasta lo elegido.
    pub reveal: bool,
    /// Espacio libre y total del disco.
    pub disk: (u64, u64),
    /// Piezas por fila y en total que enseñaba el último fotograma.
    pub across: usize,
    pub shown: usize,
    /// Cómo se colocó, para no perder el sitio al cambiar el tamaño.
    pub layout: Option<Layout>,
    incoming: Option<Receiver<Message>>,
    /// Al releer, la lista nueva se junta aquí para no dejar la vista en blanco.
    fresh: Option<Vec<Entry>>,
    watch: Option<Watch>,
    stale: bool,
}

impl Pane {
    pub fn open(dir: PathBuf, watcher: &Arc<Watcher>, waker: &Waker) -> Self {
        let incoming = Some(folder::read(dir.clone(), watcher.clone(), waker.clone()));
        Self { incoming, ..Self::blank(dir) }
    }

    pub fn found(dir: PathBuf) -> Self {
        Self { found: true, ..Self::blank(dir) }
    }

    fn blank(dir: PathBuf) -> Self {
        Self {
            incoming: None,
            remote: net::is_remote(&dir),
            dir,
            entries: vec![],
            media: vec![],
            rows: vec![],
            error: None,
            listed: false,
            opened: Instant::now(),
            expanded: false,
            picked: None,
            chosen: HashSet::new(),
            anchor: None,
            awaited: vec![],
            found: false,
            keep: None,
            empty: EMPTY,
            reveal: false,
            disk: (0, 0),
            across: 1,
            shown: 0,
            layout: None,
            fresh: None,
            watch: None,
            stale: false,
        }
    }

    /// Enseña solo lo que diga `keep`. Lo que deja de verse deja de estar elegido.
    pub fn limit(&mut self, keep: &Option<Arc<Keep>>, order: Order) {
        if self.keep != *keep {
            self.keep.clone_from(keep);
            self.empty = keep.as_ref().map_or(EMPTY, |k| k.empty());
            self.sort(order);
        }
    }

    pub fn sort(&mut self, o: Order) {
        if self.found {
            return;
        }
        let keep = |e: &Entry| self.keep.as_ref().is_none_or(|k| k.keeps(&e.name, e.kind == Kind::Folder));
        let seen = |e: &Entry| (o.hidden || !e.hidden) && keep(e);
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
                    self.forget_missing();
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

    /// Elige solo esto y lo deja a la vista.
    pub fn pick(&mut self, path: PathBuf) {
        self.choose(path);
        self.reveal = true;
    }

    /// Elige solo esto.
    pub fn choose(&mut self, path: PathBuf) {
        self.chosen = HashSet::from([path.clone()]);
        self.anchor = Some(path.clone());
        self.picked = Some(path);
    }

    pub fn clear(&mut self) {
        self.chosen.clear();
        (self.picked, self.anchor) = (None, None);
    }

    /// Añade o quita uno de lo elegido.
    pub fn toggle(&mut self, path: PathBuf) {
        if !self.chosen.remove(&path) {
            self.chosen.insert(path.clone());
        }
        self.anchor = Some(path.clone());
        self.picked = Some(path);
    }

    /// Elige desde el último pulsado hasta este.
    pub fn extend(&mut self, path: PathBuf) {
        let paths: Vec<_> = self.visible().map(|e| &e.path).collect();
        let place = |p: &PathBuf| paths.iter().position(|q| *q == p);
        let Some(to) = place(&path) else { return };
        let from = self.anchor.as_ref().and_then(place).unwrap_or(to);
        let anchor = paths[from].clone();
        self.chosen = paths[from.min(to)..=from.max(to)].iter().map(|p| p.to_path_buf()).collect();
        (self.picked, self.anchor) = (Some(path), Some(anchor));
    }

    pub fn choose_all(&mut self) {
        self.chosen = self.visible().map(|e| e.path.clone()).collect();
    }

    fn visible(&self) -> impl Iterator<Item = &Entry> {
        self.media.iter().chain(&self.rows).map(|i| &self.entries[*i as usize])
    }

    /// Lo elegido que se ve, en orden: lo oculto nunca entra en una operación.
    pub fn selection(&self) -> impl Iterator<Item = &Entry> {
        self.visible().filter(|e| self.chosen.contains(&e.path))
    }

    /// Lo que quedará bajo el teclado si desaparece lo elegido.
    pub fn after_selection(&self) -> Option<PathBuf> {
        let left = |e: &&Entry| !self.chosen.contains(&e.path);
        let after = self.visible().skip_while(left).find(left);
        after.or_else(|| self.visible().filter(left).last()).map(|e| e.path.clone())
    }

    /// Relee la carpeta y elige estas rutas cuando salgan.
    pub fn expect(&mut self, paths: Vec<PathBuf>) {
        self.awaited = paths;
        self.stale = true;
    }

    fn forget_missing(&mut self) {
        let here: HashSet<&PathBuf> = self.entries.iter().map(|e| &e.path).collect();
        let mut new = self.awaited.iter().filter(|p| here.contains(p));
        if let Some(first) = new.next().cloned() {
            self.chosen = new.cloned().chain([first.clone()]).collect();
            (self.picked, self.anchor) = (Some(first.clone()), Some(first));
            self.reveal = true;
            self.awaited.clear();
        } else {
            self.chosen.retain(|p| here.contains(p));
            self.picked.take_if(|p| !here.contains(p));
            self.anchor.take_if(|p| !here.contains(p));
        }
    }

    /// Cambia los resultados de la búsqueda, ya ordenados.
    pub fn show(&mut self, entries: Vec<Entry>) {
        self.entries = entries;
        self.rows = (0..self.entries.len() as u32).collect();
        self.listed = true;
        self.forget_missing();
        if self.picked.is_none()
            && let Some(first) = self.entries.first().map(|e| e.path.clone())
        {
            self.pick(first);
        }
    }

    /// Mueve lo elegido con el teclado. Devuelve `false` si no hay adónde ir.
    pub fn step(&mut self, key: Key, extend: bool) -> bool {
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
        if extend {
            self.extend(path);
            self.reveal = true;
        } else {
            self.pick(path);
        }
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
        let (column, row) = (i % self.across, i / self.across);
        match key {
            Key::ArrowLeft => (column > 0).then(|| i - 1),
            Key::ArrowRight => (column + 1 < self.across && i + 1 < self.shown).then_some(i + 1),
            Key::ArrowUp => i.checked_sub(self.across),
            // La última fila puede estar a medias. Debajo de ella sigue la lista.
            _ if row < (self.shown - 1) / self.across => Some((i + self.across).min(self.shown - 1)),
            _ => Some(self.shown),
        }
    }

    /// Elige lo primero que empieza por `text`, que ya viene sin acentos.
    pub fn find(&mut self, text: &str) {
        let first = self.visible().find(|e| e.key.starts_with(text)).map(|e| e.path.clone());
        if let Some(path) = first {
            self.expanded |= self.is_folded(&path);
            self.pick(path);
        }
    }

    fn is_folded(&self, path: &Path) -> bool {
        self.media.iter().skip(self.shown).any(|i| self.entries[*i as usize].path == path)
    }
}
