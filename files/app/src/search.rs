//! Buscar por nombre en una carpeta y todo lo que tiene dentro, o en todos los
//! discos del equipo. Los nombres se leen al abrir la búsqueda, en otro hilo, y
//! se sueltan al cerrarla.

use crate::{Waker, folder::Entry, net, pane::Pane, places};
use files_index::{Index, Options};
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
};

/// Con más, lo que se busca está mejor escribiendo otra letra.
const MOST: usize = 300;

struct Results {
    text: String,
    entries: Vec<Entry>,
    total: usize,
}

pub struct Search {
    pub text: String,
    /// El campo tiene que recibir el teclado.
    pub focus: bool,
    pub pane: Pane,
    /// La carpeta desde la que se busca, y si se busca en todo el equipo.
    pub from: PathBuf,
    pub whole: bool,
    /// Todas las coincidencias, aunque no se enseñen.
    pub total: usize,
    queries: Sender<String>,
    results: Receiver<Results>,
    /// Lo último que se ha pedido y lo último que ha llegado.
    asked: String,
    pending: bool,
    cancel: Arc<AtomicBool>,
}

impl Search {
    pub fn new(from: PathBuf, whole: bool, hidden: bool, waker: &Waker) -> Self {
        let (queries, incoming) = channel::<String>();
        let (tx, results) = channel();
        let (cancel, waker) = (Arc::new(AtomicBool::new(false)), waker.clone());
        // Con un enlace como raíz no se leería nada.
        let root = if whole { "/".into() } else { net::ask(&from, |p| p.canonicalize().ok()).flatten().unwrap_or(from.clone()) };
        let mut pane = Pane::found(root.clone());
        pane.empty = "Escribe parte de un nombre, aunque no sea exacto.";
        pane.listed = true;
        let stop = cancel.clone();
        std::thread::spawn(move || {
            let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
            let mut avoid = if whole { places::not_disks(&mounts) } else { net::mounts(&mounts) };
            // Salvo que se busque justo en una de ellas.
            avoid.retain(|p| !root.starts_with(p));
            let options = Options { hidden, avoid, ..Options::default() };
            let Some(index) = Index::build(&root, &options, &stop) else { return };
            while let Ok(mut text) = incoming.recv() {
                // Si se ha seguido escribiendo, solo cuenta lo último.
                while let Ok(newer) = incoming.try_recv() {
                    text = newer;
                }
                let found = index.find(&text, MOST);
                // Lo borrado desde que se leyó ya no sale.
                let entries = found.hits.into_iter().filter_map(|h| Entry::read(h.path)).collect();
                if tx.send(Results { text, entries, total: found.total }).is_err() {
                    return;
                }
                waker.wake();
            }
        });
        Self { text: String::new(), focus: true, pane, from, whole, total: 0, queries, results, asked: String::new(), pending: false, cancel }
    }

    /// Pregunta si ha cambiado el texto y recoge la respuesta. Devuelve si falta algo.
    pub fn update(&mut self) -> bool {
        if self.text.trim() != self.asked {
            self.ask();
        }
        while let Ok(results) = self.results.try_recv() {
            if results.text == self.asked {
                self.pending = false;
                self.total = results.total;
                self.pane.empty = "No hay nada con un nombre parecido.";
                self.pane.show(results.entries);
            }
        }
        self.pending
    }

    /// Vuelve a preguntar lo mismo, por si algo ha cambiado de sitio.
    pub fn ask(&mut self) {
        let same = self.asked == self.text.trim();
        self.asked = self.text.trim().to_string();
        self.pending = !self.asked.is_empty();
        if self.pending {
            // Otra palabra empieza por el primer resultado.
            if !same {
                self.pane.clear();
            }
            let _ = self.queries.send(self.asked.clone());
        } else {
            self.total = 0;
            self.pane.empty = "Escribe parte de un nombre, aunque no sea exacto.";
            self.pane.show(vec![]);
        }
    }

    pub fn is_reading(&self) -> bool {
        self.pending
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
