use super::*;
use egui::{Color32, Event, PointerButton, pos2};
use sensors::Reading;
use std::path::Path;

fn demo() -> Pulse {
    let mut pulse = Pulse::new().unwrap();
    pulse.config = Config::default();
    pulse.history.clear();
    pulse.draft = pulse.config.clone();
    pulse.sensors.names = [
        "AMD Ryzen 7 7800X3D",
        "GeForce RTX 5060",
        "2 sensores térmicos",
    ]
    .map(str::to_string);
    let now = Instant::now();
    for n in 0..=60 {
        let t = n as f32;
        let wave = |x: f32| {
            ((t * x).sin() + 0.55 * (t * x * 2.7).cos() + 0.3 * (t * x * 4.2).sin()) * 0.52
        };
        let mut data = [
            Reading {
                usage: Some(29. + wave(0.52) * 18. + if (13..24).contains(&n) { 30. } else { 0. }),
                temp: Some(52. + wave(0.28) * 5.),
                memory: None,
            },
            Reading {
                usage: Some(53. + wave(0.32) * 24. + if (31..=42).contains(&n) { 18. } else { 0. }),
                temp: Some(61. + wave(0.18) * 5.),
                memory: Some((3.4, 8.)),
            },
            Reading {
                usage: Some(44. + wave(0.29) * 4. + if n > 25 { 6. } else { 0. }),
                temp: Some(34. + wave(0.3)),
                memory: Some((15.2, 30.9)),
            },
        ];
        data[2].memory = Some((data[2].usage.unwrap() * 30.9 / 100., 30.9));
        let data = Sample {
            devices: data,
            network: Some(sensors::Rates {
                download_mbps: 16.
                    + wave(0.39) * 12.
                    + if (22..40).contains(&n) { 48. } else { 0. },
                upload_mbps: 5. + wave(0.54) * 4.,
            }),
        };
        pulse.last = data;
        pulse
            .history
            .push_back((now - Duration::from_secs(60 - n), data));
    }
    pulse.due = now + Duration::from_secs(600);
    pulse
}
fn save(path: &Path, size: [usize; 2], pixels: &[Color32]) {
    let mut encoder = png::Encoder::new(
        std::fs::File::create(path).unwrap(),
        size[0] as u32,
        size[1] as u32,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let bytes: Vec<_> = pixels
        .iter()
        .flat_map(|p| p.to_srgba_unmultiplied())
        .collect();
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&bytes)
        .unwrap();
}

struct Preview(Pulse);
impl App for Preview {
    fn finished(&self) -> bool {
        false
    }
    fn ui(&mut self, _: usize, ui: &mut egui::Ui) {
        let r = ui.max_rect();
        ui.painter()
            .rect_filled(r, 9., Color32::from_rgb(23, 25, 34));
        self.0.strip(ui.painter(), r, &self.0.config);
    }
}
#[test]
fn vistas() {
    let mut preview = Preview(demo());
    let size = [W as usize, H as usize];
    let dir = std::env::var_os("SNAPSHOT_DIR").map(std::path::PathBuf::from);
    for (name, page) in [
        ("pulso", None),
        ("panel", Some(0)),
        ("lecturas", Some(1)),
        ("aspecto", Some(2)),
    ] {
        preview.0.settings = page;
        let pixels = ui_kit::render_offscreen(&mut preview.0, size, vec![vec![], vec![]]);
        assert!(pixels.iter().any(|c| c.r() > 180));
        if let Some(dir) = &dir {
            save(&dir.join(format!("{name}.png")), size, &pixels);
        }
    }
    preview.0.config.etiquetas = true;
    let size = [preview.0.config.panel_width() as usize, 32];
    let pixels = ui_kit::render_offscreen(&mut preview, size, vec![vec![], vec![]]);
    // El primer icono conserva el margen al dibujar a tamaño real.
    let inicio = pixels
        .chunks_exact(size[0])
        .filter_map(|fila| fila.iter().position(|c| c.g() > 150))
        .min()
        .unwrap();
    assert!((14..=16).contains(&inicio), "Inicio del icono en {inicio}");
    if let Some(dir) = dir {
        save(&dir.join("barra.png"), size, &pixels);
    }
}

fn press(pulse: &mut Pulse, x: f32, y: f32) {
    let pos = pos2(x, y);
    let btn = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    ui_kit::render_offscreen(
        pulse,
        [W as usize, H as usize],
        vec![
            vec![],
            vec![Event::PointerMoved(pos), btn(true)],
            vec![btn(false)],
            vec![],
        ],
    );
}
#[test]
fn ajustes_interactivos_y_cancelacion() {
    let mut pulse = demo();
    press(&mut pulse, 407., 34.);
    assert_eq!(pulse.settings, Some(0));
    press(&mut pulse, 270., 208.);
    assert!(!pulse.draft.uso[0]);
    press(&mut pulse, 185., 501.);
    assert!(!pulse.draft.descarga && pulse.draft.subida);
    press(&mut pulse, 210., 130.);
    assert_eq!(pulse.settings, Some(1));
    press(&mut pulse, 102., 625.);
    assert_eq!(pulse.settings, None);
    assert!(pulse.config.uso[0]);
    press(&mut pulse, 321., 34.);
    assert!(pulse.paused);
}
#[test]
fn valida_ajustes_y_formato() {
    let mut c = Config::default();
    let raw = toml::to_string(&c).unwrap();
    assert_eq!(toml::from_str::<Config>(&raw).unwrap(), c);
    assert!(c.validate().is_ok());
    c.orden = [0, 0, 9];
    assert!(c.validate().is_err());
    c.orden = [2, 1, 0];
    c.intervalo_ms = 0;
    assert!(c.validate().is_err());
    c.intervalo_ms = 500;
    c.fahrenheit = true;
    assert_eq!(c.degrees(0.), 32.);
    c.uso = [false; 3];
    c.temperatura = [false; 3];
    assert!(c.validate().is_ok());
    c.descarga = false;
    c.subida = false;
    assert!(c.validate().is_err());
}

#[test]
fn cinco_minutos_con_historial_parcial_y_un_pico() {
    let mut pulse = demo();
    pulse.config.historial_s = 300;
    pulse.history.clear();
    let now = Instant::now();
    for age in (0..=163).rev() {
        let a = age as f32;
        let mut sample = pulse.last;
        sample.devices[0].usage = Some(if age == 0 {
            3.
        } else {
            5. + (a * 0.4).sin() * 3.
        });
        sample.devices[1].usage = Some(if age == 123 {
            100.
        } else if (54..150).contains(&age) {
            13. + (a * 1.1).cos() * 8.
        } else {
            4.
        });
        sample.devices[1].memory = Some((0.9, 8.));
        sample.devices[2].usage = Some(100. * 8.1 / 30.9);
        sample.devices[2].memory = Some((8.1, 30.9));
        sample.network = Some(sensors::Rates {
            download_mbps: 18. + 11. * (a * 0.14).sin(),
            upload_mbps: 3. + (a * 0.28).sin(),
        });
        pulse
            .history
            .push_back((now - Duration::from_secs(age), sample));
        pulse.last = sample;
    }
    let size = [W as usize, H as usize];
    let pixels = ui_kit::render_offscreen(&mut pulse, size, vec![vec![], vec![]]);
    if let Some(dir) = std::env::var_os("SNAPSHOT_DIR") {
        save(&Path::new(&dir).join("cinco-minutos.png"), size, &pixels);
    }
    // El pico cae a 100 px del extremo derecho. Con el antiguo salto de
    // un píxel se omitían las muestras de edad impar, entre ellas la de 123 s.
    let gpu = |x: usize, y: usize| pixels[y * size[0] + x].b() > 170;
    assert!((307..314).any(|x| (244..251).any(|y| gpu(x, y))));
    assert!((288..296).any(|y| gpu(410, y)));
    assert!(!(166..270).any(|x| (288..296).any(|y| gpu(x, y))));
    let ram = |y: usize| pixels[y * size[0] + 410].r() > 190;
    assert!((410..415).any(ram));
}

#[test]
fn pausa_separa_tramos_y_reinicia_las_diferencias() {
    let mut pulse = demo();
    let now = Instant::now() + Duration::from_secs(5);
    pulse.due = now;
    assert!(pulse.tick(now));
    let gap = pulse.history[pulse.history.len() - 2].1;
    assert!(
        gap.devices
            .iter()
            .all(|v| v.usage.is_none() && v.temp.is_none())
    );
    assert_eq!(gap.network, None);
    assert_eq!(pulse.last.network, None);
    assert_eq!(pulse.last.devices[0].usage, None);
}

#[test]
fn tema_previsualizado_no_cambia_los_sensores_y_se_puede_cancelar() {
    let mut pulse = demo();
    crate::theme::activate(None);
    let initial = ui_kit::current_theme();
    let config = pulse.config.clone();
    pulse.settings = Some(2);
    // «Común» va delante de los temas, que pueden ser más o menos.
    let width = 404. / (ui_kit::PRESETS.len() + 1) as f32;
    press(&mut pulse, 22. + 2.5 * width, 202.);
    assert_eq!(pulse.draft.tema.as_deref(), Some("Cobre"));
    assert_eq!(ui_kit::current_theme(), ui_kit::Theme::preset(1));
    let raw = toml::to_string(&pulse.draft).unwrap();
    let saved: Config = toml::from_str(&raw).unwrap();
    assert_eq!(saved.tema.as_deref(), Some("Cobre"));
    assert_eq!(saved.colores, config.colores);
    assert_eq!(saved.color_descarga, config.color_descarga);
    assert_eq!(saved.color_subida, config.color_subida);
    assert_eq!(saved.alerta, config.alerta);
    press(&mut pulse, 95., 625.);
    assert_eq!(initial, ui_kit::current_theme());
    assert_eq!(pulse.config, config);
}

#[test]
fn la_ventana_utiliza_las_paletas_del_proyecto() {
    let mut pulse = demo();
    let size = [W as usize, H as usize];
    for (name, _) in ui_kit::PRESETS {
        crate::theme::activate(Some(name));
        let palette = ui_kit::palette();
        let pixels = ui_kit::render_offscreen(&mut pulse, size, vec![vec![], vec![]]);
        let at = |x: usize, y: usize| pixels[y * size[0] + x];
        assert_eq!(at(220, 35), palette.bg);
        assert_eq!(at(221, 72), palette.card);
        assert_eq!(at(34, 610), palette.accent);
    }
    crate::theme::activate(None);
}
