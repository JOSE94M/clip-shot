use crate::{keyring, tray};
use anyhow::{Context, Result, bail};
use clip_core::{Clip, ClipEvent, ClipboardBackend, Config, data_dir};
use clip_ipc::{Reply, Request};
use clip_storage::{Key, Store};
use clip_wayland::WaylandClipboard;
use std::{
    io::Read,
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, SystemTime},
};

/// Lo que puede tardar un programa entre soltar lo que tenía copiado y poner lo
/// nuevo. GTK lo hace así en cada copia.
const SWAP: Duration = Duration::from_millis(200);

pub struct Daemon {
    key: Key,
    store: Mutex<Store>,
    config: Arc<LiveConfig>,
    clipboard: Box<dyn ClipboardBackend>,
    paused: AtomicBool,
    /// Conexión de la ventana abierta, si la hay.
    popup: Mutex<Option<UnixStream>>,
    popup_closed: Condvar,
    /// Última entrada copiada, para reponerla si su dueño se cierra.
    last: Mutex<Option<i64>>,
}

pub fn run() -> Result<()> {
    // Menos arenas de malloc: el demonio apenas reserva y así no retiene.
    // SAFETY: se llama antes de crear ningún hilo.
    unsafe { libc::mallopt(libc::M_ARENA_MAX, 2) };

    let _lock = match clip_ipc::lock()? {
        Some(lock) => lock,
        None => {
            println!("clip-rs ya está en marcha.");
            return Ok(());
        }
    };
    let listener = clip_ipc::listen()?;
    let config = Arc::new(LiveConfig::open(Config::path())?);
    let key = keyring::history_key().context("no se puede leer la clave del llavero del sistema")?;
    let store = Store::open(&data_dir(), &key).with_context(|| {
        format!("no se puede abrir el historial; si has perdido el llavero, borra {}", data_dir().display())
    })?;
    let (tx, events) = mpsc::channel();
    let limits = config.clone();
    let clipboard = WaylandClipboard::start(move || limits.get().max_item_mb.saturating_mul(1024 * 1024), tx)?;
    let daemon = Arc::new(Daemon {
        key,
        store: Mutex::new(store),
        config,
        clipboard: Box::new(clipboard),
        paused: AtomicBool::new(false),
        popup: Mutex::new(None),
        popup_closed: Condvar::new(),
        last: Mutex::new(None),
    });

    let server = daemon.clone();
    std::thread::Builder::new().name("socket".into()).stack_size(256 * 1024).spawn(move || {
        for stream in listener.incoming().flatten() {
            let d = server.clone();
            let _ = std::thread::Builder::new().name("cliente".into()).spawn(move || {
                let reply = d.serve(&stream).unwrap_or_else(|e| Reply { error: Some(format!("{e:#}")), ..d.status() });
                let _ = clip_ipc::send(&stream, &reply);
                trim();
            });
        }
    })?;
    tray::start(daemon.clone());

    for event in events {
        if let Err(e) = daemon.on_clipboard(event) {
            eprintln!("no se ha guardado: {e:#}");
        }
        trim();
    }
    bail!("se ha perdido la conexión con el compositor");
}

/// Devuelve al sistema la memoria que dejan libre las imágenes.
fn trim() {
    // SAFETY: `malloc_trim` no tiene precondiciones.
    unsafe { libc::malloc_trim(0) };
}

type Stamp = (SystemTime, u64);
struct LiveConfig {
    path: std::path::PathBuf,
    cached: Mutex<(Option<Stamp>, Arc<Config>)>,
}
fn modified(path: &std::path::Path) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.ino()))
}

impl LiveConfig {
    fn open(path: std::path::PathBuf) -> Result<Self> {
        let stamp = modified(&path);
        let config = Config::load_from(&path)?;
        Ok(Self { path, cached: Mutex::new((stamp, Arc::new(config))) })
    }
    /// Configuración al día: se relee si el archivo ha cambiado.
    fn get(&self) -> Arc<Config> {
        let mut guard = self.cached.lock().unwrap();
        let stamp = modified(&self.path);
        if stamp != guard.0 {
            guard.0 = stamp;
            match Config::load_from(&self.path) {
                Ok(c) => guard.1 = Arc::new(c),
                Err(e) => eprintln!("se mantiene la configuración anterior: {e:#}"),
            }
        }
        guard.1.clone()
    }
}
impl Daemon {
    fn config(&self) -> Arc<Config> {
        self.config.get()
    }
    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn clear(&self) -> Result<()> {
        self.store.lock().unwrap().clear()
    }

    fn status(&self) -> Reply {
        let count = self.store.lock().unwrap().count().unwrap_or(0);
        Reply { paused: self.paused(), count, ..Default::default() }
    }

    fn save(&self, clip: &Clip, source: Option<&str>, secret: bool) -> Result<i64> {
        let config = self.config();
        let mut store = self.store.lock().unwrap();
        let id = store.add(clip, source, secret)?;
        store.prune(config.max_items, config.max_total_mb * 1024 * 1024)?;
        // Los gestores de contraseñas vacían el portapapeles a los pocos segundos:
        // no hay que volver a ponerla.
        *self.last.lock().unwrap() = (!secret).then_some(id);
        Ok(id)
    }

    fn on_clipboard(self: &Arc<Self>, event: ClipEvent) -> Result<()> {
        match event {
            ClipEvent::Copied { clip, app, secret } => {
                let config = self.config();
                let secret = secret || config.is_password_app(app.as_deref());
                if self.paused() || config.is_excluded(app.as_deref()) || secret && !config.save_passwords {
                    *self.last.lock().unwrap() = None;
                    return Ok(());
                }
                self.save(&clip, app.as_deref(), secret)?;
            }
            ClipEvent::Ignored => *self.last.lock().unwrap() = None,
            ClipEvent::Cleared => {
                std::thread::sleep(SWAP);
                let last = *self.last.lock().unwrap();
                // Si ya hay otra cosa copiada, reponer lo anterior la taparía.
                if let Some(id) = last.filter(|_| self.clipboard.is_empty()) {
                    self.offer(id, false)?;
                }
            }
        }
        Ok(())
    }

    /// Toma el portapapeles con una entrada. El contenido no se queda en
    /// memoria: se lee del disco cada vez que alguien pega.
    fn offer(self: &Arc<Self>, id: i64, plain: bool) -> Result<()> {
        let clip = self.store.lock().unwrap().get(id)?.context("esa entrada ya no existe")?;
        let mimes = clip.mimes(plain);
        let weak = Arc::downgrade(self);
        let provider = move |mime: &str| {
            let clip = weak.upgrade().and_then(|d| d.store.lock().unwrap().get(id).ok().flatten());
            clip.map(|c| c.data(mime)).unwrap_or_default()
        };
        self.clipboard.set(mimes, Arc::new(provider))
    }

    fn serve(self: &Arc<Self>, stream: &UnixStream) -> Result<Reply> {
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        match clip_ipc::recv::<Request>(stream)? {
            Request::Toggle => return self.toggle(stream),
            Request::Push { mime, source, len } => {
                if !matches!(mime.as_str(), "image/png" | "image/jpeg" | "image/webp") {
                    bail!("tipo no admitido: {mime}");
                }
                if len > self.config().max_item_mb * 1024 * 1024 {
                    bail!("la imagen supera el tamaño máximo configurado");
                }
                let mut bytes = Vec::new();
                stream.take(len).read_to_end(&mut bytes)?;
                if bytes.len() as u64 != len {
                    bail!("la imagen ha llegado incompleta");
                }
                if self.paused() {
                    bail!("clip-rs está en pausa");
                }
                let id = self.save(&Clip::Image { mime, bytes }, Some(&source), false)?;
                self.offer(id, false)?;
            }
            Request::Activate { id, plain, paste } => {
                self.store.lock().unwrap().touch(id)?;
                *self.last.lock().unwrap() = Some(id);
                self.offer(id, plain)?;
                if paste {
                    let d = self.clone();
                    std::thread::spawn(move || d.paste_after_popup());
                }
            }
            Request::Pin { id, pinned } => self.store.lock().unwrap().set_pinned(id, pinned)?,
            Request::Delete { id } => self.store.lock().unwrap().delete(id)?,
            Request::Clear => self.clear()?,
            Request::Pause { paused } => self.set_paused(paused.unwrap_or(!self.paused())),
            Request::Status => {}
        }
        Ok(self.status())
    }

    fn toggle(&self, stream: &UnixStream) -> Result<Reply> {
        {
            let mut popup = self.popup.lock().unwrap();
            if let Some(open) = popup.take() {
                let _ = open.shutdown(Shutdown::Both);
                return Ok(self.status());
            }
            // Antes de anotarla: si falla, no debe quedar una ventana fantasma.
            clip_ipc::send(stream, &Reply { open: true, key: Some(self.key), ..self.status() })?;
            *popup = Some(stream.try_clone()?);
        }
        // La conexión vive lo que viva la ventana.
        stream.set_read_timeout(None)?;
        let _ = (&*stream).read(&mut [0]);
        let mut popup = self.popup.lock().unwrap();
        // Si ya la cerró otro `toggle`, puede haber una ventana nueva: no tocarla.
        if popup.as_ref().is_some_and(|p| same_socket(p, stream)) {
            *popup = None;
        }
        self.popup_closed.notify_all();
        Ok(self.status())
    }

    /// Espera a que la ventana desaparezca y el foco vuelva a su sitio.
    fn paste_after_popup(&self) {
        let guard = self.popup.lock().unwrap();
        let _ = self.popup_closed.wait_timeout_while(guard, Duration::from_millis(500), |p| p.is_some());
        // La ventana no termina hasta soltar el teclado; este margen es para que
        // la aplicación procese que vuelve a tener el foco.
        std::thread::sleep(Duration::from_millis(15));
        let app = self.clipboard.focused_app();
        if let Err(e) = self.clipboard.paste(self.config().is_terminal(app.as_deref())) {
            eprintln!("no se ha podido pegar: {e:#}");
        }
    }
}

fn same_socket(a: &UnixStream, b: &UnixStream) -> bool {
    use rustix::fs::fstat;
    matches!((fstat(a), fstat(b)), (Ok(x), Ok(y)) if x.st_ino == y.st_ino)
}

#[test]
fn relee_limites_y_privacidad_sin_reiniciar() {
    let path = std::env::temp_dir().join(format!("clip-live-{}.toml", std::process::id()));
    std::fs::write(&path, "max_item_mb = 3").unwrap();
    let live = LiveConfig::open(path.clone()).unwrap();
    assert_eq!(live.get().max_item_mb, 3);
    let next = Config { max_item_mb: 16, save_passwords: false, ..Config::default() };
    ui_kit::write_config(&path, &next).unwrap();
    assert_eq!(*live.get(), next);
    std::fs::write(&path, "valor inválido").unwrap();
    assert_eq!(*live.get(), next);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn solo_repone_lo_anterior_si_no_se_ha_copiado_otra_cosa() {
    #[derive(Clone, Default)]
    struct Fake {
        empty: Arc<AtomicBool>,
        sets: Arc<Mutex<usize>>,
    }
    impl ClipboardBackend for Fake {
        fn set(&self, _: Vec<String>, _: clip_core::Provider) -> Result<()> {
            *self.sets.lock().unwrap() += 1;
            Ok(())
        }
        fn paste(&self, _: bool) -> Result<()> {
            Ok(())
        }
        fn is_empty(&self) -> bool {
            self.empty.load(Ordering::Relaxed)
        }
        fn focused_app(&self) -> Option<String> {
            None
        }
    }
    let dir = std::env::temp_dir().join(format!("clip-reponer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake = Fake::default();
    let daemon = Arc::new(Daemon {
        key: [7; 32],
        store: Mutex::new(Store::open(&dir, &[7; 32]).unwrap()),
        config: Arc::new(LiveConfig::open(dir.join("config.toml")).unwrap()),
        clipboard: Box::new(fake.clone()),
        paused: AtomicBool::new(false),
        popup: Mutex::new(None),
        popup_closed: Condvar::new(),
        last: Mutex::new(None),
    });
    let clip = Clip::Text { text: "uno".into(), html: None };
    daemon.on_clipboard(ClipEvent::Copied { clip, app: None, secret: false }).unwrap();

    // Suelta lo suyo y, mientras se espera, pone lo nuevo.
    fake.empty.store(true, Ordering::Relaxed);
    let other = fake.clone();
    let copying = std::thread::spawn(move || {
        std::thread::sleep(SWAP / 4);
        other.empty.store(false, Ordering::Relaxed);
    });
    daemon.on_clipboard(ClipEvent::Cleared).unwrap();
    copying.join().unwrap();
    assert_eq!(*fake.sets.lock().unwrap(), 0);

    // Se cierra y no queda nada copiado.
    fake.empty.store(true, Ordering::Relaxed);
    daemon.on_clipboard(ClipEvent::Cleared).unwrap();
    assert_eq!(*fake.sets.lock().unwrap(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}
