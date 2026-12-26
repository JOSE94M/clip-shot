mod chart;
use crate::{
    H, Pulse, W,
    config::{Config, METRICS, RATE, SPAN},
    sensors::format_rate,
};
use std::time::Instant;
use ui_kit::egui::{
    self, Align2, Color32 as C, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2,
};
use ui_kit::{PRESETS, palette};

const MARGEN_IZQUIERDO: f32 = 15.;
const MARGEN_DERECHO: f32 = 5.;

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
fn text(p: &Painter, at: Pos2, a: Align2, s: impl ToString, sz: f32, c: C) {
    p.text(at, a, s.to_string(), FontId::proportional(sz), c);
}
fn label(p: &Painter, x: f32, y: f32, s: impl ToString, sz: f32, c: C) {
    text(p, pos2(x, y), Align2::LEFT_CENTER, s, sz, c);
}
fn color(s: &str) -> C {
    ui_kit::parse(s).unwrap_or(palette().text)
}
fn click(ui: &mut Ui, r: Rect) -> egui::Response {
    ui.interact(
        r,
        ui.scope_id().with((r.min.x as i32, r.min.y as i32)),
        Sense::click(),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn symbol(p: &Painter, i: usize, at: Pos2, size: f32, c: C) {
    let v = |x: f32, y: f32| at + vec2(x, y) * size / 20.;
    let st = Stroke::new((size / 12.).max(1.25), c);
    let line = |x, y, u, w| {
        p.line_segment([v(x, y), v(u, w)], st);
    };
    let frame = |x, y, u, w| {
        p.rect_stroke(
            Rect::from_two_pos(v(x, y), v(u, w)),
            2.,
            st,
            egui::StrokeKind::Middle,
        );
    };
    match i {
        0 => {
            frame(-6.5, -6.5, 6.5, 6.5);
            p.rect_filled(Rect::from_two_pos(v(-3., -3.), v(3., 3.)), 1., c);
            for k in [-4., 0., 4.] {
                for d in [-1., 1.] {
                    line(k, 6.5 * d, k, 9. * d);
                    line(6.5 * d, k, 9. * d, k);
                }
            }
        }
        1 => {
            frame(-9., -6., 9., 5.);
            p.circle_stroke(v(-3., -0.5), size * 0.15, st);
            for j in [-2., 1.] {
                line(2., j, 6., j);
            }
            line(-6., 7.5, 2., 7.5);
        }
        2 => {
            frame(-9., -5., 9., 4.);
            for k in [-5., 0., 5.] {
                line(k, -3., k, 2.);
                line(k, 4., k, 7.);
            }
        }
        3 => {
            p.add(Shape::line(
                [
                    (-10., 0.),
                    (-5., 0.),
                    (-2., -7.),
                    (2., 7.),
                    (5., 0.),
                    (10., 0.),
                ]
                .map(|(x, y)| v(x, y))
                .to_vec(),
                Stroke::new(2., c),
            ));
        }
        4 => {
            p.circle_stroke(at, 6. * size / 20., st);
            p.circle_stroke(at, 2. * size / 20., st);
            for n in 0..8 {
                let (x, y) = (n as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
                line(6. * x, 6. * y, 9. * x, 9. * y);
            }
        }
        5 => {
            line(-6., 0., 6., 0.);
            line(-6., 0., -1., -5.);
            line(-6., 0., -1., 5.);
        }
        6 | 7 => {
            let d = if i == 6 { 1. } else { -1. };
            line(0., -8. * d, 0., 8. * d);
            line(-6., 2. * d, 0., 8. * d);
            line(6., 2. * d, 0., 8. * d);
        }
        _ => {}
    }
}

fn temp(r: Option<f32>, cfg: &Config, unit: bool) -> String {
    r.map_or_else(
        || "—".into(),
        |v| {
            format!(
                "{:.0}°{}",
                cfg.degrees(v),
                if !unit {
                    ""
                } else if cfg.fahrenheit {
                    "F"
                } else {
                    "C"
                }
            )
        },
    )
}
fn temp_color(r: Option<f32>, cfg: &Config, i: usize, normal: C) -> C {
    if r.is_some_and(|v| v >= cfg.limites_c[i] as f32) {
        color(&cfg.alerta)
    } else {
        normal
    }
}

impl Config {
    pub fn panel_width(&self) -> f32 {
        let directions = usize::from(self.descarga) + usize::from(self.subida);
        let n = self.visible().count() + usize::from(directions > 0);
        let size = self.fuente as f32;
        let mut width = MARGEN_IZQUIERDO
            + MARGEN_DERECHO
            + n.saturating_sub(1) as f32 * (self.espacio as f32 * 2. + 1.);
        for i in self.visible() {
            if self.iconos {
                width += size + 6.;
            }
            if self.etiquetas {
                width += size * 2.35;
            }
            if self.uso[i] {
                width += size * if i == 2 && self.ram_gib { 4.7 } else { 2.85 };
            }
            if self.temperatura[i] {
                width += size * 2.35;
            }
            if self.minigraficas {
                width += 38.;
            }
        }
        if directions > 0 {
            width += size * (4.4 * directions as f32 + 2.7);
        }
        width.ceil()
    }
}

impl Pulse {
    pub fn strip(&self, p: &Painter, r: Rect, cfg: &Config) {
        let width = cfg.panel_width();
        let scale = (r.width() / width).min(1.).min(r.height() / 21.);
        let y = r.center().y;
        let size = cfg.fuente as f32 * scale;
        let mut x = r.center().x - width * scale / 2. + MARGEN_IZQUIERDO * scale;
        let fg = color(&cfg.texto);
        if cfg.opacidad != 0 {
            p.rect_filled(
                r,
                7.,
                color(&cfg.fondo).gamma_multiply(cfg.opacidad as f32 / 100.),
            );
        }
        let separate = |mut x: f32| {
            x += cfg.espacio as f32 * scale;
            if cfg.separadores {
                p.line_segment(
                    [pos2(x, y - size * 0.55), pos2(x, y + size * 0.55)],
                    Stroke::new(1., fg.gamma_multiply(0.22)),
                );
            }
            x += (cfg.espacio as f32 + 1.) * scale;
            x
        };
        for (n, i) in cfg.visible().enumerate() {
            let c = color(&cfg.colores[i]);
            let reading = self.last.devices[i];
            if n > 0 {
                x = separate(x);
            }
            if cfg.iconos {
                symbol(p, i, pos2(x + size * 0.55, y), size * 1.12, c);
                x += size + 6. * scale;
            }
            if cfg.etiquetas {
                label(p, x, y, METRICS[i], size * 0.87, c);
                x += size * 2.35;
            }
            if cfg.uso[i] {
                let gib = i == 2 && cfg.ram_gib;
                let val = if gib {
                    reading.memory.map(|m| format!("{:.1} GiB", m.0))
                } else {
                    reading.usage.map(|u| format!("{u:.0}%"))
                };
                let w = size * if gib { 4.7 } else { 2.85 };
                text(
                    p,
                    pos2(x + w * 0.46, y),
                    Align2::CENTER_CENTER,
                    val.unwrap_or_else(|| "—".into()),
                    size,
                    fg,
                );
                x += w;
            }
            if cfg.temperatura[i] {
                text(
                    p,
                    pos2(x + 1.15 * size, y),
                    Align2::CENTER_CENTER,
                    temp(reading.temp, cfg, false),
                    size,
                    temp_color(reading.temp, cfg, i, c),
                );
                x += size * 2.35;
            }
            if cfg.minigraficas {
                self.chart(
                    p,
                    rect(x + 4. * scale, y - size * 0.52, 33. * scale, size * 1.04),
                    chart::Source::Device(i),
                    cfg,
                    chart::Mode::Mini,
                );
                x += 38. * scale;
            }
        }
        if cfg.descarga || cfg.subida {
            if cfg.visible().next().is_some() {
                x = separate(x);
            }
            for (show, icon, hex, rate) in [
                (
                    cfg.descarga,
                    6,
                    &cfg.color_descarga,
                    self.last.network.map(|r| r.download_mbps),
                ),
                (
                    cfg.subida,
                    7,
                    &cfg.color_subida,
                    self.last.network.map(|r| r.upload_mbps),
                ),
            ] {
                if show {
                    symbol(p, icon, pos2(x + size * 0.45, y), size, color(hex));
                    label(p, x + size * 1.1, y, format_rate(rate), size, fg);
                    x += size * 4.4;
                }
            }
            label(p, x, y, "Mb/s", size * 0.88, fg);
        }
    }

    fn network_card(&self, p: &Painter, y: f32, cursor: Option<Pos2>) {
        let cfg = &self.config;
        let down = color(&cfg.color_descarga);
        let up = color(&cfg.color_subida);
        p.rect_filled(rect(16., y, 416., 126.), 14., palette().card);
        p.rect_filled(rect(30., y + 12., 28., 28.), 8., down.gamma_multiply(0.11));
        symbol(p, 6, pos2(39., y + 26.), 13., down);
        symbol(p, 7, pos2(49., y + 26.), 13., up);
        label(p, 68., y + 26., "Red", 16., palette().text);
        label(p, 113., y + 27., "Descarga y subida", 12., palette().muted);
        p.rect_filled(rect(346., y + 13., 70., 26.), 8., down.gamma_multiply(0.10));
        text(
            p,
            pos2(381., y + 26.),
            Align2::CENTER_CENTER,
            "Mb/s",
            14.,
            down,
        );
        for (icon, dy, c, rate) in [
            (6, 63., down, self.last.network.map(|r| r.download_mbps)),
            (7, 96., up, self.last.network.map(|r| r.upload_mbps)),
        ] {
            symbol(p, icon, pos2(40., y + dy), 17., c);
            label(p, 56., y + dy, format_rate(rate), 20., palette().text);
        }
        self.chart(
            p,
            rect(166., y + 51., 244., 48.),
            chart::Source::Network,
            cfg,
            chart::Mode::Detail(cursor),
        );
    }

    fn card(&self, p: &Painter, i: usize, y: f32, cursor: Option<Pos2>) {
        let cfg = &self.config;
        let c = color(&cfg.colores[i]);
        let s = self.last.devices[i];
        p.rect_filled(rect(16., y, 416., 126.), 14., palette().card);
        p.rect_filled(rect(30., y + 12., 28., 28.), 8., c.gamma_multiply(0.11));
        symbol(p, i, pos2(44., y + 26.), 18., c);
        label(p, 68., y + 26., METRICS[i], 16., palette().text);
        let name = self.sensors.names[i]
            .replace(" 8-Core Processor", "")
            .replace("NVIDIA GeForce ", "");
        label(
            &p.with_clip_rect(rect(112., y + 10., 211., 32.)),
            113.,
            y + 27.,
            name,
            12.,
            palette().muted,
        );
        let tc = temp_color(s.temp, cfg, i, c);
        p.rect_filled(rect(346., y + 13., 70., 26.), 8., tc.gamma_multiply(0.10));
        text(
            p,
            pos2(381., y + 26.),
            Align2::CENTER_CENTER,
            temp(s.temp, cfg, true),
            14.,
            tc,
        );
        let value = s.usage.map_or_else(|| "—".into(), |u| format!("{u:.0}"));
        let value_rect = p.text(
            pos2(32., y + 71.),
            Align2::LEFT_CENTER,
            value,
            FontId::proportional(39.),
            palette().text,
        );
        if s.usage.is_some() {
            label(
                p,
                value_rect.right() + 3.,
                y + 77.,
                "%",
                20.,
                palette().muted,
            );
        }
        let detail = match (i, s.memory) {
            (1, Some((a, b))) => format!("VRAM  {a:.1} / {b:.0} GiB"),
            (2, Some((a, b))) => format!("{a:.1} / {b:.1} GiB"),
            (_, _) if s.usage.is_none() => "Sin lectura".to_owned(),
            (0, _) => format!("{} hilos lógicos", self.sensors.threads),
            _ => "En uso".to_owned(),
        };
        label(p, 33., y + 104., detail, 12., palette().muted);
        let plot = rect(166., y + 51., 244., 48.);
        self.chart(
            p,
            plot,
            chart::Source::Device(i),
            cfg,
            chart::Mode::Detail(cursor),
        );
    }

    pub fn screen(&mut self, ui: &mut Ui) {
        let origin = (ui.max_rect().center() - vec2(W as f32, H as f32) / 2.).max(Pos2::ZERO);
        let layer = ui.layer_id();
        ui.ctx().set_transform_layer(
            layer,
            egui::emath::TSTransform::from_translation(origin.to_vec2()),
        );
        let p = ui.painter().clone();
        let body = rect(0., 0., W as f32, H as f32);
        p.rect_filled(body, 17., palette().bg);
        p.rect_stroke(
            body,
            17.,
            Stroke::new(1., palette().border),
            egui::StrokeKind::Inside,
        );
        if ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
            if self.settings.is_some() {
                self.cancel_settings();
            } else {
                self.close = true;
            }
        }
        if let Some(tab) = self.settings {
            self.preferences(ui, tab);
        } else {
            p.rect_filled(
                rect(20., 17., 34., 34.),
                10.,
                palette().highlight.gamma_multiply(0.12),
            );
            symbol(&p, 3, pos2(37., 34.), 23., palette().highlight);
            label(&p, 64., 33., "Pulso", 22., palette().text);
            let live = rect(283., 18., 94., 32.);
            if click(ui, live).clicked() {
                self.paused = !self.paused;
                if !self.paused {
                    self.due = Instant::now();
                }
            }
            let c = if self.paused {
                palette().muted
            } else {
                palette().highlight
            };
            p.rect_filled(live, 16., c.gamma_multiply(0.09));
            p.circle_filled(pos2(299., 34.), 3., c);
            label(
                &p,
                310.,
                34.,
                if self.paused { "En pausa" } else { "En vivo" },
                13.,
                c,
            );
            let gear = rect(388., 15., 40., 38.);
            let hit = click(ui, gear);
            p.rect_filled(
                gear,
                10.,
                if hit.hovered() {
                    palette().hover
                } else {
                    palette().card
                },
            );
            symbol(&p, 4, gear.center(), 21., palette().text);
            if hit.clicked() {
                self.settings = Some(0);
                self.draft = self.config.clone();
                self.message = None;
            }
            let cursor = ui
                .input(|inp| inp.pointer.hover_pos())
                .map(|pos| pos - origin.to_vec2());
            for (n, i) in self.config.orden.into_iter().enumerate() {
                self.card(&p, i, 62. + n as f32 * 132., cursor);
            }
            self.network_card(&p, 458., cursor);
            let mut cfg = self.config.clone();
            let mut range = SPAN.iter().position(|v| *v == cfg.historial_s).unwrap();
            let mut chart = usize::from(cfg.grafica_temperatura);
            segments(
                ui,
                rect(18., 601., 222., 38.),
                &["1 min", "5 min", "15 min"],
                &mut range,
            );
            segments(
                ui,
                rect(258., 601., 172., 38.),
                &["Uso", "Temperatura"],
                &mut chart,
            );
            cfg.historial_s = SPAN[range];
            cfg.grafica_temperatura = chart == 1;
            if cfg != self.config {
                self.apply(cfg);
            }
        }
        if let Some(m) = &self.message {
            p.rect_filled(rect(14., 571., 420., 31.), 8., palette().bg);
            label(&p, 21., 586., m, 12., palette().highlight);
        }
    }
}

fn segments(ui: &mut Ui, r: Rect, options: &[&str], selected: &mut usize) {
    ui.painter().rect_filled(r, 9., palette().field);
    let w = (r.width() - 6.) / options.len() as f32;
    for (i, s) in options.iter().enumerate() {
        let cell = rect(
            r.left() + 3. + i as f32 * w,
            r.top() + 3.,
            w,
            r.height() - 6.,
        );
        let resp = click(ui, cell);
        if resp.clicked() {
            *selected = i;
        }
        let active = i == *selected;
        if active || resp.hovered() {
            ui.painter().rect_filled(
                cell,
                8.,
                if active {
                    palette().accent
                } else {
                    palette().card
                },
            );
        }
        text(
            ui.painter(),
            cell.center(),
            Align2::CENTER_CENTER,
            s,
            13.,
            if active {
                palette().on_accent
            } else if resp.hovered() {
                palette().text
            } else {
                palette().muted
            },
        );
    }
}

fn button(ui: &mut Ui, r: Rect, s: &str, primary: bool) -> bool {
    let resp = click(ui, r);
    let bg = if primary {
        palette().accent
    } else if resp.hovered() {
        palette().hover
    } else {
        palette().card
    };
    ui.painter().rect_filled(r, 9., bg);
    text(
        ui.painter(),
        r.center(),
        Align2::CENTER_CENTER,
        s,
        14.,
        if primary {
            palette().on_accent
        } else {
            palette().text
        },
    );
    resp.clicked()
}

fn reorder(ui: &mut Ui, x: f32, y: f32, direction: f32) -> bool {
    let r = rect(x, y - 14., 32., 28.);
    let response = click(ui, r);
    let p = ui.painter();
    p.rect_filled(
        r,
        9.,
        if response.hovered() {
            palette().hover
        } else {
            palette().card
        },
    );
    let tip = r.center() + vec2(0., 2.5 * direction);
    for dx in [-5., 5.] {
        p.line_segment(
            [tip + vec2(dx, -5. * direction), tip],
            Stroke::new(1.7, palette().text),
        );
    }
    response.clicked()
}

fn toggle(ui: &mut Ui, x: f32, y: f32, on: &mut bool) {
    if click(ui, rect(x - 6., y - 17., 48., 34.)).clicked() {
        *on = !*on;
    }
    ui.painter().rect_filled(
        rect(x, y - 10., 36., 20.),
        10.,
        if *on {
            palette().accent
        } else {
            palette().field
        },
    );
    ui.painter().circle_filled(
        pos2(x + if *on { 26. } else { 10. }, y),
        7.,
        if *on {
            palette().on_accent
        } else {
            palette().muted
        },
    );
}
fn step(
    ui: &mut Ui,
    y: f32,
    name: &str,
    v: &mut u8,
    range: std::ops::RangeInclusive<u8>,
    inc: u8,
    suffix: &str,
) {
    label(ui.painter(), 24., y, name, 14., palette().text);
    if button(ui, rect(274., y - 15., 34., 30.), "−", false) {
        *v = v.saturating_sub(inc).max(*range.start());
    }
    if button(ui, rect(390., y - 15., 34., 30.), "+", false) {
        *v = v.saturating_add(inc).min(*range.end());
    }
    text(
        ui.painter(),
        pos2(349., y),
        Align2::CENTER_CENTER,
        format!("{v}{suffix}"),
        14.,
        palette().text,
    );
}
fn choice(ui: &mut Ui, y: f32, name: &str, names: &[&str], v: &mut bool) {
    label(ui.painter(), 24., y, name, 14., palette().text);
    let mut i = usize::from(*v);
    segments(ui, rect(213., y - 17., 212., 34.), names, &mut i);
    *v = i == 1;
}
fn swatches(ui: &mut Ui, y: f32, name: &str, value: &mut String) {
    label(ui.painter(), 24., y, name, 14., palette().text);
    for (j, hex) in [
        "#59E2C2", "#7CB9FF", "#B69BFF", "#FD98CA", "#FF717B", "#FFB566", "#D8EB72", "#F4F5FA",
        "#14161F",
    ]
    .iter()
    .enumerate()
    {
        let x = 151. + j as f32 * 32.5;
        let hit = click(ui, rect(x - 15., y - 16., 30., 32.));
        if hit.clicked() {
            *value = hex.to_string();
        }
        let p = ui.painter();
        p.circle_filled(pos2(x, y), 9., color(hex));
        p.circle_stroke(
            pos2(x, y),
            if *value == *hex { 12. } else { 9. },
            Stroke::new(
                1.5,
                if *value == *hex {
                    palette().text
                } else {
                    palette().border
                },
            ),
        );
    }
}

impl Pulse {
    fn preferences(&mut self, ui: &mut Ui, mut tab: usize) {
        let p = ui.painter().clone();
        let back = rect(18., 12., 36., 36.);
        if click(ui, back).clicked() {
            self.cancel_settings();
            return;
        }
        symbol(&p, 5, back.center(), 20., palette().text);
        label(&p, 63., 30., "Ajustes", 21., palette().text);
        if button(ui, rect(313., 13., 113., 33.), "Restablecer", false) {
            self.draft = Config::default();
            crate::theme::activate(None);
            ui.ctx().request_repaint();
        }
        let preview = rect(18., 60., 412., 40.);
        p.rect_filled(preview, 10., palette().field);
        self.strip(&p, preview, &self.draft);
        segments(
            ui,
            rect(19., 112., 410., 38.),
            &["Panel", "Lecturas", "Aspecto"],
            &mut tab,
        );
        self.settings = Some(tab);
        let cfg = &mut self.draft;
        match tab {
            0 => {
                for (x, name) in [(25., "Orden"), (263., "Uso"), (350., "Temperatura")] {
                    label(&p, x, 174., name, 12., palette().muted);
                }
                for n in 0..3 {
                    let i = cfg.orden[n];
                    let y = 207. + n as f32 * 42.;
                    let c = color(&cfg.colores[i]);
                    symbol(&p, i, pos2(36., y), 18., c);
                    label(&p, 58., y, METRICS[i], 14., palette().text);
                    if n > 0 && reorder(ui, 126., y, -1.) {
                        cfg.orden.swap(n, n - 1);
                    }
                    if n < 2 && reorder(ui, 164., y, 1.) {
                        cfg.orden.swap(n, n + 1);
                    }
                    toggle(ui, 257., y, &mut cfg.uso[i]);
                    toggle(ui, 369., y, &mut cfg.temperatura[i]);
                    if cfg.visible().next().is_none() && !cfg.descarga && !cfg.subida {
                        cfg.uso[i] = true;
                    }
                }
                p.line_segment(
                    [pos2(24., 318.), pos2(424., 318.)],
                    Stroke::new(1., palette().border),
                );
                for (n, (s, v)) in [
                    ("Iconos", &mut cfg.iconos),
                    ("Nombres", &mut cfg.etiquetas),
                    ("Minigráficas", &mut cfg.minigraficas),
                    ("Separadores", &mut cfg.separadores),
                ]
                .into_iter()
                .enumerate()
                {
                    let x = 24. + (n % 2) as f32 * 211.;
                    let y = 353. + (n / 2) as f32 * 49.;
                    label(&p, x, y, s, 14., palette().text);
                    toggle(ui, x + 148., y, v);
                }
                p.line_segment(
                    [pos2(24., 437.), pos2(424., 437.)],
                    Stroke::new(1., palette().border),
                );
                label(
                    &p,
                    24.,
                    463.,
                    "Velocidad de red en Mb/s",
                    13.,
                    palette().muted,
                );
                label(&p, 24., 501., "Descarga", 14., palette().text);
                label(&p, 235., 501., "Subida", 14., palette().text);
                toggle(ui, 172., 501., &mut cfg.descarga);
                toggle(ui, 383., 501., &mut cfg.subida);
                if !cfg.descarga && !cfg.subida && cfg.visible().next().is_none() {
                    cfg.descarga = true;
                }
                label(
                    &p,
                    24.,
                    551.,
                    "Desactiva las dos lecturas para ocultar un componente.",
                    12.,
                    palette().muted,
                );
            }
            1 => {
                label(&p, 24., 177., "Actualizar cada", 14., palette().text);
                let mut rate = RATE.iter().position(|v| *v == cfg.intervalo_ms).unwrap();
                segments(
                    ui,
                    rect(155., 160., 270., 34.),
                    &["0,5 s", "1 s", "2 s", "5 s", "10 s"],
                    &mut rate,
                );
                cfg.intervalo_ms = RATE[rate];
                choice(ui, 218., "Temperatura", &["°C", "°F"], &mut cfg.fahrenheit);
                choice(
                    ui,
                    259.,
                    "Memoria en el panel",
                    &["Porcentaje", "GiB"],
                    &mut cfg.ram_gib,
                );
                choice(
                    ui,
                    300.,
                    "Sensores de RAM",
                    &["Máxima", "Media"],
                    &mut cfg.ram_media,
                );
                let mut gpu = cfg.gpu as u8;
                step(ui, 340., "Índice de la GPU", &mut gpu, 0..=15, 1, "");
                cfg.gpu = gpu as u32;
                label(
                    &p,
                    24.,
                    376.,
                    "Avisar con color a partir de",
                    12.,
                    palette().muted,
                );
                for (n, name) in METRICS.iter().enumerate() {
                    step(
                        ui,
                        403. + 34. * n as f32,
                        name,
                        &mut cfg.limites_c[n],
                        30..=110,
                        1,
                        " °C",
                    );
                }
            }
            _ => {
                label(&p, 24., 171., "Tema de la ventana", 14., palette().text);
                let mut selected = cfg
                    .tema
                    .as_ref()
                    .and_then(|name| PRESETS.iter().position(|(label, _)| label == name))
                    .map_or(0, |i| i + 1);
                let before = selected;
                let choices: [&str; PRESETS.len() + 1] =
                    std::array::from_fn(|i| if i == 0 { "Común" } else { PRESETS[i - 1].0 });
                segments(ui, rect(19., 186., 410., 34.), &choices, &mut selected);
                if selected != before {
                    cfg.tema = selected.checked_sub(1).map(|i| PRESETS[i].0.to_string());
                    crate::theme::activate(cfg.tema.as_deref());
                    ui.ctx().request_repaint();
                }
                for (n, name) in METRICS.iter().enumerate() {
                    swatches(ui, 243. + 34. * n as f32, name, &mut cfg.colores[n]);
                }
                swatches(ui, 345., "Descarga", &mut cfg.color_descarga);
                swatches(ui, 379., "Subida", &mut cfg.color_subida);
                swatches(ui, 413., "Texto de barra", &mut cfg.texto);
                swatches(ui, 447., "Aviso", &mut cfg.alerta);
                step(
                    ui,
                    485.,
                    "Tamaño de letra",
                    &mut cfg.fuente,
                    10..=18,
                    1,
                    " px",
                );
                step(ui, 523., "Separación", &mut cfg.espacio, 0..=24, 2, " px");
                step(
                    ui,
                    561.,
                    "Opacidad de fondo",
                    &mut cfg.opacidad,
                    0..=100,
                    10,
                    " %",
                );
            }
        }
        if button(ui, rect(19., 607., 194., 36.), "Cancelar", false) {
            self.cancel_settings();
        }
        if button(ui, rect(223., 607., 206., 36.), "Guardar", true) {
            self.apply(self.draft.clone());
        }
    }
}
