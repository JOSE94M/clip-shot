//! Las órdenes que se han escrito, del archivo donde las guarda bash.

use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
    time::SystemTime,
};

/// Con eso hay para miles de órdenes; más atrás no se mira.
const TAIL: u64 = 1 << 20;

#[derive(Default)]
pub struct History {
    path: PathBuf,
    /// Cuándo cambió y cuánto ocupaba al leerlo.
    read: Option<(SystemTime, u64)>,
    /// Sin repetir y con la última primero; al lado, lo que se compara.
    commands: Vec<(String, String)>,
    query: String,
    /// Las que salen, por su sitio en `commands`.
    found: Vec<usize>,
}

impl History {
    pub fn new(path: PathBuf) -> Self {
        Self { path, ..Self::default() }
    }

    /// El de bash, en la carpeta personal.
    pub fn of_bash() -> Self {
        Self::new(std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".bash_history"))
    }

    /// Lo vuelve a leer si ha cambiado.
    pub fn refresh(&mut self) {
        let now = self.path.metadata().ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        if now == self.read {
            return;
        }
        self.read = now;
        self.commands = self.load().map(|text| parse(&text)).unwrap_or_default();
        self.filter();
    }

    fn load(&self) -> std::io::Result<String> {
        let mut file = File::open(&self.path)?;
        let from = file.metadata()?.len().saturating_sub(TAIL);
        file.seek(SeekFrom::Start(from))?;
        let mut bytes = vec![];
        file.take(TAIL).read_to_end(&mut bytes)?;
        // La primera puede estar cortada.
        let start = if from > 0 { bytes.iter().position(|b| *b == b'\n').map_or(0, |i| i + 1) } else { 0 };
        Ok(String::from_utf8_lossy(&bytes[start..]).into_owned())
    }

    pub fn search(&mut self, query: &str) {
        self.query = fold(query);
        self.filter();
    }

    fn filter(&mut self) {
        let words: Vec<Vec<char>> = self.query.split_whitespace().map(|w| w.chars().collect()).collect();
        let exact = |text: &str| self.query.split_whitespace().all(|w| text.contains(w));
        let all = self.commands.iter().enumerate();
        self.found = all.clone().filter(|(_, (_, text))| exact(text)).map(|(i, _)| i).collect();
        if self.found.is_empty() {
            // Con erratas solo si no hay nada tal cual, y antes las que menos tienen.
            let mut near: Vec<_> = all.filter_map(|(i, (_, text))| Some((typos(&words, text)?, i))).collect();
            near.sort();
            self.found = near.into_iter().map(|(_, i)| i).collect();
        }
    }

    pub fn len(&self) -> usize {
        self.found.len()
    }

    pub fn get(&self, index: usize) -> Option<&str> {
        Some(&self.commands[*self.found.get(index)?].0)
    }
}

fn parse(text: &str) -> Vec<(String, String)> {
    let mut seen = HashSet::new();
    text.lines()
        .rev()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !is_date(l) && seen.insert(*l))
        .map(|l| (l.into(), fold(l)))
        .collect()
}

/// Con HISTTIMEFORMAT, bash apunta antes de cada orden cuándo fue.
fn is_date(line: &str) -> bool {
    line.strip_prefix('#').is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

/// Sin mayúsculas ni tildes.
fn fold(text: &str) -> String {
    let plain = |c| match c {
        'á' | 'à' => 'a',
        'é' | 'è' => 'e',
        'í' | 'ì' => 'i',
        'ó' | 'ò' => 'o',
        'ú' | 'ù' | 'ü' => 'u',
        c => c,
    };
    text.chars().flat_map(char::to_lowercase).map(plain).collect()
}

/// Cuántas erratas hay en total, si cada palabra se parece a alguna de la orden.
fn typos(words: &[Vec<char>], text: &str) -> Option<usize> {
    let parts: Vec<Vec<char>> =
        text.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()).map(|p| p.chars().collect()).collect();
    words.iter().try_fold(0, |sum, word| {
        let allowed = match word.len() {
            0..3 => 0,
            3..7 => 1,
            _ => 2,
        };
        let best = parts.iter().map(|part| distance(word, part)).min()?;
        (best <= allowed).then_some(sum + best)
    })
}

/// Letras de más, de menos, cambiadas o del revés. A una palabra larga le puede
/// faltar el final: se está escribiendo.
fn distance(word: &[char], part: &[char]) -> usize {
    let mut before: Vec<usize> = vec![];
    let mut last: Vec<usize> = (0..=part.len()).collect();
    for (i, a) in word.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, b) in part.iter().enumerate() {
            let mut best = (last[j] + usize::from(a != b)).min(last[j + 1] + 1).min(row[j] + 1);
            if i > 0 && j > 0 && *a == part[j - 1] && word[i - 1] == *b {
                best = best.min(before[j - 1] + 1);
            }
            row.push(best);
        }
        before = std::mem::replace(&mut last, row);
    }
    let whole = last[part.len()];
    if word.len() < 5 { whole } else { last.into_iter().min().unwrap_or(whole) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(history: &mut History, query: &str) -> Vec<String> {
        history.search(query);
        (0..history.len()).map(|i| history.get(i).unwrap().into()).collect()
    }

    #[test]
    fn la_ultima_primero_sin_repetir_y_con_erratas() {
        let path = std::env::temp_dir().join(format!("term-historial-{}", std::process::id()));
        std::fs::write(&path, "git status\n#1700000000\ncargo build --release\ngit push\n\ngit status\necho Camión\n").unwrap();
        let mut h = History::new(path.clone());
        h.refresh();
        assert_eq!(found(&mut h, ""), ["echo Camión", "git status", "git push", "cargo build --release"]);
        assert_eq!(found(&mut h, "GIT"), ["git status", "git push"]);
        assert_eq!(found(&mut h, "camion"), ["echo Camión"]);
        assert_eq!(found(&mut h, "release cargo"), ["cargo build --release"]);
        // Letras del revés, de menos y a medio escribir.
        assert_eq!(found(&mut h, "gti psh"), ["git push"]);
        assert_eq!(found(&mut h, "relaes"), ["cargo build --release"]);
        assert!(found(&mut h, "zzzz").is_empty());
        // Lo que se escriba después aparece, sin perder lo que se busca.
        std::fs::write(&path, "git status\ngit log --oneline\n").unwrap();
        h.search("log");
        h.refresh();
        assert_eq!((h.len(), h.get(0)), (1, Some("git log --oneline")));
        std::fs::remove_file(&path).unwrap();
        h.refresh();
        assert_eq!(h.len(), 0);
    }

    #[test]
    fn de_un_archivo_enorme_se_lee_el_final() {
        let path = std::env::temp_dir().join(format!("term-historial-largo-{}", std::process::id()));
        let lines: String = (0..120_000).map(|i| format!("orden número {i}\n")).collect();
        std::fs::write(&path, lines).unwrap();
        let mut h = History::new(path.clone());
        h.refresh();
        assert_eq!(h.get(0), Some("orden número 119999"));
        assert!(h.len() > 10_000 && h.get(h.len() - 1).unwrap().starts_with("orden número "));
        std::fs::remove_file(path).unwrap();
    }
}
