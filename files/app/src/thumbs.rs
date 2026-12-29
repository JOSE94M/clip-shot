//! Miniaturas: se hacen en otros hilos, solo las que se ven, al tamaño justo.
//! En disco usan la caché común de Freedesktop, así que valen las que ya haya
//! hecho otro programa, y al revés. Las de PDF y vídeo las hacen `pdftoppm` y
//! `ffmpeg`, si están; sin ellos queda el icono.

use crate::{Waker, confine, folder::Kind};
use anyhow::{Context as _, Result, bail, ensure};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage, RgbaImage, imageops::FilterType, metadata::Orientation};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{BufReader, BufWriter},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};
use ui_kit::egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};

/// Tope de lo guardado en memoria que no está a la vista.
const MEMORY: usize = 24 << 20;
/// Carpetas de la caché común y lado mayor de lo que guardan.
const SIZES: [(&str, u32); 4] = [("normal", 128), ("large", 256), ("x-large", 512), ("xx-large", 1024)];
/// Las que se crean si no hay ninguna que sirva: la primera que llegue al hueco.
const MADE: [(&str, u32); 2] = [SIZES[1], SIZES[2]];
/// Uno por núcleo de verdad, que suelen ser la mitad, sin acaparar el equipo.
const WORKERS: std::ops::RangeInclusive<usize> = 4..=8;
/// Con la red caída se quedan esperando: que sobren para los discos.
const REMOTE: usize = 2;
/// Las que hace otro programa, que gasta mucha más memoria.
const OUTSIDE: usize = 4;
/// Lo que se tarda como mucho en recogerlas en cada fotograma.
const COLLECT: Duration = Duration::from_millis(2);
/// Las que pasen de aquí se decodifican de una en una, para no llenar la memoria.
const BIG: u64 = 12_000_000;
const HUGE: u64 = 100_000_000;
/// Lo que se le lee como mucho a otro programa.
const MOST: u64 = 48 << 20;
static ONE_BIG: Mutex<()> = Mutex::new(());

#[derive(Clone, PartialEq)]
struct Job {
    path: PathBuf,
    modified: i64,
    size: [u32; 2],
    remote: bool,
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    running: HashSet<PathBuf>,
    remote: usize,
    outside: usize,
}

impl Job {
    fn outside(&self) -> bool {
        is(&self.path, Kind::Pdf) || is(&self.path, Kind::Video)
    }
}

impl Queue {
    fn next(&mut self) -> Option<Job> {
        let i = self.jobs.iter().rposition(|j| (!j.remote || self.remote < REMOTE) && (!j.outside() || self.outside < OUTSIDE))?;
        let job = self.jobs.remove(i);
        self.remote += usize::from(job.remote);
        self.outside += usize::from(job.outside());
        self.running.insert(job.path.clone());
        Some(job)
    }
}

struct Thumb {
    /// `None` si no hay forma de tenerla.
    texture: Option<TextureHandle>,
    /// Sin transparencia: no hace falta pintar nada debajo.
    opaque: bool,
    size: [u32; 2],
    modified: i64,
    last_used: u64,
}

pub struct Thumbs {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    done: Receiver<(Job, Option<ColorImage>)>,
    ready: HashMap<PathBuf, Thumb>,
    wanted: Vec<Job>,
    frame: u64,
}

impl Thumbs {
    pub fn new(cache: PathBuf, waker: Waker) -> Self {
        let queue = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let (tx, done) = channel();
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        for _ in 0..(cores / 2).clamp(*WORKERS.start(), *WORKERS.end()) {
            let (queue, tx, cache, waker) = (queue.clone(), tx.clone(), cache.clone(), waker.clone());
            std::thread::spawn(move || {
                loop {
                    let job = {
                        let mut q = queue.0.lock().unwrap();
                        loop {
                            match q.next() {
                                Some(job) => break job,
                                None => q = queue.1.wait(q).unwrap(),
                            }
                        }
                    };
                    let image = make(&job, &cache).ok();
                    let mut q = queue.0.lock().unwrap();
                    q.remote -= usize::from(job.remote);
                    q.outside -= usize::from(job.outside());
                    drop(q);
                    if tx.send((job, image)).is_err() {
                        return;
                    }
                    waker.wake();
                }
            });
        }
        Self { queue, done, ready: HashMap::new(), wanted: Vec::new(), frame: 0 }
    }

    /// Recoge lo terminado. Devuelve si puede quedar más por recoger.
    pub fn begin(&mut self, ctx: &Context) -> bool {
        self.frame += 1;
        self.wanted.clear();
        // Subirlas todas a la vez alargaría este fotograma.
        let start = Instant::now();
        while start.elapsed() < COLLECT {
            let Ok((job, image)) = self.done.try_recv() else { return false };
            self.queue.0.lock().unwrap().running.remove(&job.path);
            let opaque = image.as_ref().is_some_and(|i| i.pixels().iter().all(|p| p.is_opaque()));
            let texture = image.map(|i| ctx.load_texture("miniatura", i, TextureOptions::LINEAR));
            let thumb = Thumb { texture, opaque, size: job.size, modified: job.modified, last_used: self.frame };
            self.ready.insert(job.path, thumb);
        }
        true
    }

    /// La miniatura, si está. Si falta, es de otro tamaño o el archivo ha
    /// cambiado, queda pedida.
    pub fn get(&mut self, path: &Path, modified: i64, size: [u32; 2], remote: bool) -> Option<(&TextureHandle, bool)> {
        let ready = self.ready.get_mut(path);
        if ready.as_ref().is_none_or(|t| t.modified != modified || (t.texture.is_some() && t.size != size)) {
            self.wanted.push(Job { path: path.to_path_buf(), modified, size, remote });
        }
        let thumb = ready?;
        thumb.last_used = self.frame;
        Some((thumb.texture.as_ref()?, thumb.opaque))
    }

    #[cfg(test)]
    pub fn has(&self, path: &Path) -> bool {
        self.ready.get(path).is_some_and(|t| t.texture.is_some())
    }

    /// Cambia la cola por lo que se ve ahora. Devuelve si queda algo por hacer.
    pub fn end(&mut self) -> bool {
        let mut q = self.queue.0.lock().unwrap();
        let running = &q.running;
        self.wanted.retain(|j| !running.contains(&j.path));
        self.wanted.reverse();
        q.jobs.clear();
        q.jobs.append(&mut self.wanted);
        let (waiting, busy) = (!q.jobs.is_empty(), !q.jobs.is_empty() || !q.running.is_empty());
        drop(q);
        if waiting {
            self.queue.1.notify_all();
        }
        self.evict();
        busy
    }

    fn evict(&mut self) {
        let mut hidden: Vec<_> = self
            .ready
            .iter()
            .filter(|(_, t)| t.last_used < self.frame && t.texture.is_some())
            .map(|(p, t)| (t.last_used, (t.size[0] * t.size[1] * 4) as usize, p))
            .collect();
        let mut total: usize = hidden.iter().map(|(_, b, _)| b).sum();
        if total <= MEMORY {
            return;
        }
        hidden.sort();
        let mut old = Vec::new();
        for (_, bytes, path) in hidden {
            old.push(path.clone());
            total -= bytes;
            if total <= MEMORY * 3 / 4 {
                break;
            }
        }
        old.iter().for_each(|path| drop(self.ready.remove(path)));
    }
}

fn make(job: &Job, cache: &Path) -> Result<ColorImage> {
    let [w, h] = job.size;
    let uri = uri(&job.path);
    let name = format!("{:x}.png", md5::compute(&uri));
    let made = MADE.into_iter().find(|(_, side)| *side >= w.max(h)).unwrap_or(MADE[1]);
    let stored = SIZES
        .iter()
        // Una más pequeña que el hueco se vería borrosa, salvo que no pueda haber otra mejor.
        .filter(|(_, side)| *side >= w.max(h).min(made.1))
        .find_map(|(dir, _)| read_stored(&cache.join(dir).join(&name), job.modified));
    let small = match stored {
        Some(image) => image,
        None => {
            let (image, whole) = decode(&job.path, [made.1; 2])?;
            // Lo que ya es pequeño no gana nada guardándose otra vez.
            if !whole && !job.path.starts_with(cache) {
                let _ = store(&cache.join(made.0), &name, &uri, job.modified, &image);
            }
            image
        }
    };
    // De una página se ve el principio, que es donde está el título.
    let top = (small.width() as u64 * h as u64).div_ceil(w as u64) as u32;
    let small = if is(&job.path, Kind::Pdf) && top < small.height() { small.crop_imm(0, 0, small.width(), top) } else { small };
    Ok(cover(small, w, h))
}

fn is(path: &Path, kind: Kind) -> bool {
    path.file_name().is_some_and(|n| Kind::of(&n.to_string_lossy()) == kind)
}

/// La imagen a `w`×`h`, recortando por el centro lo que sobre.
fn cover(image: DynamicImage, w: u32, h: u32) -> ColorImage {
    let k = (image.width() as f64 / w as f64).min(image.height() as f64 / h as f64);
    if k <= 1.0 {
        return color_image(image.resize_to_fill(w, h, FilterType::Triangle));
    }
    let size = [w as usize, h as usize];
    if !image.color().has_alpha() {
        let image = image.into_rgb8();
        return ColorImage::from_rgb(size, &average::<3>(image.as_raw(), image.width() as usize, k, size));
    }
    // Con el color ya multiplicado por su opacidad, lo invisible no cuenta.
    let mut image = image.into_rgba8();
    image.pixels_mut().for_each(|p| p.0 = Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]).to_array());
    ColorImage::from_rgba_premultiplied(size, &average::<4>(image.as_raw(), image.width() as usize, k, size))
}

/// Cada píxel es la media de los `k`×`k` que tapa, contando los bordes en
/// proporción. Sale como el filtro de `image`, en la cuarta parte de tiempo.
fn average<const N: usize>(pixels: &[u8], width: usize, k: f64, [w, h]: [usize; 2]) -> Vec<u8> {
    let height = pixels.len() / N / width;
    // Para cada píxel de salida, el primero que tapa y el peso de cada uno, que suman 256.
    let spans = |from: usize, to: usize| -> Vec<(usize, Vec<u32>)> {
        let start = (from as f64 - to as f64 * k).max(0.0) / 2.0;
        let span = |i| {
            let (a, b) = (start + i as f64 * k, (start + (i + 1) as f64 * k).min(from as f64));
            let first = (a as usize).min(from - 1);
            let last = (b.ceil() as usize).clamp(first + 1, from);
            let part = |p: usize| ((p as f64 + 1.0).min(b) - (p as f64).max(a)).max(0.0) / k * 256.0;
            let mut weights: Vec<u32> = (first..last).map(|p| part(p).round() as u32).collect();
            let (sum, middle) = (weights.iter().sum::<u32>(), weights.len() / 2);
            weights[middle] = (weights[middle] + 256).saturating_sub(sum);
            (first, weights)
        };
        (0..to).map(span).collect()
    };
    let (columns, lines) = (spans(width, w), spans(height, h));
    let mut out = Vec::with_capacity(w * h * N);
    let mut row = vec![0u32; width * N];
    for (y, weights) in &lines {
        row.fill(0);
        for (line, k) in pixels[y * width * N..].chunks_exact(width * N).zip(weights) {
            row.iter_mut().zip(line).for_each(|(sum, v)| *sum += *v as u32 * k);
        }
        for (x, weights) in &columns {
            let mut sum = [1 << 15; N];
            for (pixel, k) in row[x * N..].as_chunks::<N>().0.iter().zip(weights) {
                (0..N).for_each(|c| sum[c] += pixel[c] * k);
            }
            out.extend(sum.map(|v| (v >> 16).min(255) as u8));
        }
    }
    out
}

/// La imagen entera, tan grande como quepa en `max` píxeles sin agrandarla.
pub fn fit(path: &Path, max: [u32; 2]) -> Result<ColorImage> {
    Ok(color_image(decode(path, max)?.0))
}

/// Un icono de `side`×`side`.
pub fn icon(path: &Path, side: u32) -> Result<ColorImage> {
    Ok(cover(decode(path, [1024, 1024])?.0, side, side))
}

fn color_image(image: DynamicImage) -> ColorImage {
    let size = [image.width() as usize, image.height() as usize];
    if image.color().has_alpha() {
        ColorImage::from_rgba_unmultiplied(size, image.into_rgba8().as_raw())
    } else {
        ColorImage::from_rgb(size, image.into_rgb8().as_raw())
    }
}

/// La URI con la que GLib nombra un archivo: de ella sale el nombre en la caché.
pub fn uri(path: &Path) -> String {
    use std::fmt::Write;
    let mut out = String::from("file://");
    for b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || b"!$&'()*+,-./:=@_~".contains(b) {
            out.push(*b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn read_stored(path: &Path, modified: i64) -> Option<DynamicImage> {
    let mut decoder = png::Decoder::new(BufReader::new(File::open(path).ok()?));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    // Si el original ha cambiado, esta miniatura ya no vale.
    let made_for = reader.info().uncompressed_latin1_text.iter().find(|t| t.keyword == "Thumb::MTime")?;
    if made_for.text.split('.').next()?.parse() != Ok(modified) {
        return None;
    }
    let mut pixels = vec![0; reader.output_buffer_size().filter(|n| *n <= 8 << 20)?];
    let info = reader.next_frame(&mut pixels).ok()?;
    pixels.truncate(info.buffer_size());
    match info.color_type {
        png::ColorType::Rgb => RgbImage::from_raw(info.width, info.height, pixels).map(DynamicImage::from),
        png::ColorType::Rgba => RgbaImage::from_raw(info.width, info.height, pixels).map(DynamicImage::from),
        png::ColorType::Grayscale => image::GrayImage::from_raw(info.width, info.height, pixels).map(DynamicImage::from),
        _ => None,
    }
}

fn store(dir: &Path, name: &str, uri: &str, modified: i64, image: &DynamicImage) -> Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    // A un nombre temporal: otro programa no debe leer una a medias.
    let partial = dir.join(format!("{name}.{}.tmp", std::process::id()));
    let write = || -> Result<()> {
        let file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&partial)?;
        let mut encoder = png::Encoder::new(BufWriter::new(file), image.width(), image.height());
        encoder.set_color(if image.color().has_alpha() { png::ColorType::Rgba } else { png::ColorType::Rgb });
        encoder.set_compression(png::Compression::Fast);
        encoder.add_text_chunk("Thumb::URI".into(), uri.into())?;
        encoder.add_text_chunk("Thumb::MTime".into(), modified.to_string())?;
        let mut writer = encoder.write_header()?;
        writer.write_image_data(image.as_bytes())?;
        writer.finish()?;
        Ok(fs::rename(&partial, dir.join(name))?)
    };
    write().inspect_err(|_| drop(fs::remove_file(&partial)))
}

/// La imagen, girada como toca y reducida para que quepa en `max`. Devuelve
/// también si cabía entera, sin reducir.
fn decode(path: &Path, max: [u32; 2]) -> Result<(DynamicImage, bool)> {
    if is(path, Kind::Pdf) {
        return Ok((page(path, max)?, false));
    }
    if is(path, Kind::Video) {
        return Ok((moment(path, max)?, false));
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !matches!(&*ext, "jpg" | "jpeg" | "png" | "webp") {
        bail!("solo se ve si otro programa ha hecho su miniatura");
    }
    // Girada, lo que limita el ancho pasa a limitar el alto.
    let side = max[0].max(max[1]);
    let jpeg = ext.starts_with('j').then(|| read_jpeg(path, side));
    let (image, orientation, full) = match jpeg {
        Some(Ok(read)) => read,
        // Lo que no entienda el lector rápido (o un PNG llamado .jpg).
        _ => {
            let mut decoder = ImageReader::open(path)?.with_guessed_format()?.into_decoder()?;
            let (w, h) = decoder.dimensions();
            let pixels = w as u64 * h as u64;
            ensure!(pixels <= HUGE, "imagen demasiado grande");
            let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
            let _turn = (pixels > BIG).then(|| ONE_BIG.lock().unwrap_or_else(|e| e.into_inner()));
            (DynamicImage::from_decoder(decoder)?, orientation, [w, h])
        }
    };
    let mut image = image;
    image.apply_orientation(orientation);
    let whole = full[0].max(full[1]) <= max[0].min(max[1]);
    if image.width() > max[0] || image.height() > max[1] {
        image = image.thumbnail(max[0], max[1]);
    }
    // Lo que se guarda y se pinta es de 8 bits por canal.
    let image = if image.color().has_alpha() { image.into_rgba8().into() } else { image.into_rgb8().into() };
    Ok((image, whole))
}

/// La primera página de un PDF.
fn page(path: &Path, max: [u32; 2]) -> Result<DynamicImage> {
    let file = path.to_str().context("nombre raro")?;
    let [w, h] = max.map(|v| v.to_string());
    // Tan grande como quepa: primero a lo alto, y si se sale, a lo ancho.
    for size in [["-scale-to-x", "-1", "-scale-to-y", &h], ["-scale-to-x", &w, "-scale-to-y", "-1"]] {
        let args = [&["-f", "1", "-l", "1", "-singlefile", "-png"][..], &size, &[file]].concat();
        let image = read_png(&confine::read_only("pdftoppm", &args, path, MOST)?)?;
        if image.width() <= max[0] + 1 {
            return Ok(image);
        }
    }
    bail!("no cabe")
}

/// Un fotograma de un vídeo, pasado el principio, que suele ser negro.
fn moment(path: &Path, max: [u32; 2]) -> Result<DynamicImage> {
    let file = format!("file:{}", path.to_str().context("nombre raro")?);
    let ask = ["-v", "error", "-protocol_whitelist", "file", "-show_entries", "format=duration", "-of", "csv=p=0", &file];
    let length = confine::read_only("ffprobe", &ask, path, 100).ok();
    let length = length.and_then(|out| String::from_utf8(out).ok()?.trim().parse::<f64>().ok()).unwrap_or(0.0);
    let scale = format!("scale=w={}:h={}:force_original_aspect_ratio=decrease:force_divisible_by=2,format=rgb24", max[0], max[1]);
    // Sin saber lo que dura, o si ahí no hay nada, el primero.
    for at in [length / 10.0, 0.0] {
        let at = format!("{at:.2}");
        let open = ["-v", "error", "-nostdin", "-threads", "1", "-protocol_whitelist", "file", "-skip_frame", "nokey", "-noaccurate_seek"];
        let save = ["-map", "0:V:0", "-frames:v", "1", "-filter_threads", "1", "-vf", &scale, "-threads", "1", "-c:v", "png", "-f", "image2pipe", "pipe:1"];
        let args = [&open[..], &["-ss", &at, "-i", &file], &save].concat();
        if let Ok(out) = confine::read_only("ffmpeg", &args, path, MOST) {
            return read_png(&out);
        }
    }
    bail!("no se ha podido sacar una imagen")
}

/// Lo que ha hecho otro programa, que tampoco tiene por qué ser lo pedido.
fn read_png(data: &[u8]) -> Result<DynamicImage> {
    let decoder = image::codecs::png::PngDecoder::new(std::io::Cursor::new(data))?;
    let (w, h) = decoder.dimensions();
    ensure!(w as u64 * h as u64 <= BIG * 2, "imagen demasiado grande");
    Ok(DynamicImage::from_decoder(decoder)?.into_rgb8().into())
}

fn read_jpeg(path: &Path, side: u32) -> Result<(DynamicImage, Orientation, [u32; 2])> {
    let mut decoder = jpeg_decoder::Decoder::new(BufReader::new(File::open(path)?));
    decoder.read_info()?;
    let info = decoder.info().context("sin cabecera")?;
    ensure!(info.width as u64 * info.height as u64 <= HUGE, "imagen demasiado grande");
    let side = side.min(u16::MAX as u32) as u16;
    let (w, h) = decoder.scale(side, side)?;
    let orientation = decoder.exif_data().and_then(Orientation::from_exif_chunk).unwrap_or(Orientation::NoTransforms);
    let pixels = decoder.decode()?;
    let (w, h) = (w as u32, h as u32);
    let image = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => RgbImage::from_raw(w, h, pixels).map(DynamicImage::from),
        jpeg_decoder::PixelFormat::L8 => image::GrayImage::from_raw(w, h, pixels).map(DynamicImage::from),
        _ => None,
    };
    Ok((image.context("formato poco común")?, orientation, [info.width as u32, info.height as u32]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_nombre_en_la_cache_es_el_de_glib() {
        // Comparado con `GLib.filename_to_uri`.
        let path = Path::new("/a/!\"#$%&'()*+,-.09:;<=>?@AZ[\\]^_`az{|}~ ñ");
        assert_eq!(
            uri(path),
            "file:///a/!%22%23$%25&'()*+,-.09:%3B%3C=%3E%3F@AZ%5B%5C%5D%5E_%60az%7B%7C%7D~%20%C3%B1"
        );
    }

    #[test]
    fn los_programas_de_fuera_no_ocupan_todos_los_hilos() {
        let job = |name: String| Job { path: name.into(), modified: 0, size: [9, 9], remote: false };
        let jobs = (0..6).map(|n| job(format!("{n}.jpg"))).chain((0..6).map(|n| job(format!("{n}.pdf")))).collect();
        let mut queue = Queue { jobs, ..Queue::default() };
        let next: Vec<_> = (0..8).map(|_| queue.next().unwrap().outside()).collect();
        assert_eq!(next, [true, true, true, true, false, false, false, false]);
    }

    #[test]
    fn hace_la_miniatura_y_la_guarda_para_todos() {
        let dir = crate::test_dir("miniaturas");
        let cache = dir.join("cache");
        for (name, stored) in [("a.jpg", 1), ("b.png", 2)] {
            let path = dir.join(name);
            RgbImage::from_pixel(1600, 900, image::Rgb([200, 40, 40])).save(&path).unwrap();
            let job = Job { path: path.clone(), modified: 7, size: [160, 100], remote: false };
            // La segunda vez sale de la caché: el original ya no está.
            for _ in 0..2 {
                let image = make(&job, &cache).unwrap();
                assert_eq!(image.resolution(), [160, 100]);
                let [r, g, _, a] = image.pixels()[8000].to_array();
                assert!(r > 190 && g < 50 && a == 255, "{r} {g} {a}");
                let _ = fs::remove_file(&path);
            }
            assert_eq!(fs::read_dir(cache.join("large")).unwrap().count(), stored);
            // Hecha para otra fecha, no vale.
            assert!(make(&Job { modified: 8, ..job }, &cache).is_err());
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hace_las_de_pdf_y_video() {
        let dir = crate::test_dir("otras");
        let cache = dir.join("cache");
        // Mitad de arriba roja y de abajo azul, a lo alto.
        let page = "%!PS\n<</PageSize [300 600]>> setpagedevice 0 0 1 setrgbcolor 0 0 300 300 rectfill 1 0 0 setrgbcolor 0 300 300 300 rectfill showpage\n";
        fs::write(dir.join("a.ps"), page).unwrap();
        let run = |program: &str, args: &[&str]| {
            assert!(std::process::Command::new(program).args(args).current_dir(&dir).status().unwrap().success(), "{program}");
        };
        run("ps2pdf", &["a.ps", "a.pdf"]);
        fs::rename(dir.join("a.pdf"), dir.join("-ñ 100%.pdf")).unwrap();
        // El primer segundo es negro; el vídeo dura veinte, y otro lleva el giro de un móvil.
        let red = "color=black:s=640x360:d=1[a];color=red:s=640x360:d=19[b];[a][b]concat";
        run("ffmpeg", &["-v", "error", "-f", "lavfi", "-i", red, "-pix_fmt", "yuv420p", "-g", "10", "v.mp4"]);
        run("ffmpeg", &["-v", "error", "-display_rotation", "90", "-i", "v.mp4", "-c", "copy", "girado.mp4"]);
        for name in ["-ñ 100%.pdf", "v.mp4", "girado.mp4"] {
            let path = dir.join(name);
            let job = Job { path: path.clone(), modified: 7, size: [140, 92], remote: false };
            for _ in 0..2 {
                let image = make(&job, &cache).unwrap();
                assert_eq!(image.resolution(), [140, 92]);
                assert!(image.pixels().iter().all(|p| p.r() > 200 && p.g() < 60 && p.b() < 60), "{name}: {:?}", image.pixels()[0]);
                let _ = fs::rename(&path, dir.join("fuera"));
            }
            fs::rename(dir.join("fuera"), &path).unwrap();
        }
        assert_eq!(fs::read_dir(cache.join("large")).unwrap().count(), 3);
        assert_eq!(fit(&dir.join("-ñ 100%.pdf"), [1000, 800]).unwrap().resolution(), [400, 800]);
        assert_eq!(fit(&dir.join("-ñ 100%.pdf"), [200, 800]).unwrap().resolution(), [200, 400]);
        assert_eq!(fit(&dir.join("girado.mp4"), [900, 640]).unwrap().resolution(), [360, 640]);
        // Lo que no es lo que dice ser, ni rompe ni deja nada.
        for name in ["malo.pdf", "malo.mkv"] {
            fs::write(dir.join(name), "#EXTM3U\nhttp://127.0.0.1/x").unwrap();
            assert!(make(&Job { path: dir.join(name), modified: 1, size: [140, 92], remote: false }, &cache).is_err());
        }
        assert_eq!(fs::read_dir(cache.join("large")).unwrap().count(), 3);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn la_red_no_ocupa_todos_los_hilos() {
        let job = |name: &str, remote| Job { path: name.into(), modified: 0, size: [1, 1], remote };
        let jobs = vec![job("disco", false), job("red1", true), job("red2", true), job("red3", true)];
        let mut q = Queue { jobs, ..Default::default() };
        let mut next = || q.next().map(|j| j.path.to_string_lossy().into_owned());
        assert_eq!([next(), next(), next(), next()], [Some("red3".into()), Some("red2".into()), Some("disco".into()), None]);
        q.remote -= 1;
        assert_eq!(q.next().unwrap().path, Path::new("red1"));
    }

    #[test]
    fn lo_pequeno_no_se_guarda_y_lo_roto_no_rompe() {
        let dir = crate::test_dir("pequenas");
        let cache = dir.join("cache");
        let mut image = RgbaImage::from_pixel(64, 64, image::Rgba([10, 20, 30, 0]));
        image.put_pixel(0, 0, image::Rgba([10, 20, 30, 255]));
        image.save(dir.join("icono.png")).unwrap();
        let made = make(&Job { path: dir.join("icono.png"), modified: 1, size: [64, 64], remote: false }, &cache).unwrap();
        assert_eq!((made.pixels()[0].a(), made.pixels()[2000].a()), (255, 0));
        assert!(!cache.exists());
        fs::write(dir.join("rota.jpg"), b"no es una foto").unwrap();
        assert!(make(&Job { path: dir.join("rota.jpg"), modified: 1, size: [16, 10], remote: false }, &cache).is_err());
        assert_eq!(fit(&dir.join("icono.png"), [500, 300]).unwrap().resolution(), [64, 64]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reducir_es_la_media_de_lo_que_se_tapa() {
        // De 3 a 2: cada píxel tapa uno entero y la mitad del de en medio.
        let line = RgbImage::from_fn(3, 3, |x, _| image::Rgb([[0, 90, 240][x as usize]; 3]));
        let out = cover(line.into(), 2, 2);
        assert_eq!(out.pixels().iter().map(|p| p.r()).collect::<Vec<_>>(), [30, 190, 30, 190]);
        // Se recorta por el centro, sin deformar.
        let mut wide = RgbImage::from_pixel(400, 100, image::Rgb([255, 0, 0]));
        (150..250).for_each(|x| (0..100).for_each(|y| wide.put_pixel(x, y, image::Rgb([0, 0, 255]))));
        assert!(cover(wide.into(), 50, 50).pixels().iter().all(|p| p.to_array() == [0, 0, 255, 255]));
        // Lo transparente no tiñe los bordes, y lo pequeño se agranda.
        let mut edge = RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 0, 0]));
        (0..4).for_each(|y| (0..2).for_each(|x| edge.put_pixel(x, y, image::Rgba([200, 0, 0, 255]))));
        assert!(cover(edge.clone().into(), 1, 1).pixels()[0].to_array()[1] == 0);
        assert_eq!(cover(edge.into(), 9, 7).resolution(), [9, 7]);
    }
}
