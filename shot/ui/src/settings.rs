use shot_config::{Config, Format, parse_hex};
use ui_kit::{
    App, BG, MUTED, ShortcutEditor,
    egui::{self, Color32, Key, Modifiers, RichText, vec2},
};

/// Ventana de ajustes.
pub struct Settings {
    config: Config,
    save_dir: String,
    shortcut: Option<ShortcutEditor>,
    message: Option<(bool, String)>,
    done: bool,
}

impl Settings {
    pub const SIZE: (u32, u32) = (560, 640);

    pub fn new(config: Config) -> Self {
        let save_dir = config.save_dir.to_string_lossy().into_owned();
        let shortcut =
            ShortcutEditor::available().then(|| ShortcutEditor::new("shot-rs region", "Capturar una zona", "Print"));
        Self { config, save_dir, shortcut, message: None, done: false }
    }

    fn save(&mut self) {
        let dir = std::path::PathBuf::from(self.save_dir.trim());
        let problem = if !dir.is_absolute() {
            Some("La carpeta debe ser una ruta completa, como /home/usuario/Imágenes.".to_string())
        } else if parse_hex(&self.config.color).is_none() {
            Some("El color debe tener la forma #rrggbb.".to_string())
        } else {
            self.config.save_dir = dir;
            self.config.save().err().map(|e| format!("No se ha podido guardar: {e:#}"))
        };
        self.message = Some(match problem {
            Some(text) => (false, text),
            None => (true, "Guardado.".into()),
        });
    }

    fn form(&mut self, ui: &mut egui::Ui) {
        let c = &mut self.config;
        egui::Grid::new("ajustes").num_columns(2).spacing(vec2(18.0, 12.0)).show(ui, |ui| {
            ui.label("Carpeta");
            ui.add(egui::TextEdit::singleline(&mut self.save_dir).desired_width(350.0));
            ui.end_row();
            ui.label("Nombre");
            ui.vertical(|ui| {
                ui.add(egui::TextEdit::singleline(&mut c.filename).desired_width(350.0));
                ui.label(RichText::new("%Y año, %m mes, %d día, %H hora, %M minuto, %S segundo").small().color(MUTED));
            });
            ui.end_row();
            ui.label("Formato");
            ui.horizontal(|ui| {
                for (f, name) in [(Format::Png, "PNG"), (Format::Jpeg, "JPEG"), (Format::Webp, "WebP sin pérdida")] {
                    ui.selectable_value(&mut c.format, f, name);
                }
            });
            ui.end_row();
            ui.label("Calidad JPEG");
            ui.add_enabled(c.format == Format::Jpeg, egui::Slider::new(&mut c.jpeg_quality, 1..=100));
            ui.end_row();
            ui.label("Color inicial");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut c.color).desired_width(80.0).char_limit(7));
                let [r, g, b] = c.rgb();
                let (rect, _) = ui.allocate_exact_size(vec2(22.0, 22.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 5.0, Color32::from_rgb(r, g, b));
            });
            ui.end_row();
            ui.label("Grosor inicial");
            ui.add(egui::Slider::new(&mut c.stroke_width, 1.0..=24.0).integer());
            ui.end_row();
        });
        ui.add_space(10.0);
        ui.checkbox(&mut c.copy_on_save, "Al guardar, copiar también al portapapeles");
        ui.checkbox(&mut c.notify, "Avisar al guardar");
        ui.checkbox(&mut c.magnifier, "Mostrar la lupa al elegir la zona");
        ui.checkbox(&mut c.show_cursor, "Incluir el puntero del ratón en la captura");
        ui.add_space(12.0);
        if let Some(editor) = &mut self.shortcut {
            ui.label("Atajo para capturar una zona");
            ui.add_space(4.0);
            editor.ui(ui);
            return;
        }
        ui.label(
            RichText::new(
                "Atajos: en los ajustes de teclado de tu escritorio, asigna una tecla a\n«shot-rs region», «shot-rs window» o «shot-rs full».",
            )
            .small()
            .color(MUTED),
        );
    }
}

impl App for Settings {
    fn ui(&mut self, _win: usize, ui: &mut egui::Ui) {
        self.done |= ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let rect = ui.ctx().content_rect();
        ui.painter().rect_filled(rect, 0.0, BG);
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(24.0)));
        ui.heading("Ajustes de capturas");
        ui.add_space(14.0);
        self.form(&mut ui);
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            if ui.button("Guardar").clicked() {
                self.save();
            }
            if ui.button("Cerrar").clicked() {
                self.done = true;
            }
            if let Some((ok, text)) = &self.message {
                let color = if *ok { Color32::from_rgb(105, 219, 124) } else { Color32::from_rgb(255, 135, 135) };
                ui.label(RichText::new(text).color(color));
            }
        });
    }

    fn finished(&self) -> bool {
        self.done
    }
}
