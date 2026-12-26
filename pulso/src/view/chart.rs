//! El eje temporal siempre termina en la última muestra. Un hueco en la
//! serie representa una lectura ausente y nunca se convierte en un cero.
use super::{color, text};
use crate::{Config, Pulse, sensors::format_rate};
use ui_kit::egui::{self, Align2, Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use ui_kit::palette;

pub(super) enum Mode {
    Mini,
    Detail(Option<Pos2>),
}

// Conservar los extremos de cada columna en orden temporal y los dos
// extremos del tramo. Así sobrevive incluso un pico de una sola muestra.
fn reduce(points: &[Pos2]) -> Vec<Pos2> {
    let mut line = Vec::with_capacity(points.len());
    for column in points.chunk_by(|a, b| a.x.floor() == b.x.floor()) {
        if column.len() <= 2 {
            line.extend_from_slice(column);
            continue;
        }
        let (mut low, mut high) = (0, 0);
        for (i, p) in column.iter().enumerate() {
            if p.y < column[low].y {
                low = i;
            }
            if p.y > column[high].y {
                high = i;
            }
        }
        let mut last = None;
        for i in [0, low.min(high), low.max(high), column.len() - 1] {
            if last != Some(i) {
                line.push(column[i]);
            }
            last = Some(i);
        }
    }
    line
}

fn draw(p: &Painter, r: Rect, points: &[Pos2], c: Color32, mini: bool) {
    if points.is_empty() {
        return;
    }
    let line = reduce(points);
    if !mini && line.len() > 1 {
        let mut mesh = egui::Mesh::default();
        for (j, point) in line.iter().enumerate() {
            mesh.colored_vertex(*point, c.gamma_multiply(0.25));
            mesh.colored_vertex(pos2(point.x, r.bottom()), c.gamma_multiply(0.015));
            let k = j as u32 * 2;
            if k > 0 {
                mesh.add_triangle(k - 2, k - 1, k);
                mesh.add_triangle(k, k - 1, k + 1);
            }
        }
        p.add(Shape::mesh(mesh));
    }
    let end = line[line.len() - 1];
    if !mini && end.x == r.right() {
        p.circle_filled(end, 5., c.gamma_multiply(0.22));
        p.circle_filled(end, 2.7, c);
    }
    if line.len() == 1 {
        p.circle_filled(end, 1., c);
    } else {
        p.add(Shape::line(
            line,
            Stroke::new(if mini { 1.4 } else { 1.8 }, c),
        ));
    }
}

fn display(value: f32, cfg: &Config) -> String {
    if cfg.grafica_temperatura {
        format!(
            "{:.0}°{}",
            cfg.degrees(value),
            if cfg.fahrenheit { 'F' } else { 'C' }
        )
    } else {
        format!("{value:.0}%")
    }
}

#[derive(Clone, Copy)]
pub(super) enum Source {
    Device(usize),
    Network,
}

fn network_scale(peak: f32) -> f32 {
    let base = 10_f32.powf(peak.max(0.1).log10().floor());
    for step in [1., 2., 5.] {
        if base * step >= peak {
            return base * step;
        }
    }
    base * 10.
}

impl Pulse {
    pub(super) fn chart(&self, p: &Painter, r: Rect, source: Source, cfg: &Config, mode: Mode) {
        let Some(&(now, _)) = self.history.back() else {
            return;
        };
        let mini = matches!(mode, Mode::Mini);
        let cursor = match mode {
            Mode::Detail(Some(pos)) if r.contains(pos) => Some(pos),
            _ => None,
        };
        let net = matches!(source, Source::Network);
        let colors = match source {
            Source::Device(i) => [color(&cfg.colores[i]), Color32::TRANSPARENT],
            Source::Network => [color(&cfg.color_descarga), color(&cfg.color_subida)],
        };
        let number = |v: f32| {
            if net {
                format_rate(Some(v))
            } else {
                display(v, cfg)
            }
        };
        let span = cfg.historial_s as f32;
        let start = self
            .history
            .partition_point(|(t, _)| now.duration_since(*t).as_secs_f32() > span);
        let samples = || {
            self.history.range(start..).map(|(t, s)| {
                let values = match source {
                    Source::Device(i) => [
                        if cfg.grafica_temperatura {
                            s.devices[i].temp
                        } else {
                            s.devices[i].usage
                        },
                        None,
                    ],
                    Source::Network => [
                        s.network.map(|r| r.download_mbps),
                        s.network.map(|r| r.upload_mbps),
                    ],
                };
                (now.duration_since(*t).as_secs_f32(), values)
            })
        };
        let (mut min, mut max) = (0_f32, 100_f32);
        if net {
            let peak = samples().flat_map(|(_, v)| v).flatten().fold(0., f32::max);
            max = network_scale(peak);
        } else if cfg.grafica_temperatura {
            max = 120.;
            for v in samples().filter_map(|(_, v)| v[0]) {
                min = min.min((v / 20.).floor() * 20.);
                max = max.max((v / 20.).ceil() * 20.);
            }
        }
        let y = |v: f32| r.bottom() - (v - min) / (max - min) * r.height();
        let bottom = r.bottom() + 13.;
        if !mini {
            for v in [min, (min + max) * 0.5, max] {
                let left = pos2(r.left(), y(v));
                p.line_segment(
                    [left, pos2(r.right(), left.y)],
                    Stroke::new(1., palette().border.gamma_multiply(0.55)),
                );
                text(
                    p,
                    left - vec2(7., 0.),
                    Align2::RIGHT_CENTER,
                    number(v),
                    10.,
                    palette().muted,
                );
            }
            text(
                p,
                pos2(r.left(), bottom),
                Align2::LEFT_CENTER,
                format!("−{} min", cfg.historial_s / 60),
                10.,
                palette().muted,
            );
            text(
                p,
                pos2(r.right(), bottom),
                Align2::RIGHT_CENTER,
                if self.paused { "Pausa" } else { "Ahora" },
                10.,
                palette().muted,
            );
        }
        let mut points = Vec::with_capacity(self.history.len() - start);
        let mut peak = f32::NEG_INFINITY;
        let mut first = r.right();
        let mut nearest = None;
        let mut distance = f32::INFINITY;
        for (index, c) in colors.into_iter().take(if net { 2 } else { 1 }).enumerate() {
            for (age, values) in samples() {
                let x = r.right() - age / span * r.width();
                let Some(v) = values[index] else {
                    draw(p, r, &points, c, mini);
                    points.clear();
                    continue;
                };
                let point = pos2(x, y(v));
                points.push(point);
                peak = peak.max(v);
                first = first.min(x);
                if let Some(pos) = cursor {
                    // Si varias lecturas comparten píxel, también cuenta la altura.
                    let dx = (pos.x - x).abs();
                    let d = dx + (pos.y - point.y).abs() / r.height();
                    if dx <= 6. && d < distance {
                        nearest = Some((age, v, point, index));
                        distance = d;
                    }
                }
            }
            draw(p, r, &points, c, mini);
            points.clear();
        }
        if mini {
            return;
        }
        if !peak.is_finite() {
            text(
                p,
                r.center(),
                Align2::CENTER_CENTER,
                "Sin señal",
                12.,
                palette().muted,
            );
            return;
        }
        if first - r.left() > 80. {
            text(
                p,
                pos2((r.left() + first) * 0.5, r.center().y - 11.),
                Align2::CENTER_CENTER,
                "Sin muestras",
                10.,
                palette().muted,
            );
        }
        let c = nearest.map_or(palette().muted, |(_, _, _, i)| colors[i]);
        let caption = if let Some((age, v, point, index)) = nearest {
            p.line_segment(
                [pos2(point.x, r.top()), pos2(point.x, r.bottom())],
                Stroke::new(1., palette().muted),
            );
            p.circle_filled(point, 3., c);
            let seconds = age.round() as u32;
            let prefix = if net {
                ["Bajada ", "Subida "][index]
            } else {
                ""
            };
            format!(
                "−{}:{:02}  ·  {prefix}{}",
                seconds / 60,
                seconds % 60,
                number(v)
            )
        } else {
            format!("Máx. {}{}", number(peak), if net { " Mb/s" } else { "" })
        };
        text(
            p,
            pos2(r.center().x, bottom),
            Align2::CENTER_CENTER,
            caption,
            11.,
            c,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mantiene_picos_valles_y_ultima_muestra() {
        let data = [8., 99., 1., 13., 12., 32., 4.];
        let points: Vec<_> = data
            .iter()
            .enumerate()
            .map(|(i, &y)| pos2(i as f32 / 8., y))
            .collect();
        assert_eq!(
            reduce(&points),
            [points[0], points[1], points[2], points[6]]
        );
    }

    #[test]
    fn escala_de_red_admite_reposo_y_gigabits() {
        assert_eq!(network_scale(0.), 0.1);
        assert_eq!(network_scale(72.), 100.);
        assert_eq!(network_scale(1550.), 2000.);
    }
}
