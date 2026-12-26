//! El icono de cada aplicación, según las reglas de Freedesktop: el tema del
//! escritorio, los que hereda, `hicolor` y, al final, `pixmaps`.

use crate::{
    open::{Program, section},
    places::xdg,
    thumbs,
};
use resvg::{tiny_skia, usvg};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
use ui_kit::egui::ColorImage;

/// Un icono que ocupe más no es un icono.
const MOST: u64 = 4 << 20;

/// Los iconos de unas aplicaciones, en su orden, de `side` píxeles.
pub fn load(programs: &[Program], data: &[PathBuf], side: u32) -> Vec<Option<ColorImage>> {
    let wanted: HashSet<&str> = programs.iter().map(|p| plain(&p.icon)).collect();
    let found = find(&wanted, &theme(), data, side);
    let read = |p: &Program| {
        let own = Some(PathBuf::from(&p.icon)).filter(|i| i.is_absolute());
        draw(own.as_ref().or_else(|| found.get(plain(&p.icon)))?, side)
    };
    programs.iter().map(read).collect()
}

/// Algunas ponen la extensión, aunque no deberían.
fn plain(icon: &str) -> &str {
    [".png", ".svg", ".xpm"].iter().find_map(|end| icon.strip_suffix(end)).unwrap_or(icon)
}

/// El tema elegido en el escritorio, o el de COSMIC si no se sabe.
fn theme() -> String {
    let config = xdg("XDG_CONFIG_HOME", ".config");
    let read = |file: &str| fs::read_to_string(config.join(file)).ok();
    let cosmic = || Some(read("cosmic/com.system76.CosmicTk/v1/icon_theme")?.trim().trim_matches('"').to_string());
    let gtk = |file: &str| {
        let text = read(file)?;
        let entry = section(&text, "Settings");
        entry.iter().find(|(k, _)| *k == "gtk-icon-theme-name").map(|(_, v)| v.trim_matches('"').to_string())
    };
    let found = cosmic().or_else(|| gtk("gtk-4.0/settings.ini")).or_else(|| gtk("gtk-3.0/settings.ini"));
    found.filter(|name| !name.is_empty() && !name.contains('/')).unwrap_or_else(|| "Cosmic".into())
}

/// Lo bien que sirve un archivo; cuanto menos, mejor. Manda el tema y, dentro
/// de él, el primero que no haya que agrandar.
type Rank = (usize, bool, u32);

fn find(wanted: &HashSet<&str>, theme: &str, data: &[PathBuf], side: u32) -> HashMap<String, PathBuf> {
    let mut best: HashMap<String, (Rank, PathBuf)> = HashMap::new();
    let mut look = |dir: &Path, order: usize, size: u32| {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let vector = path.extension().is_some_and(|e| e == "svg");
            if !vector && path.extension().is_none_or(|e| e != "png") {
                continue;
            }
            let Some(name) = path.file_stem().and_then(|n| n.to_str()).filter(|n| wanted.contains(n)) else { continue };
            // Un SVG de 16 está pensado para verse a 16: mejor el grande.
            let rank = (order, size < side, size.abs_diff(side));
            if best.get(name).is_none_or(|(now, _)| rank < *now) {
                best.insert(name.into(), (rank, path));
            }
        }
    };
    let icons: Vec<PathBuf> = data.iter().map(|d| d.join("icons")).collect();
    let (mut themes, mut i) = (vec![theme.to_string()], 0);
    while i < themes.len() {
        let bases: Vec<PathBuf> = icons.iter().map(|d| d.join(&themes[i])).collect();
        let index = bases.iter().find_map(|b| fs::read_to_string(b.join("index.theme")).ok()).unwrap_or_default();
        let get = |section: &[(&str, &str)], key: &str| section.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string());
        let main = section(&index, "Icon Theme");
        let list = |key: &str| get(&main, key).unwrap_or_default();
        for up in list("Inherits").split(',').map(str::trim) {
            if !up.is_empty() && !up.contains('/') && up != "hicolor" && !themes.iter().any(|t| t == up) {
                themes.push(up.into());
            }
        }
        for dir in list("Directories").split(',').map(str::trim).filter(|d| d.contains("apps")) {
            let own = section(&index, dir);
            let number = |key: &str| get(&own, key).and_then(|v| v.parse::<u32>().ok());
            let size = match get(&own, "Type").as_deref() {
                Some("Scalable") => number("MaxSize"),
                _ => None,
            };
            let size = size.or(number("Size")).unwrap_or(48).saturating_mul(number("Scale").unwrap_or(1));
            bases.iter().for_each(|base| look(&base.join(dir), i, size));
        }
        i += 1;
        // Es el último de todos, lo herede quien lo herede.
        if i == themes.len() && !themes.iter().any(|t| t == "hicolor") {
            themes.push("hicolor".into());
        }
    }
    data.iter().for_each(|d| look(&d.join("pixmaps"), usize::MAX, 48));
    best.into_iter().map(|(name, (_, path))| (name, path)).collect()
}

fn draw(path: &Path, side: u32) -> Option<ColorImage> {
    fs::metadata(path).ok().filter(|m| m.is_file() && m.len() <= MOST)?;
    if path.extension().is_none_or(|e| e != "svg") {
        return thumbs::icon(path, side).ok();
    }
    // Un icono no tiene por qué leer otros archivos.
    let nothing = usvg::ImageHrefResolver { resolve_string: Box::new(|_, _, _| None), ..Default::default() };
    let tree = usvg::Tree::from_data(&fs::read(path).ok()?, &usvg::Options::default(), &usvg::Resolvers { image_href: nothing }).ok()?;
    let (size, side_f) = (tree.size(), side as f32);
    let k = (side_f / size.width()).min(side_f / size.height());
    let at = tiny_skia::Transform::from_scale(k, k)
        .post_translate((side_f - size.width() * k) / 2.0, (side_f - size.height() * k) / 2.0);
    let mut out = tiny_skia::Pixmap::new(side, side)?;
    resvg::render(&tree, at, &mut out.as_mut());
    Some(ColorImage::from_rgba_premultiplied([side as usize; 2], out.data()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: &str = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 20'><rect width='10' height='20' fill='#ff0000'/></svg>";

    #[test]
    fn elige_el_del_tema_y_luego_el_mejor_tamano() {
        let dir = crate::test_dir("iconos");
        let put = |path: &str, text: &str| {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        let dirs = "Directories=16x16/apps,48x48/apps,scalable/apps,48x48/mimetypes\n[16x16/apps]\nSize=16\n[48x48/apps]\nSize=48\n\
                    [scalable/apps]\nSize=64\nType=Scalable\nMaxSize=256\n";
        put("icons/Mio/index.theme", &format!("[Icon Theme]\nInherits=Padre,hicolor\n{dirs}"));
        // Se heredan en círculo: no debe dar vueltas.
        put("icons/Padre/index.theme", &format!("[Icon Theme]\nInherits=Mio\n{dirs}"));
        put("icons/hicolor/index.theme", &format!("[Icon Theme]\n{dirs}"));
        put("icons/Mio/16x16/apps/a.png", "");
        put("icons/hicolor/48x48/apps/a.png", "");
        put("icons/hicolor/16x16/apps/b.png", "");
        put("icons/hicolor/48x48/apps/b.png", "");
        put("icons/hicolor/scalable/apps/b.svg", SVG);
        put("icons/Padre/16x16/apps/c.svg", SVG);
        put("icons/hicolor/48x48/mimetypes/d.png", "");
        put("pixmaps/e.png", "");
        let wanted = HashSet::from(["a", "b", "c", "d", "e"]);
        let found = find(&wanted, "Mio", std::slice::from_ref(&dir), 28);
        let of = |name: &str| found.get(name).map(|p| p.strip_prefix(&dir).unwrap().to_str().unwrap());
        assert_eq!(of("a"), Some("icons/Mio/16x16/apps/a.png"));
        assert_eq!(of("b"), Some("icons/hicolor/48x48/apps/b.png"));
        assert_eq!(of("c"), Some("icons/Padre/16x16/apps/c.svg"));
        assert_eq!((of("d"), of("e")), (None, Some("pixmaps/e.png")));

        // Lo que no es cuadrado se centra sin deformar, y lo roto no sale.
        let image = draw(&dir.join("icons/hicolor/scalable/apps/b.svg"), 20).unwrap();
        assert_eq!((image[(10, 10)].to_array(), image[(1, 10)].a()), ([255, 0, 0, 255], 0));
        assert!(draw(&dir.join("pixmaps/e.png"), 20).is_none() && draw(&dir, 20).is_none());
        assert_eq!((plain("ver.png"), plain("org.gnome.Loupe")), ("ver", "org.gnome.Loupe"));
        fs::remove_dir_all(dir).unwrap();
    }

    /// Con las aplicaciones de este equipo.
    #[test]
    #[ignore]
    fn cuantas_tienen_icono() {
        let (_, programs) = crate::open::programs(&Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
        let start = std::time::Instant::now();
        let icons = load(&programs, &crate::open::data_dirs(), 28);
        println!("{} de {} en {:.0?}", icons.iter().flatten().count(), programs.len(), start.elapsed());
        programs.iter().zip(icons).filter(|(_, i)| i.is_none()).for_each(|(p, _)| println!("  sin icono: {} ({})", p.name, p.icon));
    }
}
