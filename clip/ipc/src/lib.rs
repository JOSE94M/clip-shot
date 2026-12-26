//! Protocolo local de clip-rs: una línea JSON y, si procede, bytes detrás.
//! Lo usan la ventana, la línea de órdenes y aplicaciones como shot-rs.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::{
        fs::OpenOptionsExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    time::Duration,
};

const MAX_LINE: usize = 64 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Request {
    /// Abre la ventana (la dibuja quien llama) o cierra la que haya.
    Toggle,
    /// Guarda una imagen y la pone en el portapapeles. Siguen `len` bytes.
    Push {
        mime: String,
        source: String,
        len: u64,
    },
    /// Pone una entrada en el portapapeles y, opcionalmente, la pega.
    Activate {
        id: i64,
        plain: bool,
        paste: bool,
    },
    Pin {
        id: i64,
        pinned: bool,
    },
    Delete {
        id: i64,
    },
    Clear,
    /// Sin valor: alterna.
    Pause {
        paused: Option<bool>,
    },
    Status,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Reply {
    pub error: Option<String>,
    /// Respuesta a `Toggle`: quien llama debe dibujar la ventana.
    pub open: bool,
    pub paused: bool,
    pub count: u64,
    /// Clave del historial, solo para quien va a dibujar la ventana.
    pub key: Option<[u8; 32]>,
}

pub fn socket_path() -> Result<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").context("falta XDG_RUNTIME_DIR")?;
    Ok(PathBuf::from(dir).join("clip-rs.sock"))
}

/// Bloqueo que garantiza un solo demonio. `None` si ya hay otro.
pub fn lock() -> Result<Option<File>> {
    let file = OpenOptions::new().create(true).append(true).mode(0o600).open(socket_path()?.with_extension("lock"))?;
    match rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(file)),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Abre el socket. Hay que tener el bloqueo: borra el que quedara de antes.
pub fn listen() -> Result<UnixListener> {
    let path = socket_path()?;
    let _ = std::fs::remove_file(&path);
    let old = rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o177));
    let listener = UnixListener::bind(&path);
    rustix::process::umask(old);
    listener.with_context(|| format!("no se puede crear {}", path.display()))
}

pub fn connect() -> Result<UnixStream> {
    let s = UnixStream::connect(socket_path()?).context("clip-rs no está en marcha")?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    Ok(s)
}

pub fn send<T: Serialize>(mut s: impl Write, msg: &T) -> Result<()> {
    let mut line = serde_json::to_vec(msg)?;
    line.push(b'\n');
    s.write_all(&line)?;
    Ok(())
}

/// Lee una línea sin consumir lo que venga detrás.
pub fn recv<T: DeserializeOwned>(mut s: impl Read) -> Result<T> {
    let mut line = Vec::new();
    let mut byte = [0];
    loop {
        if s.read(&mut byte)? == 0 {
            bail!("conexión cerrada");
        }
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        if line.len() > MAX_LINE {
            bail!("mensaje demasiado largo");
        }
    }
    Ok(serde_json::from_slice(&line)?)
}

/// Orden sencilla: conecta, envía y espera respuesta.
pub fn call(req: &Request) -> Result<Reply> {
    let s = connect()?;
    send(&s, req)?;
    finish(&s)
}

/// Entrega una imagen a clip-rs, que pasa a ser dueño del portapapeles.
pub fn push_image(mime: &str, source: &str, bytes: &[u8]) -> Result<()> {
    let s = connect()?;
    send(&s, &Request::Push { mime: mime.into(), source: source.into(), len: bytes.len() as u64 })?;
    (&s).write_all(bytes)?;
    finish(&s).map(drop)
}

fn finish(s: &UnixStream) -> Result<Reply> {
    let reply: Reply = recv(s)?;
    match reply.error {
        Some(e) => bail!(e),
        None => Ok(reply),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_linea_no_se_come_los_bytes_que_siguen() {
        let mut a = Vec::new();
        let req = Request::Push { mime: "image/png".into(), source: "shot-rs".into(), len: 3 };
        send(&mut a, &req).unwrap();
        a.write_all(&[1, b'\n', 3]).unwrap();
        let mut b = a.as_slice();
        assert_eq!(recv::<Request>(&mut b).unwrap(), req);
        let mut rest = [0; 3];
        b.read_exact(&mut rest).unwrap();
        assert_eq!(rest, [1, b'\n', 3]);
    }

    #[test]
    fn rechaza_basura_y_lineas_infinitas() {
        let mut a = Vec::new();
        a.write_all(b"{\"cmd\":\"formatear\"}\n").unwrap();
        assert!(recv::<Request>(a.as_slice()).is_err());
        a.clear();
        a.write_all(&vec![b'x'; MAX_LINE + 10]).unwrap();
        assert!(recv::<Request>(a.as_slice()).unwrap_err().to_string().contains("demasiado largo"));
    }
}
