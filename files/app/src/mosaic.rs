//! Reparto de fotos y vídeos en mosaico. Cada pieza se calcula sola, así que
//! una carpeta con miles de fotos no cuesta más que lo que se ve.

/// Bloque de 6×2 celdas con siete piezas: `[x, y, ancho, alto]`.
const BLOCK: [[usize; 4]; 7] =
    [[0, 0, 2, 2], [2, 0, 2, 1], [4, 0, 1, 1], [5, 0, 1, 1], [2, 1, 1, 1], [3, 1, 1, 1], [4, 1, 2, 1]];

#[derive(Clone, Copy)]
pub enum Mosaic {
    /// Tantos bloques en paralelo como quepan.
    Wide(usize),
    /// Dos columnas, con la primera pieza grande.
    Narrow,
}

impl Mosaic {
    pub fn columns(self) -> usize {
        match self {
            Self::Wide(blocks) => blocks * 6,
            Self::Narrow => 2,
        }
    }

    pub fn tile(self, n: usize) -> [usize; 4] {
        match self {
            Self::Narrow if n == 0 => [0, 0, 2, 2],
            Self::Narrow => [(n - 1) % 2, 2 + (n - 1) / 2, 1, 1],
            Self::Wide(blocks) => {
                let (block, [x, y, w, h]) = (n / 7, BLOCK[n % 7]);
                [block % blocks * 6 + x, block / blocks * 2 + y, w, h]
            }
        }
    }

    pub fn rows(self, total: usize) -> usize {
        match self {
            _ if total == 0 => 0,
            Self::Narrow => 2 + (total - 1).div_ceil(2),
            Self::Wide(blocks) => total.div_ceil(7).div_ceil(blocks) * 2,
        }
    }

    /// Piezas que caben sin pasar de `rows` filas.
    pub fn fit(self, rows: usize) -> usize {
        match self {
            Self::Narrow => 1 + rows.saturating_sub(2) * 2,
            Self::Wide(blocks) => rows / 2 * blocks * 7,
        }
    }

    /// Piezas que pueden tocar las filas `from..to`.
    pub fn visible(self, from: usize, to: usize, total: usize) -> std::ops::Range<usize> {
        let (a, b) = match self {
            Self::Narrow => (if from < 2 { 0 } else { (from - 2) * 2 + 1 }, self.fit(to)),
            Self::Wide(_) => (self.fit(from / 2 * 2), self.fit(to.div_ceil(2) * 2)),
        };
        a.min(total)..b.min(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn las_piezas_no_se_pisan_ni_se_salen() {
        for mosaic in [Mosaic::Narrow, Mosaic::Wide(1), Mosaic::Wide(2)] {
            for total in [1, 2, 7, 8, 29, 300] {
                let mut used = std::collections::HashSet::new();
                for n in 0..total {
                    let [x, y, w, h] = mosaic.tile(n);
                    assert!(x + w <= mosaic.columns() && y + h <= mosaic.rows(total), "{n} de {total}");
                    for cell in (y..y + h).flat_map(|y| (x..x + w).map(move |x| (x, y))) {
                        assert!(used.insert(cell), "{n} pisa {cell:?}");
                    }
                    for row in y..y + h {
                        assert!(mosaic.visible(row, row + 1, total).contains(&n), "{n} no sale en la fila {row}");
                    }
                }
            }
        }
    }
}
