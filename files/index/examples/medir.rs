//! Medición de solo lectura. No se imprimen rutas, nombres ni consultas.

use files_index::{Index, Options};
use std::{
    env, hint::black_box, path::Path, process::ExitCode, sync::atomic::AtomicBool, time::Instant,
};

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let Some(root) = args.next().filter(|_| args.len() > 0) else {
        eprintln!("Uso: cargo run --release --example medir -- <carpeta> <texto> [<texto> ...]");
        return ExitCode::FAILURE;
    };
    let options = Options::default();
    let start = Instant::now();
    let index = Index::build(Path::new(&root), &options, &AtomicBool::new(false)).unwrap();
    let elapsed = start.elapsed();
    let (count, bytes) = index.stats();
    println!(
        "{count} nombres en {:.1} ms, índice de {:.2} MB ({bytes} bytes)",
        elapsed.as_secs_f64() * 1e3,
        bytes as f64 / 1e6
    );
    for (i, query) in args.enumerate() {
        let query = query.to_string_lossy();
        let mut total = 0;
        let mut times = [0.0; 15];
        for ms in &mut times {
            let start = Instant::now();
            let found = black_box(index.find(&query, 200));
            *ms = start.elapsed().as_secs_f64() * 1e3;
            total = found.total;
        }
        times.sort_by(f64::total_cmp);
        println!(
            "Consulta {} · {total} resultados, mediana {:.2} ms, peor {:.2} ms",
            i + 1,
            times[7],
            times[14]
        );
    }
    ExitCode::SUCCESS
}
