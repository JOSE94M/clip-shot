//! Avisa cuando cambia una carpeta abierta o se conecta un disco. Duerme hasta
//! que el núcleo tiene algo que contar.

use crate::Waker;
use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::inotify,
};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    mem::MaybeUninit,
    os::fd::OwnedFd,
    path::Path,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
};

/// Descomprimir mil archivos no debe releer la carpeta mil veces.
const CALM: Duration = Duration::from_millis(250);

pub struct Watcher {
    fd: Option<OwnedFd>,
    /// Cuántas vistas miran cada carpeta: el núcleo da el mismo número a la misma.
    uses: Mutex<HashMap<i32, usize>>,
}

/// Mientras exista, se vigila la carpeta.
pub struct Watch {
    id: i32,
    watcher: Arc<Watcher>,
}

impl Watch {
    pub fn is(&self, id: i32) -> bool {
        self.id == id
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let mut uses = self.watcher.uses.lock().unwrap();
        let Some(n) = uses.get_mut(&self.id) else { return };
        *n -= 1;
        if *n == 0 {
            uses.remove(&self.id);
            if let Some(fd) = &self.watcher.fd {
                let _ = inotify::remove_watch(fd, self.id);
            }
        }
    }
}

pub enum Change {
    Folder(i32),
    /// Se han perdido avisos: puede haber cambiado cualquiera.
    Everything,
    Disks,
}

impl Watcher {
    pub fn start(waker: Waker) -> (Arc<Self>, Receiver<Change>) {
        use inotify::CreateFlags as Create;
        let fd = inotify::init(Create::CLOEXEC | Create::NONBLOCK).ok();
        let watcher = Arc::new(Self { fd, uses: Mutex::default() });
        let (tx, rx) = channel();
        let shared = watcher.clone();
        std::thread::spawn(move || shared.listen(&tx, &waker));
        (watcher, rx)
    }

    pub fn add(self: &Arc<Self>, dir: &Path) -> Option<Watch> {
        use inotify::WatchFlags as On;
        let what = On::CREATE | On::DELETE | On::MOVED_FROM | On::MOVED_TO | On::CLOSE_WRITE | On::ATTRIB;
        let what = what | On::DELETE_SELF | On::MOVE_SELF | On::ONLYDIR;
        let mut uses = self.uses.lock().unwrap();
        let id = inotify::add_watch(self.fd.as_ref()?, dir, what).ok()?;
        *uses.entry(id).or_default() += 1;
        drop(uses);
        Some(Watch { id, watcher: self.clone() })
    }

    fn listen(&self, tx: &Sender<Change>, waker: &Waker) {
        let (Some(fd), Ok(mounts)) = (&self.fd, File::open("/proc/self/mountinfo")) else { return };
        let mut buffer = [MaybeUninit::uninit(); 4096];
        loop {
            // El núcleo marca así que la lista de discos ha cambiado.
            let mut fds = [PollFd::new(fd, PollFlags::IN), PollFd::new(&mounts, PollFlags::PRI)];
            match poll(&mut fds, None) {
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                Err(_) => return,
            }
            let disks = !fds[1].revents().is_empty();
            std::thread::sleep(CALM);
            let (mut changed, mut lost) = (HashSet::new(), false);
            let mut reader = inotify::Reader::new(fd, &mut buffer);
            while let Ok(event) = reader.next() {
                lost |= event.events().contains(inotify::ReadFlags::QUEUE_OVERFLOW);
                changed.insert(event.wd());
            }
            let folders = changed.into_iter().map(Change::Folder);
            let rest = [(lost, Change::Everything), (disks, Change::Disks)];
            for change in folders.chain(rest.into_iter().filter_map(|(on, c)| on.then_some(c))) {
                if tx.send(change).is_err() {
                    return;
                }
            }
            waker.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avisa_de_los_cambios_mientras_alguien_mira() {
        let dir = crate::test_dir("vigilar");
        let (watcher, changes) = Watcher::start(Waker::default());
        let (one, two) = (watcher.add(&dir).unwrap(), watcher.add(&dir).unwrap());
        assert!(one.is(two.id));
        // Que una vista se cierre no deja ciega a la otra.
        drop(one);
        std::fs::write(dir.join("nuevo.txt"), "x").unwrap();
        let change = changes.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(change, Change::Folder(id) if two.is(id)));
        drop(two);
        assert!(watcher.uses.lock().unwrap().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
