//! Pulso solo lee los temas del resto de aplicaciones. Si falta uno o está
//! incompleto, buscamos el siguiente sin cambiar sus preferencias.
use std::{fs, path::PathBuf};
use ui_kit::{PRESETS, Theme};

fn shared(paths: impl IntoIterator<Item = PathBuf>) -> Theme {
    for path in paths {
        if let Ok(raw) = fs::read_to_string(path)
            && let Ok(theme) = toml::from_str::<Theme>(&raw)
            && theme.palette().is_ok()
        {
            return theme;
        }
    }
    Theme::default()
}

pub fn activate(name: Option<&str>) {
    let theme = PRESETS
        .iter()
        .position(|(label, _)| Some(*label) == name)
        .map(Theme::preset)
        .unwrap_or_else(|| {
            shared(
                ["pulso-rs", "clip-rs", "shot-rs", "clock-rs", "files-rs"]
                    .map(|app| ui_kit::config_path(app, "theme.toml")),
            )
        });
    if let Err(e) = theme.activate() {
        eprintln!("No se pudo aplicar el tema de Pulso: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn respeta_prioridad_y_descarta_temas_invalidos() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["pulso", "clip", "shot"].map(|app| dir.path().join(app));
        assert_eq!(shared(paths.clone()), Theme::default());
        let mut bad = Theme::default();
        bad.colors[2] = bad.colors[0].clone();
        ui_kit::write_config(&paths[0], &bad).unwrap();
        ui_kit::write_config(&paths[1], &Theme::preset(1)).unwrap();
        ui_kit::write_config(&paths[2], &Theme::preset(2)).unwrap();
        assert_eq!(shared(paths.clone()), Theme::preset(1));
        ui_kit::write_config(&paths[0], &Theme::preset(3)).unwrap();
        assert_eq!(shared(paths), Theme::preset(3));
    }
}
