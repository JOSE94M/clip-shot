/// Hace que malloc devuelva al sistema lo grande (fotos sin reducir) en cuanto
/// se suelta, y que los hilos compartan reservas. Solo vale al arrancar: con
/// otros hilos en marcha no hace nada.
pub fn save_memory() {
    let threads = std::fs::read_dir("/proc/self/task").map_or(0, |tasks| tasks.count());
    if threads != 1 {
        return;
    }
    // SAFETY: `mallopt` solo exige que ningún otro hilo use malloc a la vez, y
    // este es el único del proceso.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 256 << 10);
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}
