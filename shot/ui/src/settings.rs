use shot_config::{Config, Format, parse_hex};
use std::path::{Path, PathBuf};
use ui_kit::{
    App, ShortcutEditor,
    egui::{self, vec2},
    palette,
    settings::{Action, Panel, error, hint, section, switch},
};

struct Folder {
    path: PathBuf,
    dirs: std::io::Result<Vec<PathBuf>>,
}
impl Folder {
    fn open(path: PathBuf) -> Self {
        let dirs = std::fs::read_dir(&path).map(|entries| {
            let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            dirs.sort();
            dirs
        });
        Self { path, dirs }
    }
    fn show(&mut self, ui: &mut egui::Ui, save_dir: &mut String) -> bool {
        let mut next = None;
        ui.label(self.path.display().to_string());
        let mut done = false;
        ui.horizontal_wrapped(|ui| {
            if ui.button("Subir").clicked() {
                next = self.path.parent().map(Path::to_owned);
            }
            if ui.button("Elegir esta carpeta").clicked() {
                *save_dir = self.path.display().to_string();
                done = true;
            }
            if ui.button("Cancelar").clicked() {
                done = true;
            }
        });
        match &self.dirs {
            Ok(dirs) => {
                egui::ScrollArea::vertical().id_salt("directorios").max_height(200.).show(ui, |ui| {
                    for path in dirs {
                        if ui.button(path.file_name().unwrap_or_default().to_string_lossy()).clicked() {
                            next = Some(path.clone());
                        }
                    }
                });
            }
            Err(e) => error(ui, e.to_string()),
        }
        if let Some(path) = next {
            *self = Self::open(path);
        }
        done
    }
}
pub struct Settings {
    pub(crate) panel: Panel,
    folder: Option<Folder>,
    config: Config,
    save_dir: String,
    mode: usize,
    shortcuts: Option<[ShortcutEditor; 3]>,
    pub(crate) saved_magnifier: Option<bool>,
    done: bool,
}

const MODES: [(&str, &str, &str); 3] = [
    ("Zona", "shot-rs region", "Capturar una zona"),
    ("Ventana", "shot-rs window", "Capturar la ventana activa"),
    ("Pantalla completa", "shot-rs full", "Capturar la pantalla completa"),
];

fn editor(mode: usize) -> ShortcutEditor {
    let (_, command, name) = MODES[mode];
    ShortcutEditor::with_modifiers(command, name, "Print", [false, false, mode == 1, mode == 2])
}

impl Settings {
    pub const SIZE: (u32, u32) = (560, 640);

    pub fn new(config: Config) -> Self {
        let save_dir = config.save_dir.to_string_lossy().into_owned();
        let shortcuts = ShortcutEditor::available().then(|| std::array::from_fn(editor));
        Self {
            mode: 0,
            config,
            save_dir,
            shortcuts,
            panel: Panel::new("shot-rs"),
            folder: None,
            saved_magnifier: None,
            done: false,
        }
    }

    fn save(&mut self) {
        let dir = PathBuf::from(&self.save_dir);
        if !dir.is_absolute() || dir.is_file() || !self.config.valid_filename() {
            self.panel.tab = 0;
            self.panel.message = "Revisa la carpeta y el nombre.".into();
            return;
        }
        if parse_hex(&self.config.color).is_none() {
            self.panel.tab = 1;
            self.panel.message = "Revisa el color de dibujo.".into();
            return;
        }
        let result = (|| {
            let old = Config::load()?;
            if let Some(editors) = &mut self.shortcuts {
                if let Err(e) = ShortcutEditor::save_pending(editors) {
                    self.panel.tab = 2;
                    return Err(e);
                }
                *editors = std::array::from_fn(editor);
            }
            self.config.save_dir = dir;
            if self.config != old {
                ui_kit::write_config(&Config::path(), &self.config)?;
            }
            self.saved_magnifier = Some(self.config.magnifier);
            Ok(())
        })();
        self.panel.saved(result);
    }
}
impl App for Settings {
    fn shortcut_editor(&mut self, _win: usize) -> Option<&mut ShortcutEditor> {
        self.shortcuts.as_mut().map(|editors| &mut editors[self.mode])
    }

    fn ui(&mut self, _win: usize, ui: &mut egui::Ui) {
        // La ventana puede ser mayor que el panel (mosaico, maximizada).
        ui.painter().rect_filled(ui.max_rect(), 0.0, palette().bg);
        self.panel(ui);
    }

    fn finished(&self) -> bool {
        self.done
    }
}

impl Settings {
    /// El panel centrado, sin nada alrededor.
    pub(crate) fn panel(&mut self, ui: &mut egui::Ui) {
        let rect = egui::Rect::from_center_size(
            ui.max_rect().center(),
            ui.max_rect().size().min(vec2(Self::SIZE.0 as f32, Self::SIZE.1 as f32)),
        );
        ui.painter().rect_filled(rect, 12., palette().bg);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(20.)));
        let confirm = self.shortcuts.as_ref().is_some_and(|e| e.iter().any(ShortcutEditor::confirming));
        let c = &mut self.config;
        let action = self.panel.show(
            &mut child,
            "Ajustes de capturas",
            &["Archivos", "Captura", "Atajos", "Apariencia"],
            confirm,
            |ui, tab| match tab {
                0 => {
                    section(ui, "Carpeta de destino");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.save_dir)
                                .desired_width((ui.available_width() - 100.).max(60.)),
                        );
                        if ui.button("Elegir…").clicked() {
                            let dir = PathBuf::from(&self.save_dir);
                            let start =
                                dir.ancestors().find(|p| p.is_absolute() && p.is_dir()).unwrap_or(Path::new("/"));
                            self.folder = Some(Folder::open(start.into()));
                        }
                    });
                    let dir = PathBuf::from(&self.save_dir);
                    if !dir.is_absolute() || dir.is_file() {
                        error(ui, "Indica una ruta absoluta a una carpeta.");
                    }
                    if let Some(folder) = &mut self.folder {
                        if folder.show(ui, &mut self.save_dir) {
                            self.folder = None;
                        }
                        return;
                    }
                    section(ui, "Nombre del archivo");
                    ui.add(egui::TextEdit::singleline(&mut c.filename).desired_width(f32::INFINITY));
                    hint(ui, "%Y año · %m mes · %d día · %H hora · %M minuto · %S segundo");
                    section(ui, "Formato");
                    if let Some(i) = ui_kit::tabs(ui, &["PNG", "JPEG", "WebP sin pérdida"], c.format as usize) {
                        c.format = [Format::Png, Format::Jpeg, Format::Webp][i];
                    }
                    if c.format == Format::Jpeg {
                        ui.add(egui::Slider::new(&mut c.jpeg_quality, 1..=100).text("Calidad JPEG"));
                    }
                    if c.valid_filename() {
                        c.save_dir = dir;
                        hint(
                            ui,
                            format!("Ejemplo · {}", c.new_path().file_name().unwrap_or_default().to_string_lossy()),
                        );
                    } else {
                        error(ui, "Revisa el nombre y los códigos de fecha. Evita las barras y los nombres largos.");
                    }
                    switch(ui, &mut c.copy_on_save, "Copiar al guardar", "Deja la imagen en el portapapeles.");
                    switch(ui, &mut c.notify, "Mostrar un aviso", "Confirma que se ha guardado la captura.");
                }
                1 => {
                    section(ui, "Selección");
                    switch(ui, &mut c.magnifier, "Lupa", "Amplía la zona bajo el puntero.");
                    switch(ui, &mut c.show_cursor, "Incluir el puntero", "Aparecerá en la siguiente captura.");
                    section(ui, "Anotaciones");
                    hint(ui, "Valores iniciales para la siguiente captura.");
                    ui.horizontal(|ui| {
                        ui.label("Color");
                        let mut rgb = c.rgb();
                        if ui.color_edit_button_srgb(&mut rgb).changed() {
                            c.color = crate::toolbar::to_hex(rgb);
                        }
                        ui.add(egui::TextEdit::singleline(&mut c.color).desired_width(90.));
                    });
                    if parse_hex(&c.color).is_none() {
                        error(ui, "Usa #RRGGBB.");
                    }
                    ui.add(egui::Slider::new(&mut c.stroke_width, 1.0..=24.0).integer().text("Grosor"));
                }
                _ => {
                    section(ui, "Atajos de captura");
                    if let Some(editors) = &mut self.shortcuts {
                        if let Some(i) = ui_kit::tabs(ui, &MODES.map(|m| m.0), self.mode) {
                            editors[self.mode].cancel_detection();
                            self.mode = i;
                        }
                        ui.add_space(6.);
                        editors[self.mode].form_fields(ui);
                        hint(ui, "Puedes cambiar los tres atajos antes de guardar.");
                    } else {
                        hint(ui, "Asigna estas órdenes en los ajustes de teclado del escritorio.");
                        for (label, cmd, _) in MODES {
                            ui.label(format!("{label} · {cmd}"));
                        }
                    }
                }
            },
        );
        if self.panel.tab != 2
            && let Some(editors) = &mut self.shortcuts
        {
            editors[self.mode].cancel_detection();
        }
        match action {
            Action::Close => self.done = true,
            Action::Save => self.save(),
            _ => {}
        }
    }
}
