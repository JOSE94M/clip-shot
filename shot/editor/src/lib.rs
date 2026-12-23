//! Escena vectorial de anotaciones. No sabe nada de ventanas: recibe puntos
//! en píxeles de la imagen y dibuja sobre un mapa de píxeles.

mod draw;
mod text;

pub use draw::draw;
pub use text::{measure, step_radius};
pub use tiny_skia;

use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct P {
    pub x: f32,
    pub y: f32,
}

pub fn p(x: f32, y: f32) -> P {
    P { x, y }
}

impl P {
    pub fn dist(self, o: P) -> f32 {
        (self.x - o.x).hypot(self.y - o.y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Move,
    Pen,
    Marker,
    Line,
    Arrow,
    Rect,
    Ellipse,
    Text,
    Pixelate,
    Step,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// Alto de la letra, en píxeles.
    pub text_size: f32,
    pub color: [u8; 3],
    pub width: f32,
    pub filled: bool,
    pub bold: bool,
    /// Fondo detrás del texto.
    pub pill: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Pen(Vec<P>),
    Marker(Vec<P>),
    Line(P, P),
    Arrow(P, P),
    Rect(P, P),
    Ellipse(P, P),
    Text(P, String),
    /// La semilla baraja los bloques, para que no se pueda deshacer.
    Pixelate(P, P, u32),
    Step(P, u32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub kind: Kind,
    pub style: Style,
}

/// `[x0, y0, x1, y1]`
pub type Bounds = [f32; 4];

fn span(points: &[P]) -> Bounds {
    points.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, q| {
        [b[0].min(q.x), b[1].min(q.y), b[2].max(q.x), b[3].max(q.y)]
    })
}

fn segment_distance(q: P, a: P, b: P) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len = dx * dx + dy * dy;
    let t = if len == 0.0 { 0.0 } else { (((q.x - a.x) * dx + (q.y - a.y) * dy) / len).clamp(0.0, 1.0) };
    q.dist(p(a.x + t * dx, a.y + t * dy))
}

impl Shape {
    /// Figura nueva con la herramienta dada, o `None` si no dibuja.
    pub fn start(tool: Tool, at: P, style: Style, seed: u32) -> Option<Self> {
        let kind = match tool {
            Tool::Move => return None,
            Tool::Pen => Kind::Pen(vec![at]),
            Tool::Marker => Kind::Marker(vec![at]),
            Tool::Line => Kind::Line(at, at),
            Tool::Arrow => Kind::Arrow(at, at),
            Tool::Rect => Kind::Rect(at, at),
            Tool::Ellipse => Kind::Ellipse(at, at),
            Tool::Text => Kind::Text(at, String::new()),
            Tool::Pixelate => Kind::Pixelate(at, at, seed),
            Tool::Step => Kind::Step(at, seed),
        };
        Some(Self { kind, style })
    }

    /// Continúa el trazo hasta `to`. `regular`: cuadrados, círculos y 45°.
    pub fn drag(&mut self, to: P, regular: bool) {
        match &mut self.kind {
            Kind::Pen(v) | Kind::Marker(v) => {
                if v.last().is_none_or(|l| l.dist(to) >= 2.0) {
                    v.push(to);
                }
            }
            Kind::Line(a, b) | Kind::Arrow(a, b) => {
                *b = to;
                if regular {
                    let step = std::f32::consts::FRAC_PI_4;
                    let angle = ((to.y - a.y).atan2(to.x - a.x) / step).round() * step;
                    let len = a.dist(to);
                    *b = p(a.x + len * angle.cos(), a.y + len * angle.sin());
                }
            }
            Kind::Rect(a, b) | Kind::Ellipse(a, b) | Kind::Pixelate(a, b, _) => {
                *b = to;
                if regular {
                    let side = (to.x - a.x).abs().max((to.y - a.y).abs());
                    *b = p(a.x + side.copysign(to.x - a.x), a.y + side.copysign(to.y - a.y));
                }
            }
            Kind::Text(at, _) | Kind::Step(at, _) => *at = to,
        }
    }

    /// Un clic sin arrastrar no debe dejar figuras invisibles.
    pub fn is_empty(&self) -> bool {
        match &self.kind {
            Kind::Line(a, b) | Kind::Arrow(a, b) | Kind::Rect(a, b) | Kind::Ellipse(a, b) | Kind::Pixelate(a, b, _) => {
                a.dist(*b) < 3.0
            }
            Kind::Text(_, s) => s.trim().is_empty(),
            Kind::Pen(_) | Kind::Marker(_) | Kind::Step(..) => false,
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        let shift = |q: &mut P| *q = p(q.x + dx, q.y + dy);
        match &mut self.kind {
            Kind::Pen(v) | Kind::Marker(v) => v.iter_mut().for_each(shift),
            Kind::Line(a, b) | Kind::Arrow(a, b) | Kind::Rect(a, b) | Kind::Ellipse(a, b) | Kind::Pixelate(a, b, _) => {
                [a, b].into_iter().for_each(shift)
            }
            Kind::Text(a, _) | Kind::Step(a, _) => shift(a),
        }
    }

    pub fn bounds(&self) -> Bounds {
        let grow = |b: Bounds, m: f32| [b[0] - m, b[1] - m, b[2] + m, b[3] + m];
        let w = self.style.width;
        match &self.kind {
            Kind::Pen(v) => grow(span(v), w / 2.0),
            Kind::Marker(v) => grow(span(v), draw::marker_width(w) / 2.0),
            Kind::Line(a, b) | Kind::Rect(a, b) | Kind::Ellipse(a, b) => grow(span(&[*a, *b]), w / 2.0),
            Kind::Arrow(a, b) => grow(span(&[*a, *b]), draw::arrow_head(w)),
            Kind::Pixelate(a, b, _) => span(&[*a, *b]),
            Kind::Text(a, s) => {
                let (tw, th) = measure(s, &self.style);
                grow([a.x, a.y, a.x + tw, a.y + th], if self.style.pill { text::pill_margin(self.style.text_size) } else { 0.0 })
            }
            Kind::Step(a, _) => grow([a.x, a.y, a.x, a.y], step_radius(w)),
        }
    }

    fn hit(&self, q: P) -> bool {
        const SLACK: f32 = 6.0;
        let near = |v: &[P], w: f32| match v {
            [only] => q.dist(*only) <= w / 2.0 + SLACK,
            _ => v.windows(2).any(|s| segment_distance(q, s[0], s[1]) <= w / 2.0 + SLACK),
        };
        match &self.kind {
            Kind::Pen(v) => near(v, self.style.width),
            Kind::Marker(v) => near(v, draw::marker_width(self.style.width)),
            Kind::Line(a, b) | Kind::Arrow(a, b) => near(&[*a, *b], self.style.width),
            _ => {
                let b = self.bounds();
                (b[0] - SLACK..=b[2] + SLACK).contains(&q.x) && (b[1] - SLACK..=b[3] + SLACK).contains(&q.y)
            }
        }
    }
}

type Snapshot = Vec<Arc<Shape>>;

/// Figuras confirmadas, con deshacer y rehacer.
#[derive(Default)]
pub struct Scene {
    shapes: Snapshot,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Cambia con cada modificación: sirve para saber si hay que redibujar.
    pub version: u64,
}

impl Scene {
    pub fn shapes(&self) -> impl Iterator<Item = &Shape> {
        self.shapes.iter().map(|s| &**s)
    }

    pub fn get(&self, i: usize) -> Option<&Shape> {
        self.shapes.get(i).map(|s| &**s)
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    fn edit(&mut self, change: impl FnOnce(&mut Snapshot)) {
        self.undo.push(self.shapes.clone());
        self.redo.clear();
        change(&mut self.shapes);
        self.version += 1;
    }

    pub fn add(&mut self, shape: Shape) {
        if !shape.is_empty() {
            self.edit(|s| s.push(Arc::new(shape)));
        }
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.shapes.len() {
            self.edit(|s| drop(s.remove(i)));
        }
    }

    pub fn replace(&mut self, i: usize, shape: Shape) {
        if i < self.shapes.len() && *self.shapes[i] != shape {
            self.edit(|s| s[i] = Arc::new(shape));
        }
    }

    pub fn undo(&mut self) {
        if let Some(prev) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.shapes, prev));
            self.version += 1;
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.shapes, next));
            self.version += 1;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Figura de más arriba bajo el punto.
    pub fn at(&self, q: P) -> Option<usize> {
        self.shapes.iter().rposition(|s| s.hit(q))
    }

    pub fn next_step(&self) -> u32 {
        let used = self.shapes().filter_map(|s| if let Kind::Step(_, n) = s.kind { Some(n) } else { None });
        used.max().unwrap_or(0) + 1
    }
}

#[cfg(test)]
mod tests;
