//! Abrir archivos con su aplicación, según las reglas de Freedesktop
//! (`mimeapps.list`, `mimeinfo.cache` y los `.desktop`). Nunca ejecuta el
//! archivo: solo se lanzan aplicaciones instaladas.

use crate::{folder, places::xdg, thumbs::uri};
use anyhow::{Context as _, Result, bail};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::Read,
    os::unix::{ffi::OsStringExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    id: String,
    pub name: String,
    /// Nombre o ruta de su icono; vacío si no lo dice.
    pub icon: String,
    exec: String,
    terminal: bool,
    file: PathBuf,
}

/// Abre el archivo con su aplicación predeterminada.
pub fn open(path: &Path) -> Result<()> {
    let system = System::load();
    let kind = system.kind_of(path)?;
    let Some(program) = system.default_for(&kind) else {
        bail!("No hay ninguna aplicación para abrir este archivo ({kind}). Prueba con «Abrir con…».");
    };
    program.launch(path)
}

/// Los nombres de estos tipos y de los que incluyen, con comodines. `None` si
/// vale cualquiera.
pub fn globs(kinds: &[String]) -> Option<Vec<String>> {
    globs_in(&data_dirs().iter().map(|d| d.join("mime")).collect::<Vec<_>>(), kinds)
}

fn globs_in(mime: &[PathBuf], kinds: &[String]) -> Option<Vec<String>> {
    if kinds.iter().any(|k| ["*", "*/*", "application/octet-stream"].contains(&k.as_str())) {
        return None;
    }
    let read = |name: &str| mime.iter().filter_map(|d| fs::read_to_string(d.join(name)).ok()).collect::<String>();
    let (aliases, parents, globs) = (read("aliases"), read("subclasses"), read("globs2"));
    let pairs = |text: &'_ str| text.lines().filter_map(|l| l.split_once(' ')).map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
    let mut wanted: HashSet<String> = kinds.iter().cloned().collect();
    // Se puede pedir por el nombre antiguo.
    wanted.extend(pairs(&aliases).into_iter().filter(|(old, _)| kinds.contains(old)).map(|(_, new)| new));
    let parents = pairs(&parents);
    let is_wanted = |wanted: &HashSet<String>, kind: &str| {
        let whole = |k: &String| k.strip_suffix('*').is_some_and(|start| kind.starts_with(start));
        wanted.contains(kind) || kinds.iter().any(whole) || (kind.starts_with("text/") && wanted.contains("text/plain"))
    };
    loop {
        let more: Vec<_> = parents.iter().filter(|(child, up)| !wanted.contains(child) && is_wanted(&wanted, up)).map(|(c, _)| c.clone()).collect();
        if more.is_empty() {
            break;
        }
        wanted.extend(more);
    }
    let line = |l: &str| {
        let mut parts = l.splitn(4, ':').skip(1);
        let (kind, glob) = (parts.next()?, parts.next()?);
        is_wanted(&wanted, kind).then(|| glob.to_string())
    };
    Some(globs.lines().filter(|l| !l.starts_with('#')).filter_map(line).collect())
}

/// Cuántas son recomendadas y todas ellas, con esas delante.
pub type Choices = (usize, Vec<Program>);

/// El archivo y el nombre de la aplicación predeterminada de un tipo.
pub fn default_for(kind: &str) -> Option<(String, String)> {
    System::load().default_for(kind).map(|p| (p.id, p.name))
}

/// Aplicaciones para «Abrir con…»: todas las que aceptan archivos.
pub fn programs(path: &Path) -> Result<Choices> {
    let system = System::load();
    let mut out = system.programs_for(&system.kind_of(path)?);
    let recommended = out.len();
    let mut rest = system.all();
    rest.retain(|p| !out.iter().any(|o| o.id == p.id));
    out.append(&mut rest);
    Ok((recommended, out))
}

impl Program {
    fn read(id: &str, file: PathBuf) -> Option<Self> {
        let text = fs::read_to_string(&file).ok()?;
        let entry = section(&text, "Desktop Entry");
        let get = |key: &str| entry.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
        let on = |key: &str| get(key) == Some("true");
        if on("Hidden") || get("Type").is_some_and(|t| t != "Application") {
            return None;
        }
        if get("TryExec").is_some_and(|program| find_program(&unescape(program)).is_none()) {
            return None;
        }
        let lang = std::env::var("LC_ALL").or_else(|_| std::env::var("LANG")).unwrap_or_default();
        let lang = lang.split(['.', '@']).next().unwrap_or_default();
        let short = lang.split('_').next().unwrap_or_default();
        let name = [lang, short].iter().find_map(|l| get(&format!("Name[{l}]"))).or_else(|| get("Name"))?;
        let exec = unescape(get("Exec")?);
        Some(Self { id: id.into(), name: unescape(name), icon: get("Icon").map(unescape).unwrap_or_default(), exec, terminal: on("Terminal"), file })
    }

    /// La orden completa para abrir `path`.
    fn command(&self, path: &Path) -> Result<Vec<OsString>> {
        let mut out: Vec<OsString> = Vec::new();
        let mut used = false;
        for word in split(&self.exec)? {
            match word.as_str() {
                "%f" | "%F" => out.push(path.into()),
                "%u" | "%U" => out.push(uri(path).into()),
                "%i" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => continue,
                _ => {
                    let mut text = Vec::new();
                    let mut chars = word.chars();
                    while let Some(c) = chars.next() {
                        if c != '%' {
                            text.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                            continue;
                        }
                        match chars.next() {
                            Some('%') => text.push(b'%'),
                            Some('f' | 'F') => text.extend_from_slice(path.as_os_str().as_encoded_bytes()),
                            Some('u' | 'U') => text.extend_from_slice(uri(path).as_bytes()),
                            Some('c') => text.extend_from_slice(self.name.as_bytes()),
                            Some('k') => text.extend_from_slice(self.file.as_os_str().as_encoded_bytes()),
                            _ => continue,
                        }
                    }
                    out.push(OsString::from_vec(text));
                    used |= ["%f", "%F", "%u", "%U"].iter().any(|code| word.contains(code));
                    continue;
                }
            }
            used = true;
        }
        if !used {
            out.push(path.into());
        }
        if self.terminal {
            let (terminal, flag) = [("xdg-terminal-exec", None), ("x-terminal-emulator", Some("-e"))]
                .into_iter()
                .find_map(|(name, flag)| Some((find_program(name)?, flag)))
                .context("No se encuentra ninguna terminal.")?;
            out.splice(0..0, std::iter::once(terminal.into_os_string()).chain(flag.map(OsString::from)));
        }
        Ok(out)
    }

    pub fn launch(&self, path: &Path) -> Result<()> {
        let command = self.command(path)?;
        let (program, args) = command.split_first().context("La aplicación no dice cómo se abre.")?;
        let dir = path.parent().unwrap_or(Path::new("/"));
        spawn(program, args, dir).with_context(|| format!("No se pudo abrir «{}»", self.name))
    }
}

/// Abre la terminal en esa carpeta: la de esta familia o, si no está, la del
/// sistema. Todas empiezan en la carpeta desde la que se lanzan.
pub fn terminal(dir: &Path) -> Result<()> {
    const KNOWN: [&str; 8] =
        ["term-rs", "xdg-terminal-exec", "x-terminal-emulator", "cosmic-term", "konsole", "kitty", "foot", "alacritty"];
    let program = KNOWN.into_iter().find_map(find_program).context("No se encuentra ninguna terminal.")?;
    spawn(program.as_os_str(), &[], dir).context("No se pudo abrir la terminal")
}

/// Lanza un programa aparte, desde esa carpeta.
fn spawn(program: &OsStr, args: &[OsString], dir: &Path) -> Result<()> {
    let mut child = Command::new(program)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // En su propio grupo: cerrar esta ventana no la cierra a ella.
        .process_group(0)
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub fn dirs(name: &str, usual: &str) -> Vec<PathBuf> {
    let value = std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| usual.into());
    value.split(':').map(PathBuf::from).filter(|p| p.is_absolute()).collect()
}

/// Donde se instalan las aplicaciones y sus iconos, de más a menos importante.
pub fn data_dirs() -> Vec<PathBuf> {
    let mut data = vec![xdg("XDG_DATA_HOME", ".local/share")];
    data.extend(dirs("XDG_DATA_DIRS", "/usr/local/share:/usr/share"));
    data
}

/// Lo que el sistema sabe de tipos y aplicaciones.
struct System {
    /// Carpetas con `mimeapps.list`, de más a menos importante.
    lists: Vec<Associations>,
    /// Carpetas `applications`, igual.
    apps: Vec<PathBuf>,
    /// Carpetas `mime`.
    mime: Vec<PathBuf>,
}

#[derive(Default)]
struct Associations {
    default: HashMap<String, Vec<String>>,
    added: HashMap<String, Vec<String>>,
    removed: HashMap<String, Vec<String>>,
    cached: HashMap<String, Vec<String>>,
}

impl System {
    fn load() -> Self {
        let mut config = vec![xdg("XDG_CONFIG_HOME", ".config")];
        config.extend(dirs("XDG_CONFIG_DIRS", "/etc/xdg"));
        let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
        Self::from(&config, &data_dirs(), &desktops)
    }

    fn from(config: &[PathBuf], data: &[PathBuf], desktops: &str) -> Self {
        let apps: Vec<PathBuf> = data.iter().map(|d| d.join("applications")).collect();
        let mut lists = Vec::new();
        for dir in config.iter().chain(&apps) {
            let own = desktops.split(':').filter(|d| !d.is_empty()).map(|d| format!("{d}-mimeapps.list"));
            for name in own.chain(["mimeapps.list".into()]) {
                let Ok(text) = fs::read_to_string(dir.join(name)) else { continue };
                lists.push(Associations {
                    default: ids(&text, "Default Applications"),
                    added: ids(&text, "Added Associations"),
                    removed: ids(&text, "Removed Associations"),
                    ..Default::default()
                });
            }
            if let Ok(text) = fs::read_to_string(dir.join("mimeinfo.cache")) {
                lists.push(Associations { cached: ids(&text, "MIME Cache"), ..Default::default() });
            }
        }
        Self { lists, apps, mime: data.iter().map(|d| d.join("mime")).collect() }
    }

    /// El tipo por el nombre y, si no dice nada, por cómo empieza.
    fn kind_of(&self, path: &Path) -> Result<String> {
        let meta = fs::metadata(path).context("El archivo ya no existe o no se puede leer")?;
        if meta.is_dir() {
            return Ok("inode/directory".into());
        }
        // Leer una tubería o un dispositivo puede no acabar nunca.
        if !meta.is_file() {
            bail!("Esto no es un archivo normal: no se puede abrir.");
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if let Some(kind) = self.kind_by_name(&name) {
            return Ok(kind);
        }
        let mut start = Vec::new();
        File::open(path).context("No tienes permiso para leer este archivo")?.take(4096).read_to_end(&mut start)?;
        Ok(match &start[..] {
            [0x7f, b'E', b'L', b'F', ..] => "application/x-executable",
            [b'#', b'!', ..] => "application/x-shellscript",
            [b'%', b'P', b'D', b'F', ..] => "application/pdf",
            [0x89, b'P', b'N', b'G', ..] => "image/png",
            [0xff, 0xd8, 0xff, ..] => "image/jpeg",
            [b'P', b'K', 3, 4, ..] => "application/zip",
            start if is_text(start) => "text/plain",
            _ => "application/octet-stream",
        }
        .into())
    }

    fn kind_by_name(&self, name: &str) -> Option<String> {
        let lower = name.to_lowercase();
        // Gana el de más peso; a igual peso, el patrón más largo.
        let mut best: Option<((u32, usize), String)> = None;
        for dir in &self.mime {
            let Ok(text) = fs::read_to_string(dir.join("globs2")) else { continue };
            for line in text.lines().filter(|l| !l.starts_with('#')) {
                let mut parts = line.splitn(4, ':');
                let (Some(weight), Some(kind), Some(glob)) = (parts.next(), parts.next(), parts.next()) else { continue };
                let name = if parts.next().is_some_and(|flags| flags.contains("cs")) { name } else { &lower };
                let hit = match glob.strip_prefix('*') {
                    Some(end) if !end.contains(['*', '?', '[']) => name.ends_with(end),
                    None if !glob.contains(['*', '?', '[']) => name == glob,
                    // Los pocos con otros comodines son archivos que nadie abre a mano.
                    _ => false,
                };
                let rank = (weight.parse().unwrap_or(50), glob.len());
                if hit && best.as_ref().is_none_or(|(r, _)| rank > *r) {
                    best = Some((rank, kind.into()));
                }
            }
        }
        best.map(|(_, kind)| kind)
    }

    /// El tipo y los que lo incluyen, del más concreto al más general.
    fn with_parents(&self, kind: &str) -> Vec<String> {
        let read = |name: &str| -> Vec<(String, String)> {
            let texts = self.mime.iter().filter_map(|d| fs::read_to_string(d.join(name)).ok());
            texts
                .flat_map(|t| {
                    let pairs = t.lines().filter_map(|l| l.split_once(' ').map(|(a, b)| (a.to_string(), b.to_string())));
                    pairs.collect::<Vec<_>>()
                })
                .collect()
        };
        let (parents, aliases) = (read("subclasses"), read("aliases"));
        let mut out = vec![kind.to_string()];
        let mut i = 0;
        while i < out.len() {
            let now = out[i].clone();
            let up = parents.iter().filter(|(child, _)| *child == now).map(|(_, p)| p.clone());
            let up = up.chain((now.starts_with("text/") && now != "text/plain").then(|| "text/plain".to_string()));
            for parent in up.collect::<Vec<_>>() {
                if !out.contains(&parent) {
                    out.push(parent);
                }
            }
            i += 1;
        }
        // Una aplicación puede declarar el nombre antiguo de un tipo.
        let old = |kind: &String| aliases.iter().filter(|(_, new)| new == kind).map(|(old, _)| old.clone()).collect::<Vec<_>>();
        out.iter().flat_map(|k| std::iter::once(k.clone()).chain(old(k))).collect()
    }

    fn program(&self, id: &str) -> Option<Program> {
        self.apps.iter().find_map(|dir| {
            // `kde-okular.desktop` puede ser `kde/okular.desktop`.
            let file = [dir.join(id), dir.join(id.replacen('-', "/", 1))].into_iter().find(|f| f.is_file())?;
            Some(Program::read(id, file))
        })?
    }

    fn default_for(&self, kind: &str) -> Option<Program> {
        self.programs_for(kind).into_iter().next()
    }

    /// Las que abren este tipo, la predeterminada primero. Una hecha para el
    /// tipo va antes que la predeterminada de otro más general.
    fn programs_for(&self, kind: &str) -> Vec<Program> {
        let (mut out, mut seen) = (Vec::new(), HashSet::new());
        for kind in self.with_parents(kind) {
            let mut removed: HashSet<&String> = HashSet::new();
            let defaults = self.lists.iter().filter_map(|l| l.default.get(&kind)).flatten();
            let mut ids: Vec<&String> = defaults.collect();
            for list in &self.lists {
                let own = [&list.added, &list.cached].into_iter().filter_map(|m| m.get(&kind)).flatten();
                ids.extend(own.filter(|id| !removed.contains(id)));
                removed.extend(list.removed.get(&kind).into_iter().flatten());
            }
            for id in ids {
                if seen.insert(id.clone()) {
                    out.extend(self.program(id));
                }
            }
        }
        out
    }

    /// Todas las visibles que aceptan archivos, por nombre.
    fn all(&self) -> Vec<Program> {
        let (mut out, mut seen) = (Vec::new(), HashSet::new());
        for dir in &self.apps {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let id = entry.file_name().to_string_lossy().into_owned();
                if !id.ends_with(".desktop") || !seen.insert(id.clone()) {
                    continue;
                }
                let text = fs::read_to_string(entry.path()).unwrap_or_default();
                let hidden = section(&text, "Desktop Entry").iter().any(|(k, v)| *k == "NoDisplay" && *v == "true");
                let program = Program::read(&id, entry.path()).filter(|_| !hidden);
                out.extend(program.filter(|p| ["%f", "%F", "%u", "%U"].iter().any(|code| p.exec.contains(code))));
            }
        }
        out.sort_by(|a, b| folder::natural(&folder::fold(&a.name), &folder::fold(&b.name)));
        out
    }
}

/// Si un trozo de archivo parece texto. El final puede cortar una letra.
pub fn is_text(start: &[u8]) -> bool {
    !start.contains(&0) && std::str::from_utf8(start).map_or_else(|e| e.error_len().is_none(), |_| true)
}

/// Pares clave y valor de una sección de un archivo `.ini` como los `.desktop`.
pub fn section<'a>(text: &'a str, name: &str) -> Vec<(&'a str, &'a str)> {
    text.lines()
        .map(str::trim)
        .skip_while(|l| l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) != Some(name))
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('=').map(|(k, v)| (k.trim(), v.trim())))
        .collect()
}

fn ids(text: &str, name: &str) -> HashMap<String, Vec<String>> {
    let list = |v: &str| v.split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
    section(text, name).into_iter().map(|(k, v)| (k.to_string(), list(v))).collect()
}

fn unescape(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match (c, if c == '\\' { chars.next() } else { None }) {
            ('\\', Some('s')) => out.push(' '),
            ('\\', Some('n')) => out.push('\n'),
            ('\\', Some('t')) => out.push('\t'),
            ('\\', Some('r')) => out.push('\r'),
            ('\\', Some('\\') | None) => out.push('\\'),
            ('\\', Some(other)) => out.extend(['\\', other]),
            _ => out.push(c),
        }
    }
    out
}

/// Separa las palabras de `Exec`. No pasa por ninguna shell.
fn split(exec: &str) -> Result<Vec<String>> {
    let (mut out, mut word, mut quoted) = (Vec::new(), None::<String>, false);
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            '\\' if quoted => word.get_or_insert_default().extend(chars.next()),
            ' ' | '\t' if !quoted => out.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    if quoted {
        bail!("La aplicación tiene mal escrita su orden de apertura.");
    }
    out.extend(word);
    Ok(out)
}

pub fn find_program(name: &str) -> Option<PathBuf> {
    let runs = |p: &PathBuf| {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if name.contains('/') {
        return Some(PathBuf::from(name)).filter(runs);
    }
    let path = std::env::var_os("PATH").unwrap_or_else(|| OsStr::new("/usr/bin:/bin").into());
    std::env::split_paths(&path).map(|d| d.join(name)).find(runs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn los_nombres_de_un_tipo_y_los_que_incluye() {
        let dir = crate::test_dir("tipos-de-filtro");
        fs::write(dir.join("globs2"), "# x\n50:image/png:*.png\n50:image/jpeg:*.jpg\n50:text/plain:*.txt\n50:text/css:*.css\n50:application/json:*.json\n50:application/x-otro:*.otro\n").unwrap();
        fs::write(dir.join("subclasses"), "application/x-otro application/json\napplication/json text/plain\n").unwrap();
        fs::write(dir.join("aliases"), "image/jpg image/jpeg\n").unwrap();
        let globs = |kinds: &[&str]| globs_in(std::slice::from_ref(&dir), &kinds.iter().map(|k| k.to_string()).collect::<Vec<_>>());
        assert_eq!(globs(&["image/*"]).unwrap(), ["*.png", "*.jpg"]);
        assert_eq!(globs(&["image/jpg"]).unwrap(), ["*.jpg"]);
        assert_eq!(globs(&["text/plain"]).unwrap(), ["*.txt", "*.css", "*.json", "*.otro"]);
        assert_eq!(globs(&["application/json"]).unwrap(), ["*.json", "*.otro"]);
        assert_eq!(globs(&["image/png", "*/*"]), None);
        assert!(globs(&["no/existe"]).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    fn program(exec: &str) -> Program {
        Program { id: "x.desktop".into(), name: "Mi app".into(), icon: String::new(), exec: exec.into(), terminal: false, file: "/x.desktop".into() }
    }

    #[test]
    fn la_orden_lleva_el_archivo_sin_pasar_por_una_shell() {
        let path = Path::new("/tmp/a b; rm -rf $HOME \"x\".txt");
        let run = |exec: &str| -> Vec<String> {
            program(exec).command(path).unwrap().into_iter().map(|w| w.into_string().unwrap()).collect()
        };
        let file = path.to_str().unwrap();
        assert_eq!(run("editor --new %F"), ["editor", "--new", file]);
        assert_eq!(run("ver %i --de=%f 100%%"), ["ver", &format!("--de={file}"), "100%"]);
        assert_eq!(run("web %U"), ["web", "file:///tmp/a%20b%3B%20rm%20-rf%20$HOME%20%22x%22.txt"]);
        assert_eq!(run("\"/opt/Mi app/ver\" \"a \\\"b\\\" \\$c\""), ["/opt/Mi app/ver", "a \"b\" $c", file]);
        assert!(program("roto \"sin cerrar %f").command(path).is_err());
    }

    #[test]
    fn lanza_la_aplicacion_con_el_archivo() {
        let dir = crate::test_dir("lanzar");
        fs::write(dir.join("a b.txt"), "hola").unwrap();
        program(&format!("cp %f {}/copia", dir.display())).launch(&dir.join("a b.txt")).unwrap();
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while fs::read_to_string(dir.join("copia")).unwrap_or_default() != "hola" {
            assert!(std::time::Instant::now() < limit);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(program("/no/existe %f").launch(&dir.join("a b.txt")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    /// Un sistema de mentira con dos carpetas de configuración.
    fn system(dir: &Path) -> System {
        let write = |name: &str, text: &str| {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        let app = |id: &str, extra: &str| {
            let text = format!("[Desktop Entry]\nType=Application\nName={id}\nExec={id} %f\n{extra}\n[Desktop Action x]\nExec=mal\n");
            write(&format!("data/applications/{id}.desktop"), &text);
        };
        app("editor", "");
        app("fotos", "Name[es]=Fotos");
        app("borrada", "Hidden=true");
        app("raro", "NoDisplay=true");
        app("no-esta", "TryExec=/no/existe");
        write("config/mimeapps.list", "[Default Applications]\nimage/png=borrada.desktop;fotos.desktop\ntext/rust=falta.desktop\n");
        write("config/cosmic-mimeapps.list", "[Default Applications]\ntext/plain=editor.desktop\n[Removed Associations]\nimage/png=raro.desktop\n");
        write("data/applications/mimeinfo.cache", "[MIME Cache]\nimage/png=raro.desktop;editor.desktop;no-esta.desktop;\nimage/x-old=raro.desktop\ntext/x-tabla=fotos.desktop\n");
        write(
            "data/mime/globs2",
            "# nota\n80:application/x-lista:cosas.txt\n50:text/plain:*.txt\n50:image/png:*.png\n50:text/rust:*.rs\n\
             50:application/gzip:*.gz\n50:application/x-tar:*.tar.gz\n50:text/x-c++:*.C:cs\n50:text/x-c:*.c:cs\n",
        );
        write("data/mime/subclasses", "text/rust text/plain\n");
        write("data/mime/aliases", "image/x-old image/new\n");
        System::from(&[dir.join("config")], &[dir.join("data")], "cosmic")
    }

    #[test]
    fn elige_la_aplicacion_como_manda_el_sistema() {
        let dir = crate::test_dir("abrir");
        let s = system(&dir);
        let default = |kind: &str| s.default_for(kind).map(|p| p.id);
        // La borrada no cuenta: vale la siguiente.
        assert_eq!(default("image/png").as_deref(), Some("fotos.desktop"));
        // Sin aplicación propia, la del tipo que lo incluye.
        assert_eq!(default("text/rust").as_deref(), Some("editor.desktop"));
        assert_eq!(default("text/x-tabla").as_deref(), Some("fotos.desktop"));
        assert_eq!(default("text/x-nuevo").as_deref(), Some("editor.desktop"));
        assert_eq!(default("image/new").as_deref(), Some("raro.desktop"));
        assert_eq!(default("application/x-executable"), None);
        // «raro» está quitada a propósito y «no-esta» no se puede lanzar.
        let ids: Vec<_> = s.programs_for("image/png").into_iter().map(|p| p.id).collect();
        assert_eq!(ids, ["fotos.desktop", "editor.desktop"]);
        let all: Vec<_> = s.all().into_iter().map(|p| p.id).collect();
        assert_eq!(all, ["editor.desktop", "fotos.desktop"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn el_tipo_sale_del_nombre_y_si_no_del_contenido() {
        let dir = crate::test_dir("tipos");
        let s = system(&dir);
        let kind = |name: &str, start: &[u8]| {
            fs::write(dir.join(name), start).unwrap();
            s.kind_of(&dir.join(name)).unwrap()
        };
        assert_eq!(kind("FOTO.PNG", b""), "image/png");
        assert_eq!(kind("copia.tar.gz", b""), "application/x-tar");
        assert_eq!(kind("cosas.txt", b""), "application/x-lista");
        assert_eq!((kind("a.C", b""), kind("a.c", b"")), ("text/x-c++".into(), "text/x-c".into()));
        assert_eq!(kind("LEEME", "año".as_bytes()), "text/plain");
        assert_eq!(kind("programa", b"\x7fELF\0\0"), "application/x-executable");
        assert_eq!(kind("datos", &[1, 0, 2]), "application/octet-stream");
        assert!(s.kind_of(&dir.join("no-existe")).is_err());
        assert!(s.kind_of(Path::new("/dev/zero")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    /// Compara con `gio`, si está. No forma parte de las pruebas normales:
    /// depende de lo que tenga instalado cada equipo.
    #[test]
    #[ignore]
    fn coincide_con_gio() {
        let s = System::load();
        let names = [
            "a.txt", "a.png", "a.jpg", "a.pdf", "a.mp4", "a.mkv", "a.odt", "a.docx", "a.ods", "a.xlsx", "a.csv", "a.zip",
            "a.tar.gz", "a.7z", "a.deb", "a.rs", "a.py", "a.html", "a.json", "a.toml", "a.md", "a.mp3", "a.ogg", "a.flac",
            "a.svg", "a.webp", "a.gif", "a.epub", "a.iso", "a.sh", "a.desktop", "a.xml", "a.c", "a.appimage", "a.torrent",
        ];
        let mut bad = 0;
        for name in names {
            let Some(kind) = s.kind_by_name(name) else { panic!("sin tipo: {name}") };
            let out = Command::new("gio").args(["mime", &kind]).env("LC_ALL", "C").output().unwrap();
            let out = String::from_utf8_lossy(&out.stdout).into_owned();
            let gio = out.lines().next().and_then(|l| l.split_once(": ")).map(|(_, id)| id.trim().to_string());
            let ours = s.default_for(&kind).map(|p| p.id);
            if gio != ours {
                bad += 1;
                println!("{name} ({kind}): gio {gio:?}, aquí {ours:?}");
            }
        }
        assert_eq!(bad, 0);
    }

    #[test]
    fn se_lanza_desde_la_carpeta() {
        let dir = crate::test_dir("desde-la-carpeta");
        spawn(OsStr::new("sh"), &["-c".into(), "pwd -P > uno; mv uno dos".into()], &dir).unwrap();
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !dir.join("dos").exists() {
            assert!(std::time::Instant::now() < limit);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(fs::read_to_string(dir.join("dos")).unwrap().trim(), fs::canonicalize(&dir).unwrap().to_str().unwrap());
        assert!(spawn(OsStr::new("sh"), &[], &dir.join("no-está")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
