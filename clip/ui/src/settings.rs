use clip_core::Config;
use ui_kit::{
    ShortcutEditor, egui,
    settings::{self, Panel, hint, number, section, switch},
};
pub(super) struct Preferences {
    pub panel: Panel,
    config: Config,
    limits: [String; 3],
    lists: [String; 3],
}
impl Preferences {
    pub fn new(config: Config) -> Self {
        let limits = [config.max_items.to_string(), config.max_total_mb.to_string(), config.max_item_mb.to_string()];
        let lists = [&config.password_apps, &config.excluded_apps, &config.terminals].map(|list| list.join("\n"));
        Self { panel: Panel::new("clip-rs"), config, limits, lists }
    }
    pub fn show(&mut self, ui: &mut egui::Ui, editor: &mut ShortcutEditor, saved: &mut Config) -> bool {
        let c = &mut self.config;
        let action = self.panel.show(
            ui,
            "Ajustes del historial",
            &["General", "Privacidad", "Atajo", "Apariencia"],
            editor.confirming(),
            |ui, tab| match tab {
                0 => {
                    section(ui, "Al abrir el historial");
                    switch(ui, &mut c.auto_paste, "Pegar al pulsar Intro", "Desactívalo para copiar sin pegar.");
                    switch(ui, &mut c.near_cursor, "Abrir junto al cursor", "Si lo desactivas, se abre en el centro.");
                    section(ui, "Límites del historial");
                    hint(ui, "Se aplican al guardar la siguiente entrada. Las fijadas no cuentan.");
                    for (v, label) in self.limits.iter_mut().zip(["Entradas", "MB en imágenes", "MB por entrada"]) {
                        number(ui, label, v, u32::MAX.into());
                    }
                }
                1 => {
                    switch(
                        ui,
                        &mut c.save_passwords,
                        "Guardar contraseñas",
                        "Se ocultan y quedan fuera de las búsquedas.",
                    );
                    hint(ui, "Una aplicación por línea. Basta con una parte de su identificador.");
                    for (list, label) in self.lists.iter_mut().zip([
                        "Tratar como contraseñas",
                        "Excluir del historial",
                        "Terminales · pegar con Ctrl + Mayús + V",
                    ]) {
                        section(ui, label);
                        ui.add(egui::TextEdit::multiline(list).desired_rows(2).desired_width(f32::INFINITY));
                    }
                }
                _ => {
                    section(ui, "Abrir el historial");
                    if ShortcutEditor::available() {
                        editor.form_fields(ui);
                    } else {
                        hint(ui, "Asigna «clip-rs toggle» en los ajustes de teclado del escritorio.");
                    }
                }
            },
        );
        if self.panel.tab != 2 {
            editor.cancel_detection();
        }
        match action {
            settings::Action::Close => return true,
            settings::Action::Save => {
                let [Some(items), Some(total), Some(item)] =
                    self.limits.each_ref().map(|s| s.parse::<u32>().ok().filter(|v| *v > 0))
                else {
                    self.panel.tab = 0;
                    self.panel.message = "Revisa los límites del historial.".into();
                    return false;
                };
                c.max_items = items as usize;
                c.max_total_mb = total.into();
                c.max_item_mb = item.into();
                for (draft, list) in
                    self.lists.iter().zip([&mut c.password_apps, &mut c.excluded_apps, &mut c.terminals])
                {
                    if *draft != list.join("\n") {
                        *list = draft.lines().map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
                    }
                }
                let result: anyhow::Result<()> = (|| {
                    let old = Config::load()?;
                    ShortcutEditor::save_pending(std::slice::from_mut(editor))?;
                    if *c != old {
                        ui_kit::write_config(&Config::path(), c)?;
                    }
                    *saved = c.clone();
                    Ok(())
                })();
                if result.is_err() {
                    self.panel.tab = 2;
                }
                self.panel.saved(result);
            }
            _ => {}
        }
        false
    }
}
