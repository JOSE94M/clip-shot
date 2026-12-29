//! Cómo se reparten la ventana las terminales que se ven juntas.

use ui_kit::egui::{Pos2, Rect, Vec2, pos2, vec2};

/// Entre una y otra: la raya, y de donde se coge para moverla.
const GAP: f32 = 9.0;
/// Más pequeña no da para leer nada.
pub const LEAST: Vec2 = vec2(150.0, 70.0);

#[derive(Clone, Debug, PartialEq)]
pub enum Layout {
    One(u64),
    /// Una al lado de otra o, con `down`, una encima de otra. `share` es la
    /// parte de la primera.
    Two { down: bool, share: f32, parts: Box<[Layout; 2]> },
}

/// Lo que separa dos partes, y el sitio que ocupan entre las dos.
pub struct Edge {
    pub rect: Rect,
    pub whole: Rect,
    pub down: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Way {
    Left,
    Right,
    Up,
    Down,
}

/// La mitad de un sitio al partirlo.
pub fn half(area: Rect, down: bool) -> Vec2 {
    if down { vec2(area.width(), (area.height() - GAP) / 2.0) } else { vec2((area.width() - GAP) / 2.0, area.height()) }
}

impl Layout {
    /// Como salen en la lista.
    pub fn ids(&self) -> Vec<u64> {
        match self {
            Self::One(id) => vec![*id],
            Self::Two { parts, .. } => parts.iter().flat_map(Self::ids).collect(),
        }
    }

    /// El sitio de cada una y lo que las separa.
    pub fn places(&self, area: Rect, out: &mut (Vec<(u64, Rect)>, Vec<Edge>)) {
        let (down, share, parts) = match self {
            Self::One(id) => return out.0.push((*id, area)),
            Self::Two { down, share, parts } => (*down, *share, parts),
        };
        let (mut first, mut gap, mut second) = (area, area, area);
        if down {
            first.max.y = area.min.y + ((area.height() - GAP) * share).max(0.0).round();
            (gap.min.y, gap.max.y) = (first.max.y, first.max.y + GAP);
            second.min.y = gap.max.y;
        } else {
            first.max.x = area.min.x + ((area.width() - GAP) * share).max(0.0).round();
            (gap.min.x, gap.max.x) = (first.max.x, first.max.x + GAP);
            second.min.x = gap.max.x;
        }
        out.1.push(Edge { rect: gap, whole: area, down });
        parts[0].places(first, out);
        parts[1].places(second, out);
    }

    /// Lo que se lleva la primera parte, contando como en `places`.
    pub fn share_mut(&mut self, edge: usize) -> Option<&mut f32> {
        fn find<'a>(layout: &'a mut Layout, left: &mut usize) -> Option<&'a mut f32> {
            let Layout::Two { share, parts, .. } = layout else { return None };
            if *left == 0 {
                return Some(share);
            }
            *left -= 1;
            parts.iter_mut().find_map(|p| find(p, left))
        }
        find(self, &mut { edge })
    }

    pub fn split(&mut self, id: u64, new: u64, down: bool) {
        match self {
            Self::One(one) if *one == id => {
                *self = Self::Two { down, share: 0.5, parts: Box::new([Self::One(id), Self::One(new)]) };
            }
            Self::One(_) => {}
            Self::Two { parts, .. } => parts.iter_mut().for_each(|p| p.split(id, new, down)),
        }
    }

    /// Sin esa: la de al lado ocupa su sitio.
    pub fn without(self, id: u64) -> Option<Self> {
        match self {
            Self::One(one) => (one != id).then_some(self),
            Self::Two { down, share, parts } => {
                let [a, b] = *parts;
                match (a.without(id), b.without(id)) {
                    (Some(a), Some(b)) => Some(Self::Two { down, share, parts: Box::new([a, b]) }),
                    (a, b) => a.or(b),
                }
            }
        }
    }

    /// La que se queda con el sitio de esa si se cierra.
    pub fn heir(&self, id: u64) -> Option<u64> {
        let Self::Two { parts, .. } = self else { return None };
        match &**parts {
            [Self::One(one), other] | [other, Self::One(one)] if *one == id => other.ids().first().copied(),
            [a, b] => a.heir(id).or_else(|| b.heir(id)),
        }
    }
}

/// Lo que se lleva la primera al soltar la raya ahí, sin dejar ninguna sin sitio.
pub fn share_at(edge: &Edge, at: Pos2) -> f32 {
    let (room, at, least) = if edge.down {
        (edge.whole.height() - GAP, at.y - edge.whole.min.y, LEAST.y)
    } else {
        (edge.whole.width() - GAP, at.x - edge.whole.min.x, LEAST.x)
    };
    if room < 2.0 * least { 0.5 } else { ((at - GAP / 2.0) / room).clamp(least / room, 1.0 - least / room) }
}

/// La de al lado, hacia donde se diga.
pub fn beside(places: &[(u64, Rect)], id: u64, way: Way) -> Option<u64> {
    let from = places.iter().find(|p| p.0 == id)?.1;
    // Girado para que siempre sea «hacia la derecha».
    let turn = |r: Rect| match way {
        Way::Right => r,
        Way::Left => Rect::from_min_max(pos2(-r.max.x, r.min.y), pos2(-r.min.x, r.max.y)),
        Way::Down => Rect::from_min_max(pos2(r.min.y, r.min.x), pos2(r.max.y, r.max.x)),
        Way::Up => Rect::from_min_max(pos2(-r.max.y, r.min.x), pos2(-r.min.y, r.max.x)),
    };
    let from = turn(from);
    let ahead = places.iter().map(|(id, r)| (*id, turn(*r))).filter(|(_, r)| r.min.x >= from.max.x);
    let far = |r: Rect| {
        let aside = (r.min.y - from.center().y).max(from.center().y - r.max.y).max(0.0);
        (r.min.x - from.max.x) + 2.0 * aside
    };
    ahead.min_by(|a, b| far(a.1).total_cmp(&far(b.1))).map(|(id, _)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::from_min_max(pos2(100.0, 50.0), pos2(1109.0, 659.0));

    fn places(layout: &Layout) -> (Vec<(u64, Rect)>, Vec<Edge>) {
        let mut out = Default::default();
        layout.places(AREA, &mut out);
        out
    }

    /// 1 a la izquierda; a la derecha, 2 encima de 3.
    fn three() -> Layout {
        let mut l = Layout::One(1);
        l.split(1, 2, false);
        l.split(2, 3, true);
        l
    }

    #[test]
    fn se_parte_se_mueve_y_se_cierra() {
        let mut l = three();
        assert_eq!(l.ids(), [1, 2, 3]);
        let (panes, edges) = places(&l);
        assert_eq!(panes[0].1, Rect::from_min_max(AREA.min, pos2(600.0, 659.0)));
        assert_eq!(panes[2].1, Rect::from_min_max(pos2(609.0, 359.0), AREA.max));
        // Entre todas y las rayas no queda ni falta nada.
        let size = |r: Rect| r.width() * r.height();
        let total: f32 = panes.iter().map(|p| size(p.1)).chain(edges.iter().map(|e| size(e.rect))).sum();
        assert_eq!(total, size(AREA));
        // La segunda raya es la de dentro, y no se puede llevar hasta el borde.
        assert!(edges[1].down);
        *l.share_mut(1).unwrap() = share_at(&edges[1], pos2(700.0, 0.0));
        assert_eq!(places(&l).0[1].1.height(), LEAST.y);
        assert!(l.share_mut(2).is_none());
        assert_eq!((l.heir(1), l.heir(2), l.heir(3), l.heir(9)), (Some(2), Some(3), Some(2), None));
        let l = l.without(2).unwrap();
        assert_eq!(places(&l).0[1], (3, Rect::from_min_max(pos2(609.0, 50.0), AREA.max)));
        assert_eq!(l.without(1).unwrap().without(3), None);
    }

    #[test]
    fn a_la_de_al_lado() {
        let panes = places(&three()).0;
        let go = |id, way| beside(&panes, id, way);
        assert_eq!((go(1, Way::Right), go(3, Way::Left), go(3, Way::Up), go(2, Way::Down)), (Some(2), Some(1), Some(2), Some(3)));
        assert_eq!((go(1, Way::Left), go(1, Way::Up), go(2, Way::Right), go(3, Way::Down)), (None, None, None, None));
    }
}
