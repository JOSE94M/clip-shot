use files_ops::{Event, Operation, Task, Trash};
use std::{
    env, fs, io,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn wait(path: &Path) {
    let start = Instant::now();
    while !path.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "Se agotó el tiempo de espera"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

// Cada hijo usa su propio motor y comunica el resultado al padre mediante
// archivos exclusivos en el directorio temporal de la prueba.
fn contender(dir: &Path, name: &str, create: bool) {
    let to = dir.join("destino");
    let operation = if create {
        Operation::CreateDir(to)
    } else {
        Operation::Rename {
            from: dir.join(name),
            to,
        }
    };
    fs::write(dir.join(format!("{name}.listo")), []).unwrap();
    wait(&dir.join("salida"));
    let task = Task::start(Trash::new(dir.join("papelera")), vec![operation]).unwrap();
    let result = match task.events.recv_timeout(Duration::from_secs(60)).unwrap() {
        Event::Error { error: e, .. } if e.kind() == io::ErrorKind::AlreadyExists => "ocupado",
        Event::Completed { .. } => "creado",
        other => panic!("Evento inesperado {other:?}"),
    };
    fs::write(dir.join(format!("{name}.resultado")), result).unwrap();
}

#[test]
fn dos_procesos_un_destino() {
    if let Some(dir) = env::var_os("FILES_OPS_TEMPORAL_PRUEBA") {
        contender(
            Path::new(&dir),
            &env::var("FILES_OPS_NOMBRE").unwrap(),
            env::var("FILES_OPS_CREAR").unwrap() == "1",
        );
        return;
    }
    for create in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let names = ["uno", "dos"];
        let children = names.map(|name| {
            fs::write(dir.join(name), name).unwrap();
            Command::new(env::current_exe().unwrap())
                .args(["--exact", "dos_procesos_un_destino"])
                .env("FILES_OPS_TEMPORAL_PRUEBA", dir)
                .env("FILES_OPS_NOMBRE", name)
                .env("FILES_OPS_CREAR", if create { "1" } else { "0" })
                .spawn()
                .unwrap()
        });
        for name in names {
            wait(&dir.join(format!("{name}.listo")));
        }
        fs::write(dir.join("salida"), []).unwrap();
        for mut child in children {
            assert!(child.wait().unwrap().success());
        }
        let mut results =
            names.map(|n| fs::read_to_string(dir.join(format!("{n}.resultado"))).unwrap());
        results.sort();
        assert_eq!(results, ["creado", "ocupado"]);
        if create {
            assert!(dir.join("destino").is_dir());
        } else {
            let winner = fs::read_to_string(dir.join("destino")).unwrap();
            for name in names {
                if name == winner {
                    assert!(!dir.join(name).exists());
                } else {
                    assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), name);
                }
            }
        }
    }
}
