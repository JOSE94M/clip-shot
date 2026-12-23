//! Historial cifrado: SQLite e imágenes como archivos con nombre = hash con clave.

mod crypto;
pub use crypto::{Key, new_key};

use anyhow::{Context, Result};
use clip_core::{Clip, Kind};
use crypto::Cipher;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs,
    io::Cursor,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const THUMB: (u32, u32) = (480, 300);
/// Texto que se carga por entrada para buscar y previsualizar.
const PREVIEW_CHARS: usize = 2000;

pub struct Store {
    db: Connection,
    dir: PathBuf,
    cipher: Cipher,
}

/// Fila del historial, sin el contenido completo.
#[derive(Clone, Debug)]
pub struct Entry {
    pub id: i64,
    pub hash: String,
    pub kind: Kind,
    pub preview: String,
    pub width: u32,
    pub height: u32,
    pub size: u64,
    /// Aplicación de origen.
    pub source: Option<String>,
    pub pinned: bool,
    /// Contraseña: se guarda, pero no se enseña.
    pub secret: bool,
    /// Segundos desde 1970.
    pub used: i64,
}

impl Store {
    pub fn open(dir: &Path, key: &Key) -> Result<Self> {
        for d in [dir.to_path_buf(), dir.join("blobs"), dir.join("thumbs")] {
            fs::DirBuilder::new().recursive(true).mode(0o700).create(&d)?;
        }
        let path = dir.join("history.db");
        // Se crea antes que SQLite para que nazca con permisos 0600.
        fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&path)?;
        let db = Connection::open(&path).with_context(|| format!("no se puede abrir {}", path.display()))?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA secure_delete = ON;
             PRAGMA busy_timeout = 2000;
             PRAGMA cache_size = -512;",
        )?;
        let mut store = Self { db, dir: dir.to_path_buf(), cipher: Cipher::new(key) };
        store.upgrade()?;
        // Con otra clave no se podría leer nada: mejor decirlo que mezclar.
        let sample: Option<Vec<u8>> =
            store.db.query_row("SELECT preview FROM entries LIMIT 1", [], |r| r.get(0)).optional()?;
        sample.map(|s| store.cipher.open(&s)).transpose()?;
        Ok(store)
    }

    /// Crea las tablas y cifra el historial de la 0.1.0, que no lo estaba.
    fn upgrade(&mut self) -> Result<()> {
        if self.version()? == 1 {
            return Ok(());
        }
        self.db.execute_batch("BEGIN IMMEDIATE")?;
        let old = match self.upgrade_tables() {
            Ok(old) => old,
            Err(e) => {
                let _ = self.db.execute_batch("ROLLBACK");
                return Err(e);
            }
        };
        self.db.execute_batch("COMMIT")?;
        if let Some(images) = old {
            for hash in images {
                let _ = fs::remove_file(self.blob_path(&hash));
                let _ = fs::remove_file(self.thumb_path(&hash));
            }
            // Que el texto sin cifrar no quede en huecos ni en el diario.
            self.db.execute_batch("VACUUM")?;
            self.checkpoint()?;
        }
        Ok(())
    }

    fn version(&self) -> Result<i64> {
        Ok(self.db.query_row("PRAGMA user_version", [], |r| r.get(0))?)
    }

    /// Devuelve las imágenes sin cifrar que sobran si había un historial antiguo.
    fn upgrade_tables(&mut self) -> Result<Option<Vec<String>>> {
        // Otro proceso puede haberlo hecho mientras se esperaba el bloqueo.
        if self.version()? == 1 {
            return Ok(None);
        }
        let had = self.db.table_exists(None, "entries")?;
        if had {
            self.db.execute_batch("DROP INDEX IF EXISTS entries_used; ALTER TABLE entries RENAME TO plain;")?;
        }
        self.db.execute_batch(
            "CREATE TABLE entries (
                 id INTEGER PRIMARY KEY,
                 hash TEXT NOT NULL UNIQUE,
                 kind TEXT NOT NULL,
                 preview BLOB NOT NULL,
                 text BLOB NOT NULL,
                 html BLOB,
                 mime TEXT,
                 width INTEGER NOT NULL DEFAULT 0,
                 height INTEGER NOT NULL DEFAULT 0,
                 size INTEGER NOT NULL,
                 source BLOB,
                 secret INTEGER NOT NULL DEFAULT 0,
                 pinned INTEGER NOT NULL DEFAULT 0,
                 used INTEGER NOT NULL
             );
             CREATE INDEX entries_used ON entries (pinned, used);
             PRAGMA user_version = 1;",
        )?;
        if !had {
            return Ok(None);
        }
        type Row = (String, String, String, Option<String>, Option<String>, Option<String>, bool);
        let rows: Vec<Row> = self
            .db
            .prepare("SELECT hash, kind, text, html, mime, source, pinned FROM plain ORDER BY used")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?
            .collect::<Result<_, _>>()?;
        let mut images = Vec::new();
        for (hash, kind, text, html, mime, source, pinned) in rows {
            let clip = match Kind::parse(&kind) {
                Kind::Text => Clip::Text { text, html },
                Kind::Files => Clip::Files(text),
                Kind::Image => {
                    // Sin su archivo, la entrada ya estaba rota.
                    let Ok(bytes) = fs::read(self.blob_path(&hash)) else { continue };
                    images.push(hash);
                    Clip::Image { mime: mime.unwrap_or_else(|| "image/png".into()), bytes }
                }
            };
            let id = self.add(&clip, source.as_deref(), false)?;
            self.set_pinned(id, pinned)?;
        }
        self.db.execute_batch("DROP TABLE plain")?;
        Ok(Some(images))
    }

    /// Vacía el diario de SQLite, para que lo borrado no siga en él.
    fn checkpoint(&self) -> Result<()> {
        Ok(self.db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?)
    }

    /// Guarda un contenido, o lo sube arriba si ya estaba.
    pub fn add(&mut self, clip: &Clip, source: Option<&str>, secret: bool) -> Result<i64> {
        let hash = self.cipher.id(&clip.hash());
        let now = self.next_stamp()?;
        let known: Option<i64> =
            self.db.query_row("SELECT id FROM entries WHERE hash = ?1", [&hash], |r| r.get(0)).optional()?;
        if let Some(id) = known {
            self.db.execute("UPDATE entries SET used = ?2, secret = secret OR ?3 WHERE id = ?1", params![id, now, secret])?;
            return Ok(id);
        }
        let (mut text, mut html, mut mime) = ("", None, None);
        let (mut width, mut height) = (0, 0);
        let size = match clip {
            Clip::Text { text: t, html: h } => {
                (text, html) = (t, h.as_deref());
                t.len() + h.as_ref().map_or(0, String::len)
            }
            Clip::Files(list) => {
                text = list;
                list.len()
            }
            Clip::Image { mime: m, bytes } => {
                (width, height) = self.write_image(&hash, bytes)?;
                mime = Some(m);
                bytes.len()
            }
        };
        let preview: String = text.chars().take(PREVIEW_CHARS).collect();
        self.db.execute(
            "INSERT INTO entries (hash, kind, preview, text, html, mime, width, height, size, source, secret, used)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                hash,
                clip.kind().as_str(),
                self.cipher.seal(preview.as_bytes())?,
                self.cipher.seal(text.as_bytes())?,
                html.map(|h| self.cipher.seal(h.as_bytes())).transpose()?,
                mime,
                width,
                height,
                size as i64,
                source.map(|s| self.cipher.seal(s.as_bytes())).transpose()?,
                secret,
                now
            ],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    /// Milisegundos actuales, siempre mayores que los ya usados.
    fn next_stamp(&self) -> Result<i64> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64;
        let last: Option<i64> = self.db.query_row("SELECT MAX(used) FROM entries", [], |r| r.get(0))?;
        Ok(now.max(last.unwrap_or(0) + 1))
    }

    fn write_image(&self, hash: &str, bytes: &[u8]) -> Result<(u32, u32)> {
        let img = decode(bytes).context("imagen no válida")?;
        let thumb = if img.width() > THUMB.0 || img.height() > THUMB.1 {
            img.thumbnail(THUMB.0, THUMB.1)
        } else {
            img.clone()
        };
        let mut png = Vec::new();
        thumb.into_rgba8().write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;
        write_private(&self.thumb_path(hash), &self.cipher.seal(&png)?)?;
        write_private(&self.blob_path(hash), &self.cipher.seal(bytes)?)?;
        Ok((img.width(), img.height()))
    }

    /// Miniatura en PNG, ya descifrada.
    pub fn thumb(&self, hash: &str) -> Result<Vec<u8>> {
        self.cipher.open(&fs::read(self.thumb_path(hash))?)
    }

    fn blob_path(&self, hash: &str) -> PathBuf {
        self.dir.join("blobs").join(hash)
    }

    fn thumb_path(&self, hash: &str) -> PathBuf {
        self.dir.join("thumbs").join(hash)
    }

    /// Todo el historial: primero lo fijado, luego lo más reciente.
    pub fn list(&self) -> Result<Vec<Entry>> {
        let mut stmt = self.db.prepare(
            "SELECT id, hash, kind, preview, width, height, size, source, pinned, used / 1000, secret
             FROM entries ORDER BY pinned DESC, used DESC",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            out.push(Entry {
                id: r.get(0)?,
                hash: r.get(1)?,
                kind: Kind::parse(&r.get::<_, String>(2)?),
                preview: self.cipher.open_text(&r.get::<_, Vec<u8>>(3)?)?,
                width: r.get(4)?,
                height: r.get(5)?,
                size: r.get::<_, i64>(6)? as u64,
                source: r.get::<_, Option<Vec<u8>>>(7)?.map(|s| self.cipher.open_text(&s)).transpose()?,
                pinned: r.get(8)?,
                used: r.get(9)?,
                secret: r.get(10)?,
            });
        }
        Ok(out)
    }

    pub fn get(&self, id: i64) -> Result<Option<Clip>> {
        let row = self
            .db
            .query_row("SELECT hash, kind, text, html, mime FROM entries WHERE id = ?1", [id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    Kind::parse(&r.get::<_, String>(1)?),
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, Option<Vec<u8>>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .optional()?;
        let Some((hash, kind, text, html, mime)) = row else { return Ok(None) };
        let text = self.cipher.open_text(&text)?;
        let html = html.map(|h| self.cipher.open_text(&h)).transpose()?;
        Ok(Some(match kind {
            Kind::Text => Clip::Text { text, html },
            Kind::Files => Clip::Files(text),
            Kind::Image => Clip::Image {
                mime: mime.unwrap_or_else(|| "image/png".into()),
                bytes: self.cipher.open(&fs::read(self.blob_path(&hash))?)?,
            },
        }))
    }

    pub fn touch(&mut self, id: i64) -> Result<()> {
        let now = self.next_stamp()?;
        self.db.execute("UPDATE entries SET used = ?2 WHERE id = ?1", params![id, now])?;
        Ok(())
    }

    pub fn set_pinned(&mut self, id: i64, pinned: bool) -> Result<()> {
        self.db.execute("UPDATE entries SET pinned = ?2 WHERE id = ?1", params![id, pinned])?;
        Ok(())
    }

    pub fn delete(&mut self, id: i64) -> Result<()> {
        self.delete_where("id = ?1", [id])
    }

    /// Borra todo salvo lo fijado.
    pub fn clear(&mut self) -> Result<()> {
        self.delete_where("pinned = 0", [])?;
        self.checkpoint()
    }

    fn delete_where(&mut self, filter: &str, args: impl rusqlite::Params) -> Result<()> {
        let hashes = self
            .db
            .prepare(&format!("DELETE FROM entries WHERE {filter} RETURNING hash, kind"))?
            .query_map(args, |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        for (hash, kind) in hashes {
            if Kind::parse(&kind) == Kind::Image {
                let _ = fs::remove_file(self.blob_path(&hash));
                let _ = fs::remove_file(self.thumb_path(&hash));
            }
        }
        Ok(())
    }

    /// Aplica los límites de cantidad y de espacio a lo no fijado.
    pub fn prune(&mut self, max_items: usize, max_bytes: u64) -> Result<()> {
        self.delete_where(
            "id IN (SELECT id FROM (
                 SELECT id, row_number() OVER w AS n, sum(size) OVER w AS total
                 FROM entries WHERE pinned = 0 WINDOW w AS (ORDER BY used DESC)
             ) WHERE n > ?1 OR total > ?2)",
            params![max_items as i64, max_bytes as i64],
        )
    }

    pub fn count(&self) -> Result<u64> {
        Ok(self.db.query_row("SELECT count(*) FROM entries", [], |r| r.get::<_, i64>(0))? as u64)
    }
}

/// Descodifica con límites, para que una imagen maliciosa no agote la memoria.
pub fn decode(bytes: &[u8]) -> Result<image::DynamicImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    limits.max_alloc = Some(400 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?)
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut f = fs::OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(path)?;
    f.write_all(bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: Key = [7; 32];

    struct Temp(PathBuf);
    impl Temp {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("clip-rs-test-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            Self(p)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn text(s: &str) -> Clip {
        Clip::Text { text: s.into(), html: None }
    }

    fn png(w: u32, h: u32) -> Clip {
        let mut bytes = Vec::new();
        let img = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, 7, 255]));
        img.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        Clip::Image { mime: "image/png".into(), bytes }
    }

    fn previews(s: &Store) -> Vec<String> {
        s.list().unwrap().into_iter().map(|e| e.preview).collect()
    }

    #[test]
    fn repetir_no_duplica_y_sube_arriba() {
        let t = Temp::new("dedup");
        let mut s = Store::open(&t.0, &KEY).unwrap();
        for x in ["a", "b", "a"] {
            s.add(&text(x), None, false).unwrap();
        }
        assert_eq!(previews(&s), ["a", "b"]);
    }

    #[test]
    fn la_poda_respeta_lo_fijado() {
        let t = Temp::new("prune");
        let mut s = Store::open(&t.0, &KEY).unwrap();
        let first = s.add(&text("fijada"), None, false).unwrap();
        s.set_pinned(first, true).unwrap();
        for i in 0..5 {
            s.add(&text(&format!("t{i}")), None, false).unwrap();
        }
        s.prune(2, u64::MAX >> 1).unwrap();
        assert_eq!(previews(&s), ["fijada", "t4", "t3"]);
        s.clear().unwrap();
        assert_eq!(previews(&s), ["fijada"]);
    }

    #[test]
    fn imagen_va_a_disco_con_miniatura_y_se_borra() {
        use std::os::unix::fs::PermissionsExt;
        let t = Temp::new("image");
        let mut s = Store::open(&t.0, &KEY).unwrap();
        let clip = png(1200, 700);
        let id = s.add(&clip, Some("shot-rs"), false).unwrap();
        let e = s.list().unwrap().remove(0);
        assert_eq!((e.width, e.height, e.source.as_deref()), (1200, 700, Some("shot-rs")));
        assert_eq!(s.get(id).unwrap(), Some(clip));
        let thumb = decode(&s.thumb(&e.hash).unwrap()).unwrap();
        assert!(thumb.width() <= THUMB.0 && thumb.height() <= THUMB.1);
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&s.blob_path(&e.hash)), 0o600);
        assert_eq!(mode(&t.0.join("history.db")), 0o600);
        assert_eq!(mode(&t.0), 0o700);
        s.delete(id).unwrap();
        assert!(!s.blob_path(&e.hash).exists() && !s.thumb_path(&e.hash).exists());
    }

    #[test]
    fn la_poda_por_espacio_borra_lo_mas_viejo() {
        let t = Temp::new("bytes");
        let mut s = Store::open(&t.0, &KEY).unwrap();
        for x in ["aaaa", "bbbb", "cccc"] {
            s.add(&text(x), None, false).unwrap();
        }
        s.prune(100, 8).unwrap();
        assert_eq!(previews(&s), ["cccc", "bbbb"]);
    }

    #[test]
    fn una_imagen_corrupta_da_error_y_no_deja_fila() {
        let t = Temp::new("corrupt");
        let mut s = Store::open(&t.0, &KEY).unwrap();
        let bad = Clip::Image { mime: "image/png".into(), bytes: b"no soy un png".to_vec() };
        assert!(s.add(&bad, None, false).is_err());
        assert_eq!(s.count().unwrap(), 0);
    }

    fn on_disk(dir: &Path) -> Vec<u8> {
        let mut out = Vec::new();
        for e in fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() { out.extend(on_disk(&e.path())) } else { out.extend(fs::read(e.path()).unwrap()) }
        }
        out
    }

    fn contains(hay: &[u8], needle: &str) -> bool {
        hay.windows(needle.len()).any(|w| w == needle.as_bytes())
    }

    #[test]
    fn en_disco_no_queda_nada_legible() {
        let t = Temp::new("crypt");
        let mut s = Store::open(&t.0, &KEY).unwrap();
        let clip = Clip::Text { text: "hunter2-secreta".into(), html: Some("<b>hunter2-secreta</b>".into()) };
        let id = s.add(&clip, Some("org.keepassxc.KeePassXC"), true).unwrap();
        s.add(&png(40, 40), None, false).unwrap();
        let disk = on_disk(&t.0);
        for x in ["hunter2", "keepassxc", "IHDR", &clip.hash()] {
            assert!(!contains(&disk, x), "{x} se lee en el disco");
        }
        assert_eq!(s.get(id).unwrap(), Some(clip));
        assert!(s.list().unwrap()[1].secret);
        drop(s);
        assert!(Store::open(&t.0, &[8; 32]).is_err());
    }

    #[test]
    fn el_historial_de_la_0_1_se_cifra_sin_perderse() {
        let t = Temp::new("upgrade");
        for d in ["blobs", "thumbs"] {
            fs::create_dir_all(t.0.join(d)).unwrap();
        }
        let Clip::Image { bytes, .. } = png(30, 20) else { unreachable!() };
        fs::write(t.0.join("blobs/viejo"), &bytes).unwrap();
        fs::write(t.0.join("thumbs/viejo"), &bytes).unwrap();
        let db = Connection::open(t.0.join("history.db")).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE entries (id INTEGER PRIMARY KEY, hash TEXT NOT NULL UNIQUE, kind TEXT NOT NULL,
                 text TEXT NOT NULL DEFAULT '', html TEXT, mime TEXT, width INTEGER NOT NULL DEFAULT 0,
                 height INTEGER NOT NULL DEFAULT 0, size INTEGER NOT NULL, source TEXT,
                 pinned INTEGER NOT NULL DEFAULT 0, used INTEGER NOT NULL);
             CREATE INDEX entries_used ON entries (pinned, used);
             INSERT INTO entries VALUES (1, 'x', 'text', 'texto-antiguo', NULL, NULL, 0, 0, 13, 'app', 1, 1);
             INSERT INTO entries VALUES (2, 'viejo', 'image', '', NULL, 'image/png', 30, 20, 9, NULL, 0, 2);",
        )
        .unwrap();
        drop(db);
        let s = Store::open(&t.0, &KEY).unwrap();
        let l = s.list().unwrap();
        assert_eq!((l.len(), l[0].preview.as_str(), l[0].pinned), (2, "texto-antiguo", true));
        assert_eq!(s.get(l[1].id).unwrap(), Some(png(30, 20)));
        let disk = on_disk(&t.0);
        assert!(!contains(&disk, "texto-antiguo") && !contains(&disk, "IHDR"));
    }
}
