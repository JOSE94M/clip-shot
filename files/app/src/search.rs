//! Buscar por nombre en una carpeta y todo lo que tiene dentro, o en todos los
//! discos del equipo. Los nombres se leen al abrir la búsqueda, en otro hilo, y
//! se sueltan al cerrarla.

use crate::{Waker, folder::{Entry, Kind}, net, pane::Pane, places, window::Keep};
use files_index::{Found, Index, Options};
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

/// Los tipos por los que se puede filtrar.
pub const FILTERS: [(&str, &[Kind]); 9] = [
    ("Carpetas", &[Kind::Folder]),
    ("Imágenes", &[Kind::Photo]),
    ("Vídeos", &[Kind::Video]),
    ("Música", &[Kind::Music]),
    ("PDF", &[Kind::Pdf]),
    ("Documentos", &[Kind::Document, Kind::Text, Kind::Sheet, Kind::Pdf]),
    ("Código", &[Kind::Code]),
    ("Comprimidos", &[Kind::Archive]),
    ("Programas", &[Kind::Program]),
];

/// Lo que se busca.
#[derive(Clone, Default, PartialEq)]
pub struct Query {
    pub text: String,
    /// El texto es una expresión regular.
    pub regex: bool,
    /// Posición en `FILTERS`.
    pub filter: Option<usize>,
    /// Lo que deja ver la aplicación para la que se elige.
    pub keep: Option<Arc<Keep>>,
}

impl Query {
    fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.filter.is_none()
    }

    fn run(&self, index: &Index) -> Result<Found, &'static str> {
        let keep = |name: &str, is_dir: bool| {
            let kind = || if is_dir { Kind::Folder } else { Kind::of(name) };
            self.filter.is_none_or(|i| FILTERS[i].1.contains(&kind())) && self.keep.as_ref().is_none_or(|k| k.keeps(name, is_dir))
        };
        if !self.regex || self.text.trim().is_empty() {
            return Ok(index.find_only(&self.text, keep, MOST));
        }
        index.find_regex(&self.text, keep, MOST).map_err(|e| match e {
            regex::Error::CompiledTooBig(_) => "La expresión pide demasiadas repeticiones.",
            _ => "La expresión está a medias o mal escrita.",
        })
    }

    fn hint(&self) -> &'static str {
        match self.regex {
            true => "Escribe una expresión regular, como  ^foto.*\\.(jpg|png)$  o  \\d{4}-\\d{2}",
            false => "Escribe parte de un nombre, aunque no sea exacto, o elige un tipo.",
        }
    }
}

struct Results {
    query: Query,
    found: Result<(Vec<Entry>, usize), &'static str>,
}

pub struct Search {
    pub query: Query,
    /// El campo tiene que recibir el teclado.
    pub focus: bool,
    pub pane: Pane,
    /// La carpeta desde la que se busca, y si se busca en todo el equipo.
    pub from: PathBuf,
    pub whole: bool,
    /// Todas las coincidencias, aunque no se enseñen.
    pub total: usize,
    queries: Sender<Query>,
    results: Receiver<Results>,
    /// Lo último que se ha pedido y lo último que ha llegado.
    asked: Query,
    pending: bool,
    cancel: Arc<AtomicBool>,
}

impl Search {
    pub fn new(from: PathBuf, whole: bool, hidden: bool, waker: &Waker, query: Query) -> Self {
        let (queries, incoming) = channel::<Query>();
        let (tx, results) = channel();
        let (cancel, waker) = (Arc::new(AtomicBool::new(false)), waker.clone());
        // Con un enlace como raíz no se leería nada.
        let root = if whole { "/".into() } else { net::ask(&from, |p| p.canonicalize().ok()).flatten().unwrap_or(from.clone()) };
        let mut pane = Pane::found(root.clone());
        pane.empty = query.hint();
        pane.listed = true;
        let stop = cancel.clone();
        std::thread::spawn(move || {
            let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
            let mut avoid = if whole { places::not_disks(&mounts) } else { net::mounts(&mounts) };
            // Salvo que se busque justo en una de ellas.
            avoid.retain(|p| !root.starts_with(p));
            let options = Options { hidden, avoid, ..Options::default() };
            let Some(index) = Index::build(&root, &options, &stop) else { return };
            while let Ok(mut query) = incoming.recv() {
                // Si se ha seguido escribiendo, solo cuenta lo último.
                while let Ok(newer) = incoming.try_recv() {
                    query = newer;
                }
                // Lo borrado desde que se leyó ya no sale.
                let read = |found: Found| (found.hits.into_iter().filter_map(|h| Entry::read(h.path)).collect(), found.total);
                let found = query.run(&index).map(read);
                if tx.send(Results { query, found }).is_err() {
                    return;
                }
                waker.wake();
            }
        });
        Self { query, focus: true, pane, from, whole, total: 0, queries, results, asked: Query::default(), pending: false, cancel }
    }

    /// Pregunta si ha cambiado lo que se busca y recoge la respuesta. Devuelve si falta algo.
    pub fn update(&mut self) -> bool {
        if self.query != self.asked {
            self.ask();
        }
        while let Ok(results) = self.results.try_recv() {
            if results.query == self.asked {
                self.pending = false;
                let (entries, total) = match results.found {
                    Ok(found) => {
                        self.pane.empty = match (self.asked.regex, self.asked.filter) {
                            (_, Some(_)) => "No hay nada así de ese tipo.",
                            (true, _) => "Ningún nombre cumple la expresión.",
                            _ => "No hay nada con un nombre parecido.",
                        };
                        found
                    }
                    Err(why) => {
                        self.pane.empty = why;
                        (vec![], 0)
                    }
                };
                self.total = total;
                self.pane.show(entries);
            }
        }
        self.pending
    }

    /// Vuelve a preguntar lo mismo, por si algo ha cambiado de sitio.
    pub fn ask(&mut self) {
        let same = self.asked == self.query;
        self.asked = self.query.clone();
        self.pending = !self.asked.is_empty();
        if self.pending {
            // Otra búsqueda empieza por el primer resultado.
            if !same {
                self.pane.clear();
            }
            let _ = self.queries.send(self.asked.clone());
        } else {
            self.total = 0;
            self.pane.empty = self.query.hint();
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
