//! Pruebas opcionales con carpetas y montajes aislados.
//! cargo test -p files-ops --test isolated -- --ignored
use files_ops::{Event, Operation, Task, Trash};
use std::{fs, process::Command};

fn sandbox() -> Command {
    let mut cmd = Command::new("bwrap");
    cmd.env_clear().env("PATH", "/usr/bin:/bin").args([
        "--unshare-user",
        "--unshare-pid",
        "--ro-bind",
        "/usr",
        "/usr",
        "--ro-bind",
        "/etc",
        "/etc",
        "--symlink",
        "usr/lib",
        "/lib",
        "--symlink",
        "usr/lib64",
        "/lib64",
        "--symlink",
        "usr/bin",
        "/bin",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
    ]);
    cmd
}

#[test]
#[ignore = "Requiere bwrap, GIO y espacios de nombres de usuario"]
fn restaura_la_ficha_creada_por_gio() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let home = dir.path();
    let data = home.join("data");
    let file = home.join("ejemplo #1.txt");
    fs::write(&file, "contenido").unwrap();
    let status = sandbox()
        .env("HOME", home)
        .env("XDG_DATA_HOME", &data)
        .env("XDG_RUNTIME_DIR", home)
        .env("GIO_USE_VFS", "local")
        .arg("--bind")
        .arg(home)
        .arg(home)
        .arg("--chdir")
        .arg(home)
        .args(["gio", "trash"])
        .arg(&file)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(!file.exists());
    let trash = data.join("Trash");
    let info = fs::read_dir(trash.join("info"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let task = Task::start(Trash::new(trash), vec![Operation::Restore(info.clone())]).unwrap();
    for event in &task.events {
        match event {
            Event::Error { error: e, .. } => panic!("Error al restaurar: {e}"),
            Event::Finished { cancelled } => {
                assert!(!cancelled);
                break;
            }
            _ => (),
        }
    }
    assert_eq!(fs::read(file).unwrap(), b"contenido");
    assert!(!info.exists());
}

#[test]
#[ignore = "Requiere bwrap y espacios de nombres de usuario"]
fn volumen_limitado() {
    use std::{env, os::unix::fs::MetadataExt};
    if env::var_os("FILES_OPS_VOLUMEN_AISLADO").is_none() {
        let status = sandbox()
            .env("FILES_OPS_VOLUMEN_AISLADO", "1")
            .args(["--size", "1048576", "--tmpfs", "/tmp/volumen", "--ro-bind"])
            .arg(env::current_exe().unwrap())
            .args([
                "/prueba",
                "--chdir",
                "/tmp",
                "/prueba",
                "--ignored",
                "--exact",
                "volumen_limitado",
            ])
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let volume = tempfile::tempdir_in("/tmp/volumen").unwrap();
    assert_ne!(
        fs::metadata(dir.path()).unwrap().dev(),
        fs::metadata(volume.path()).unwrap().dev()
    );
    let from = dir.path().join("origen");
    let to = volume.path().join("destino");
    let trash = Trash::new(dir.path().join("Trash")).with_volume(volume.path());
    let run = |op| {
        let task = Task::start(trash.clone(), vec![op]).unwrap();
        let mut token = None;
        for event in &task.events {
            match event {
                Event::Completed { undo, .. } => token = undo,
                Event::Progress { .. } => (),
                Event::Error { error: e, .. } => return Err(e),
                Event::Finished { cancelled: false } => return Ok(token),
                other => panic!("Evento inesperado {other:?}"),
            }
        }
        panic!("Falta el evento final")
    };
    let transfer = || Operation::Move {
        from: from.clone(),
        to: to.clone(),
    };
    let bytes = vec![3; 2_000_000];
    fs::write(&from, &bytes).unwrap();
    let failure = run(transfer()).unwrap_err();
    assert_eq!(
        failure.raw_os_error(),
        Some(rustix::io::Errno::NOSPC.raw_os_error())
    );
    assert_eq!(fs::read(&from).unwrap(), bytes);
    assert_eq!(fs::read_dir(volume.path()).unwrap().count(), 0);

    fs::write(&from, "cabe").unwrap();
    let undo = run(transfer()).unwrap().unwrap();
    assert_eq!(fs::read(&to).unwrap(), b"cabe");
    assert!(!from.exists());
    run(Operation::Undo(undo)).unwrap();
    assert_eq!(fs::read(&from).unwrap(), b"cabe");
    assert!(!to.exists());
    fs::write(&to, "en otro disco").unwrap();
    let undo = run(Operation::Trash(to.clone())).unwrap().unwrap();
    assert!(!to.exists());
    run(Operation::Undo(undo)).unwrap();
    assert_eq!(fs::read(&to).unwrap(), b"en otro disco");
}

#[test]
#[ignore = "Requiere bwrap y espacios de nombres de usuario"]
fn borrar_rechaza_un_montaje_anidado_antes_de_eliminar_nada() {
    use std::{env, path::PathBuf};
    let Ok(root) = env::var("FILES_OPS_MONTAJE_DE_PRUEBA") else {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let tree = temp.path().join("arbol");
        let status = sandbox()
            .env("FILES_OPS_MONTAJE_DE_PRUEBA", &tree)
            .arg("--dir")
            .arg(&tree)
            .arg("--tmpfs")
            .arg(tree.join("disco"))
            .arg("--ro-bind")
            .arg(env::current_exe().unwrap())
            .args([
                "/prueba",
                "--chdir",
                "/tmp",
                "/prueba",
                "--ignored",
                "--exact",
                "borrar_rechaza_un_montaje_anidado_antes_de_eliminar_nada",
            ])
            .status()
            .unwrap();
        assert!(status.success());
        return;
    };
    let tree = PathBuf::from(root);
    assert!(tree.starts_with("/tmp") && tree.ends_with("arbol"));
    let nested = tree.join("disco");
    use std::os::unix::fs::MetadataExt;
    assert_ne!(
        tree.metadata().unwrap().dev(),
        nested.metadata().unwrap().dev()
    );
    fs::write(tree.join("antes"), b"dentro").unwrap();
    fs::write(nested.join("dato"), b"fuera").unwrap();
    let task = Task::start(
        Trash::new(tree.join("papelera")),
        vec![Operation::Delete(tree.clone())],
    )
    .unwrap();
    assert!(
        matches!(task.events.recv().unwrap(), Event::Error {path, error, ..}
        if path == nested && error.kind() == std::io::ErrorKind::CrossesDevices)
    );
    assert_eq!(fs::read(tree.join("antes")).unwrap(), b"dentro");
    assert_eq!(fs::read(nested.join("dato")).unwrap(), b"fuera");
}
