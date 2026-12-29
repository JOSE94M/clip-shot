//! La ventana de elegir archivos de las demás aplicaciones, que la piden por
//! `org.freedesktop.impl.portal.FileChooser`. Cada petición abre su propia
//! ventana en otro proceso: recibe por la entrada lo que se pide y contesta por
//! la salida. Si se cierra la entrada, es que ya no hace falta.

use crate::{places, thumbs::uri};
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    io::Write,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
    process::{ChildStdin, Command, Stdio},
    sync::Mutex,
};
use zbus::{
    ObjectServer, blocking, interface,
    zvariant::{DeserializeDict, ObjectPath, SerializeDict, Type},
};

pub const CHOOSE: &str = "choose";
const NAME: &str = "org.freedesktop.impl.portal.desktop.files_rs";
/// Donde acaba la petición: la entrada sigue abierta mientras se elige.
pub const END: u8 = 0;

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    #[default]
    Open,
    /// Uno o varios, según `multiple`, pero carpetas.
    Folders,
    Save,
    /// Una carpeta en la que guardar `names`.
    SaveAll,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Request {
    pub mode: Mode,
    pub title: String,
    /// Lo que pone en el botón, si la aplicación lo dice.
    pub accept: String,
    pub multiple: bool,
    /// La carpeta en la que se empieza, como dirección `file://`.
    pub folder: Option<String>,
    /// El nombre con el que guardar.
    pub name: String,
    pub names: Vec<String>,
    /// El filtro que está puesto.
    pub filter: usize,
    /// La ventana que lo pide.
    pub parent: String,
    pub filters: Vec<Filter>,
    pub choices: Vec<Choice>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Filter {
    pub name: String,
    pub globs: Vec<String>,
    pub mimes: Vec<String>,
}

/// Algo más que pregunta la aplicación. Sin opciones, es sí o no.
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Choice {
    pub id: String,
    pub name: String,
    pub value: String,
    pub options: Vec<(String, String)>,
}

#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Answer {
    pub uris: Vec<String>,
    pub filter: Option<usize>,
    pub choices: Vec<(String, String)>,
}

/// Nombre y patrones: 0 es un nombre con comodines y 1, un tipo MIME.
type RawFilter = (String, Vec<(u32, String)>);
type RawChoice = (String, String, Vec<(String, String)>, String);

#[derive(DeserializeDict, Type, Default)]
#[zvariant(signature = "dict")]
struct Options {
    accept_label: Option<String>,
    multiple: Option<bool>,
    directory: Option<bool>,
    filters: Option<Vec<RawFilter>>,
    current_filter: Option<RawFilter>,
    choices: Option<Vec<RawChoice>>,
    current_name: Option<String>,
    current_folder: Option<Vec<u8>>,
    current_file: Option<Vec<u8>>,
    files: Option<Vec<Vec<u8>>>,
}

#[derive(SerializeDict, Type, Default)]
#[zvariant(signature = "dict")]
struct Results {
    uris: Option<Vec<String>>,
    current_filter: Option<RawFilter>,
    choices: Option<Vec<(String, String)>>,
    /// Si no se dice, una aplicación aislada solo podría leerlo.
    writable: Option<bool>,
}

/// Las rutas llegan como en C, acabadas en un cero.
fn path(mut bytes: Vec<u8>) -> PathBuf {
    bytes.truncate(bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len()));
    OsString::from_vec(bytes).into()
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// «_Abrir» señala una tecla; «__» es un guion bajo de verdad.
fn without_mnemonic(label: &str) -> String {
    label.replace("__", "\0").replace('_', "").replace('\0', "_")
}

impl Request {
    /// Devuelve también los filtros como llegaron: hay que contestar con uno.
    fn new(mode: Mode, parent: &str, title: &str, o: Options) -> (Self, Vec<RawFilter>) {
        let mut raw = o.filters.unwrap_or_default();
        let filter = match &o.current_filter {
            // Sin lista, el que está puesto es el único que hay.
            Some(now) if raw.is_empty() => {
                raw.push(now.clone());
                0
            }
            Some(now) => raw.iter().position(|f| f == now).unwrap_or(0),
            None => 0,
        };
        let filters = raw.iter().map(|(name, patterns)| {
            let of = |kind| patterns.iter().filter(|(k, _)| *k == kind).map(|(_, p)| p.clone()).collect();
            Filter { name: name.clone(), globs: of(0), mimes: of(1) }
        });
        let choices = o.choices.unwrap_or_default().into_iter();
        let current = o.current_file.map(path);
        let folder = o.current_folder.map(path).or_else(|| Some(current.as_ref()?.parent()?.to_path_buf()));
        // Un nombre es solo eso: no puede decir en qué carpeta.
        let name = o.current_name.map(PathBuf::from).or(current).map(|p| file_name(&p));
        let request = Self {
            mode: if mode == Mode::Open && o.directory == Some(true) { Mode::Folders } else { mode },
            title: title.into(),
            accept: o.accept_label.as_deref().map(without_mnemonic).unwrap_or_default(),
            multiple: o.multiple == Some(true),
            folder: folder.filter(|f| f.is_absolute()).map(|f| uri(&f)),
            name: name.unwrap_or_default(),
            names: o.files.unwrap_or_default().into_iter().map(|f| file_name(&path(f))).filter(|n| !n.is_empty()).collect(),
            filter,
            parent: parent.into(),
            filters: filters.collect(),
            choices: choices.map(|(id, name, options, value)| Choice { id, name, value, options }).collect(),
        };
        (request, raw)
    }
}

struct FileChooser {
    program: PathBuf,
    /// La última carpeta usada, para quien no diga ninguna.
    last: Mutex<Option<String>>,
}

impl FileChooser {
    async fn ask(&self, server: &ObjectServer, handle: ObjectPath<'_>, (mut request, filters): (Request, Vec<RawFilter>)) -> (u32, Results) {
        if request.folder.is_none() {
            request.folder = self.last.lock().unwrap().clone();
        }
        let answer = match self.show(server, handle, &request).await {
            Ok(Some(answer)) => answer,
            Ok(None) => return (1, Results::default()),
            Err(e) => {
                eprintln!("No se ha podido abrir la ventana: {e:#}");
                return (2, Results::default());
            }
        };
        let used = answer.uris.first().and_then(|u| Some(uri(places::from_uri(u)?.parent()?)));
        *self.last.lock().unwrap() = used;
        let results = Results {
            uris: Some(answer.uris),
            current_filter: answer.filter.and_then(|i| filters.get(i).cloned()),
            choices: Some(answer.choices).filter(|c| !c.is_empty()),
            writable: Some(true),
        };
        (0, results)
    }

    /// Abre la ventana y espera. Nada si se cancela.
    async fn show(&self, server: &ObjectServer, handle: ObjectPath<'_>, request: &Request) -> Result<Option<Answer>> {
        let mut child = Command::new(&self.program).arg(CHOOSE).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let mut input = child.stdin.take().context("sin entrada")?;
        let mut text = toml::to_string(request)?.into_bytes();
        text.push(END);
        let sent = input.write_all(&text);
        let handle = handle.into_owned();
        server.at(&handle, Pending(Mutex::new(Some(input)))).await?;
        let out = ::blocking::unblock(move || child.wait_with_output()).await;
        server.remove::<Pending, _>(&handle).await?;
        sent?;
        let out = out?;
        if !out.status.success() {
            bail!("{}", out.status);
        }
        let text = String::from_utf8(out.stdout)?;
        Ok(if text.is_empty() { None } else { Some(toml::from_str(&text)?) })
    }
}

#[interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl FileChooser {
    async fn open_file(
        &self,
        handle: ObjectPath<'_>,
        _app_id: &str,
        parent: &str,
        title: &str,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> (u32, Results) {
        self.ask(server, handle, Request::new(Mode::Open, parent, title, options)).await
    }

    async fn save_file(
        &self,
        handle: ObjectPath<'_>,
        _app_id: &str,
        parent: &str,
        title: &str,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> (u32, Results) {
        self.ask(server, handle, Request::new(Mode::Save, parent, title, options)).await
    }

    async fn save_files(
        &self,
        handle: ObjectPath<'_>,
        _app_id: &str,
        parent: &str,
        title: &str,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> (u32, Results) {
        self.ask(server, handle, Request::new(Mode::SaveAll, parent, title, options)).await
    }
}

/// Una ventana abierta. Sin su entrada, se cierra sola.
struct Pending(Mutex<Option<ChildStdin>>);

#[interface(name = "org.freedesktop.impl.portal.Request")]
impl Pending {
    fn close(&self) {
        self.0.lock().unwrap().take();
    }
}

/// Atiende a las demás aplicaciones hasta que acabe la sesión.
pub fn serve() -> Result<()> {
    let chooser = FileChooser { program: std::env::current_exe()?, last: Mutex::default() };
    let bus = blocking::connection::Builder::session()?
        .serve_at("/org/freedesktop/portal/desktop", chooser)?
        .name(NAME)?
        .build()?;
    blocking::MessageIterator::from(&bus).for_each(drop);
    bail!("se ha cortado la conexión con el escritorio")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lo_que_pide_una_aplicacion() {
        let images = ("Imágenes".to_string(), vec![(0, "*.png".to_string()), (1, "image/jpeg".to_string())]);
        let all = ("Todo".to_string(), vec![(0, "*".to_string())]);
        let options = Options {
            accept_label: Some("_Subir a mi__web".into()),
            multiple: Some(true),
            filters: Some(vec![all.clone(), images.clone()]),
            current_filter: Some(images.clone()),
            current_folder: Some(b"/tmp/a b\0".to_vec()),
            choices: Some(vec![("cod".into(), "Codificación".into(), vec![("u".into(), "UTF-8".into())], "u".into())]),
            ..Default::default()
        };
        let (request, raw) = Request::new(Mode::Open, "wayland:x", "Elige", options);
        assert_eq!((request.mode, request.multiple, request.filter), (Mode::Open, true, 1));
        assert_eq!((request.accept.as_str(), request.folder.as_deref()), ("Subir a mi_web", Some("file:///tmp/a%20b")));
        assert_eq!((&request.filters[1].globs[..], &request.filters[1].mimes[..]), (&["*.png".to_string()][..], &["image/jpeg".to_string()][..]));
        assert_eq!(raw, [all, images.clone()]);
        // Va y vuelve entero por la entrada, que acaba en un cero.
        let text = toml::to_string(&request).unwrap();
        assert!(!text.as_bytes().contains(&END));
        assert_eq!(format!("{:?}", toml::from_str::<Request>(&text).unwrap()), format!("{request:?}"));

        let options = Options { directory: Some(true), current_filter: Some(images.clone()), ..Default::default() };
        let (request, raw) = Request::new(Mode::Open, "", "", options);
        assert_eq!((request.mode, request.filters.len(), raw.len()), (Mode::Folders, 1, 1));
    }

    #[test]
    fn un_nombre_no_puede_salirse_de_la_carpeta() {
        let save = |o| Request::new(Mode::Save, "", "", o).0;
        assert_eq!(save(Options { current_name: Some("../../.bashrc".into()), ..Default::default() }).name, ".bashrc");
        assert_eq!(save(Options { current_name: Some("..".into()), ..Default::default() }).name, "");
        let now = save(Options { current_file: Some(b"/tmp/x/nota.txt\0".to_vec()), ..Default::default() });
        assert_eq!((now.name.as_str(), now.folder.as_deref()), ("nota.txt", Some("file:///tmp/x")));
        let files = Some(vec![b"../a.txt\0".to_vec(), b"/etc/b\0".to_vec(), b"..\0".to_vec()]);
        assert_eq!(save(Options { files, ..Default::default() }).names, ["a.txt", "b"]);
        // Una carpeta a medias no vale.
        assert_eq!(save(Options { current_folder: Some(b"x\0".to_vec()), ..Default::default() }).folder, None);
    }
}
