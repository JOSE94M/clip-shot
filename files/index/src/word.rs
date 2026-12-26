use std::cmp::Reverse;

use nucleo_matcher::chars::normalize;

pub(super) fn fold(text: &str, out: &mut String) {
    if text.is_ascii() {
        let start = out.len();
        out.push_str(text);
        out[start..].make_ascii_lowercase();
    } else {
        out.extend(
            text.chars()
                .flat_map(char::to_lowercase)
                .filter(|c| !matches!(c, '\u{300}'..='\u{36f}'))
                .map(normalize),
        );
    }
}

/// Cada carácter activa un bit. Dos letras pueden compartirlo, lo que
/// solo implica comprobar de más algún nombre con el cálculo completo.
pub(super) fn letters(text: &str) -> u32 {
    text.chars()
        .fold(0, |mask, c| mask | (1 << (c as u32 & 31)))
}

pub(super) struct Query<'a>(Vec<(Word<'a>, usize)>);

impl<'a> Query<'a> {
    pub(super) fn new(folded: &'a str) -> Self {
        // Los términos largos suelen descartar más nombres. Las repeticiones
        // cuentan en la puntuación, pero se calculan una sola vez.
        let mut terms: Vec<_> = folded.split_whitespace().collect();
        terms.sort_unstable_by_key(|term| Reverse((term.len(), *term)));
        Self(
            terms
                .chunk_by(|a, b| a == b)
                .map(|group| (Word::new(group[0]), group.len()))
                .collect(),
        )
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    // Cada errata puede explicar como máximo una letra ausente.
    pub(super) fn possible(&self, present: u32) -> bool {
        self.0
            .iter()
            .all(|(word, _)| (word.letters & !present).count_ones() <= word.slack)
    }

    pub(super) fn score(&self, name: &str) -> Option<(u32, usize)> {
        let (mut typos, mut inside) = (0, 0);
        for (word, count) in &self.0 {
            let (errors, inner) = word.score(name)?;
            typos += errors * *count as u32;
            if inner {
                inside += count;
            }
        }
        Some((typos, inside))
    }
}

// La segunda componente indica si la coincidencia empieza dentro de una palabra.
type Score = (u32, bool);

struct Word<'a> {
    text: &'a str,
    len: usize,
    slack: u32,
    letters: u32,
    masks: [u64; 128],
    other: Vec<(char, u64)>,
}

impl<'a> Word<'a> {
    fn new(text: &'a str) -> Self {
        let len = text.chars().count();
        let slack = match len {
            0..=3 => 0,
            4..=7 => 1,
            _ => 2,
        };
        let mut masks = [0; 128];
        let mut other = Vec::new();
        if len <= 64 {
            for (i, c) in text.chars().rev().enumerate() {
                if c.is_ascii() {
                    masks[c as usize] |= 1 << i;
                } else {
                    other.push((c, 1 << i));
                }
            }
        }
        Self {
            text,
            len,
            slack,
            letters: letters(text),
            masks,
            other,
        }
    }

    fn score(&self, name: &str) -> Option<Score> {
        if name.len() + (self.slack as usize) < self.len {
            return None;
        }
        if self.slack == 0 {
            // Hasta tres letras solo se aceptan coincidencias exactas.
            let mut start = 0;
            while let Some(offset) = name[start..].find(self.text) {
                let pos = start + offset;
                if !name[..pos].ends_with(char::is_alphanumeric) {
                    return Some((0, false));
                }
                // Avanzar una letra permite encontrar coincidencias solapadas.
                start = pos + self.text.chars().next().unwrap().len_utf8();
            }
            return (start != 0).then_some((0, true));
        }
        let best = if self.len > 64 {
            direct(self.text, name)
        } else if name.is_ascii() {
            self.errors(name.bytes().rev().map(char::from))
        } else {
            self.errors(name.chars().rev())
        };
        (best.0 <= self.slack).then_some(best)
    }

    /// Myers con intercambios adyacentes según Hyyrö. Al recorrer ambas
    /// cadenas al revés, cada distancia corresponde a un inicio del nombre.
    /// Así también se desempatan las coincidencias que tienen erratas.
    fn errors(&self, chars: impl Iterator<Item = char>) -> Score {
        let last = 1u64 << (self.len - 1);
        let (mut vp, mut vn, mut d0, mut before) = (!0u64, 0u64, 0u64, 0u64);
        let mut score = self.len as u32;
        let mut best = (score, false);
        let mut chars = chars.peekable();
        while let Some(c) = chars.next() {
            let pm = if c.is_ascii() {
                self.masks[c as usize]
            } else {
                self.other
                    .iter()
                    .filter(|(ch, _)| *ch == c)
                    .fold(0, |mask, (_, bit)| mask | bit)
            };
            let swapped = ((!d0 & pm) << 1) & before;
            d0 = swapped | ((pm & vp).wrapping_add(vp) ^ vp) | pm | vn;
            let (hp, hn) = (vn | !(d0 | vp), d0 & vp);
            score = score + (hp & last != 0) as u32 - (hn & last != 0) as u32;
            if score < best.0 || (score == best.0 && best.1) {
                best = (score, chars.peek().is_some_and(|c| c.is_alphanumeric()));
                if best == (0, false) {
                    break;
                }
            }
            let hp = hp << 1;
            vp = (hn << 1) | !(d0 | hp);
            vn = hp & d0;
            before = pm;
        }
        best
    }
}

/// Para palabras que no caben en una máscara, basta guardar tres filas
/// de la tabla de distancias. Sirve también de referencia para las pruebas.
fn direct(word: &str, name: &str) -> Score {
    let name: Vec<_> = name.chars().rev().collect();
    let mut row = vec![0u32; name.len() + 1];
    let mut prev = row.clone();
    let mut older = row.clone();
    let mut last = None;
    for (i, c) in word.chars().rev().enumerate() {
        std::mem::swap(&mut older, &mut prev);
        std::mem::swap(&mut prev, &mut row);
        row[0] = i as u32 + 1;
        for j in 1..=name.len() {
            let change = u32::from(c != name[j - 1]);
            row[j] = (prev[j - 1] + change).min(prev[j] + 1).min(row[j - 1] + 1);
            if j > 1 && c == name[j - 2] && last == Some(name[j - 1]) {
                row[j] = row[j].min(older[j - 2] + 1);
            }
        }
        last = Some(c);
    }
    row.into_iter()
        .enumerate()
        .map(|(i, errors)| (errors, name.get(i).is_some_and(|c| c.is_alphanumeric())))
        .min()
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(query: &str, name: &str) -> Option<Score> {
        let (mut q, mut n) = (String::new(), String::new());
        fold(query, &mut q);
        fold(name, &mut n);
        Word::new(&q).score(&n)
    }

    #[test]
    fn encuentra_palabras_parecidas() {
        let name = "Factura luz diciembre.pdf";
        assert_eq!(hit("factura", name), Some((0, false)));
        assert_eq!(hit("actura", name), Some((0, true)));
        for typo in [
            "factra",
            "facutra",
            "fatcura",
            "factuura",
            "fsctura",
            "diciemrbe",
            "dizienbre",
        ] {
            assert!(hit(typo, name).is_some_and(|s| s.0 > 0), "{typo}");
        }
        for other in ["guitarra", "luzz9", "xyz", "pfd"] {
            assert_eq!(hit(other, name), None, "{other}");
        }
        assert_eq!(hit("senal", "Señal 7.txt"), Some((0, false)));
        assert_eq!(hit("ÁRBOL", "arbol.txt"), Some((0, false)));
    }

    #[test]
    fn cuenta_las_mismas_erratas_que_el_calculo_directo() {
        let mut seed = 7u64;
        let mut random = |n: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for _ in 0..20_000 {
            let word: String = (0..1 + random(9))
                .map(|_| char::from(b'a' + random(4) as u8))
                .collect();
            let name: String = (0..random(14))
                .map(|_| char::from(b'a' + random(4) as u8))
                .collect();
            let expected = direct(&word, &name);
            let fast = Word::new(&word);
            assert_eq!(
                fast.errors(name.chars().rev()),
                expected,
                "{word:?} {name:?}"
            );
            if expected.0 <= fast.slack {
                assert!(Query::new(&word).possible(letters(&name)));
            }
        }
    }

    #[test]
    fn los_limites_se_aplican_a_letras_y_no_a_bytes() {
        assert_eq!(hit("abc", "axc"), None);
        assert_eq!(hit("a-a", "xa-a-a"), Some((0, false)));
        assert_eq!(hit("λ", "αλ"), Some((0, true)));
        assert_eq!(hit("abcd", "axcd"), Some((1, false)));
        assert_eq!(hit("abcdefg", "axcdexg"), None);
        assert_eq!(hit("abcdefgh", "axcdexgh"), Some((2, false)));
        assert_eq!(hit("abcdefgh", "axcxxxgh"), None);
        assert_eq!(hit("猫犬鳥", "猫魚鳥"), None);
        assert_eq!(hit("猫犬鳥魚", "猫魚鳥魚"), Some((1, false)));
        assert_eq!(hit("猫犬鳥魚", "猫鳥犬魚"), Some((1, false)));
        assert_eq!(hit("A\u{301}RBOL", "Árbol"), Some((0, false)));
        assert_eq!(hit("niño", "NIN\u{303}O"), Some((0, false)));
    }

    #[test]
    fn no_recorta_las_palabras_largas() {
        for n in [63, 64, 65, 120] {
            let name = "a".repeat(n - 3) + "xyz";
            assert_eq!(hit(&name, &name), Some((0, false)));
            assert_eq!(hit(&name, &name.replace("xyz", "xzy")), Some((1, false)));
            assert_eq!(hit(&name, &"a".repeat(n)), None);
        }
    }
}
