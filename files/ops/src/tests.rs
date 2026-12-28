use super::*;
use std::ffi::OsStr;
use std::os::unix::{
    ffi::OsStrExt,
    fs::{MetadataExt, PermissionsExt, symlink},
};
use std::time::Duration;
use tempfile::{TempDir, tempdir};

/// Solo para detectar cuelgues: una copia espera al disco, que puede ir lento.
const PATIENCE: Duration = Duration::from_secs(60);

struct Case {
    dir: TempDir,
    src: PathBuf,
    dst: PathBuf,
}

impl Case {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let src = dir.path().join("origen");
        let dst = dir.path().join("destino");
        Self { dir, src, dst }
    }

    fn trash(&self) -> Trash {
        Trash::new(self.dir.path().join("papelera"))
    }

    fn copy(&self) -> Operation {
        Operation::Copy {
            from: self.src.clone(),
            to: self.dst.clone(),
        }
    }

    fn run(&self, op: Operation) -> io::Result<Option<Undo>> {
        finish(Task::start(self.trash(), vec![op]).unwrap())
    }

    fn transfer(
        &self,
        moving: bool,
        fault: impl FnOnce() -> io::Result<()> + Send + 'static,
    ) -> Task {
        let op = if moving {
            Operation::Move {
                from: self.src.clone(),
                to: self.dst.clone(),
            }
        } else {
            self.copy()
        };
        Task::spawn(self.trash(), vec![op], move |worker| {
            worker.after_step = Some(Box::new(fault));
            worker.cross_device = moving;
        })
        .unwrap()
    }
}

fn finish(task: Task) -> io::Result<Option<Undo>> {
    let mut undo = None;
    let mut error = None;
    loop {
        match task.events.recv_timeout(PATIENCE).unwrap() {
            Event::Completed { undo: token, .. } => undo = token,
            Event::Error { error: e, .. } => error = Some(e),
            Event::Finished { cancelled } => {
                assert!(!cancelled);
                if let Some(e) = error {
                    return Err(e);
                }
                return Ok(undo);
            }
            Event::Progress { .. } => (),
            _ => panic!("Evento inesperado"),
        }
    }
}

#[test]
fn no_copia_dentro_de_si_misma_ni_mediante_un_enlace() {
    let mut c = Case::new();
    fs::create_dir(&c.src).unwrap();
    let alias = c.dir.path().join("alias");
    symlink(&c.src, &alias).unwrap();
    for parent in [&c.src, &alias] {
        c.dst = parent.join("copia");
        assert!(c.run(c.copy()).is_err());
    }
    assert_eq!(fs::read_dir(&c.src).unwrap().count(), 0);
}

#[test]
fn conserva_bucles_y_enlaces_rotos_sin_seguirlos() {
    let c = Case::new();
    fs::create_dir(&c.src).unwrap();
    symlink(".", c.src.join("bucle")).unwrap();
    symlink("ausente", c.src.join("roto")).unwrap();
    c.run(c.copy()).unwrap();
    assert_eq!(fs::read_link(c.dst.join("bucle")).unwrap(), Path::new("."));
    assert_eq!(
        fs::read_link(c.dst.join("roto")).unwrap(),
        Path::new("ausente")
    );
}

#[test]
fn nombres_no_utf8_en_copia_papelera_y_restauracion() {
    let mut c = Case::new();
    c.src = c.dir.path().join(OsStr::from_bytes(b"foto \xff%\n"));
    fs::write(&c.src, b"foto").unwrap();
    c.run(c.copy()).unwrap();
    assert_eq!(fs::read(&c.dst).unwrap(), b"foto");
    let undo = c.run(Operation::Trash(c.src.clone())).unwrap().unwrap();
    assert!(!c.src.exists());
    let info = fs::read_dir(c.dir.path().join("papelera/info"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let content = fs::read_to_string(info).unwrap();
    assert!(content.contains("foto%20%FF%25%0A\nDeletionDate="));
    c.run(Operation::Undo(undo)).unwrap();
    assert_eq!(fs::read(&c.src).unwrap(), b"foto");
}

#[test]
fn sin_permiso_no_publica_la_copia() {
    let c = Case::new();
    fs::write(&c.src, b"privado").unwrap();
    fs::set_permissions(&c.src, fs::Permissions::from_mode(0o000)).unwrap();
    let result = if fs::File::open(&c.src).is_err() {
        c.run(c.copy())
    } else {
        finish(c.transfer(false, || Err(io::ErrorKind::PermissionDenied.into())))
    };
    assert_eq!(
        result.err().unwrap().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(!c.dst.exists());
    fs::set_permissions(&c.src, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(fs::read(c.src).unwrap(), b"privado");
}

#[test]
fn disco_lleno_o_usb_desconectado_en_plena_transferencia() {
    for code in [rustix::io::Errno::NOSPC, rustix::io::Errno::IO] {
        for moving in [false, true] {
            let c = Case::new();
            let original = vec![5; 2_000_000];
            fs::write(&c.src, &original).unwrap();
            let err = finish(c.transfer(moving, move || Err(code.into())))
                .err()
                .unwrap();
            assert_eq!(err.raw_os_error(), Some(code.raw_os_error()));
            assert_eq!(fs::read(&c.src).unwrap(), original);
            assert!(!c.dst.exists());
            assert_eq!(fs::read_dir(c.dir.path()).unwrap().count(), 1);
        }
    }
}

#[test]
fn si_cambia_el_origen_a_mitad_no_se_publica_ni_se_borra() {
    for moving in [false, true] {
        let c = Case::new();
        fs::write(&c.src, vec![1; 2_000_000]).unwrap();
        let path = c.src.clone();
        let task = c.transfer(moving, move || fs::write(path, vec![2; 2_000_000]));
        assert!(finish(task).is_err());
        assert_eq!(fs::read(&c.src).unwrap(), vec![2; 2_000_000]);
        assert!(!c.dst.exists());
    }
}

fn next(task: &Task) -> Event {
    task.events.recv_timeout(PATIENCE).unwrap()
}

fn conflict(task: &Task, decision: Decision) {
    assert!(matches!(next(task), Event::Conflict { .. }));
    assert!(task.resolve(decision, true));
}

#[test]
fn crear_y_renombrar_no_pisan_ni_enlaces_rotos() {
    let c = Case::new();
    let create = || Operation::CreateDir(c.src.clone());
    c.run(create()).unwrap();
    assert_eq!(
        c.run(create()).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    symlink("nada", &c.dst).unwrap();
    let rename = || Operation::Rename {
        from: c.src.clone(),
        to: c.dst.clone(),
    };
    assert_eq!(
        c.run(rename()).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert!(c.src.is_dir());
    assert!(c.dst.is_symlink());
    fs::remove_file(&c.dst).unwrap();
    let undo = c.run(rename()).unwrap().unwrap();
    c.run(Operation::Undo(undo)).unwrap();
    assert!(c.src.is_dir());
    assert!(!c.dst.exists());
}

#[test]
fn conserva_permisos_fechas_y_enlaces_duros() {
    let c = Case::new();
    fs::create_dir(&c.src).unwrap();
    let path = c.src.join("uno");
    fs::write(&path, "algo").unwrap();
    fs::hard_link(&path, c.src.join("dos")).unwrap();
    let past = std::time::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
    for entry in [&path, &c.src] {
        let handle = fs::File::open(entry).unwrap();
        handle
            .set_permissions(fs::Permissions::from_mode(0o750))
            .unwrap();
        handle
            .set_times(fs::FileTimes::new().set_modified(past).set_accessed(past))
            .unwrap();
    }
    c.run(c.copy()).unwrap();
    for entry in [c.dst.clone(), c.dst.join("uno")] {
        let m = fs::metadata(entry).unwrap();
        assert_eq!(m.mode() & 0o777, 0o750);
        assert_eq!(m.modified().unwrap(), past);
        assert_ne!(m.ino(), fs::metadata(&path).unwrap().ino());
    }
    let one = fs::metadata(c.dst.join("uno")).unwrap();
    assert_eq!(one.accessed().unwrap(), past);
    assert_eq!(one.ino(), fs::metadata(c.dst.join("dos")).unwrap().ino());
}

#[test]
fn mover_directo_y_entre_discos_con_deshacer() {
    for cross in [false, true] {
        let c = Case::new();
        fs::create_dir(&c.src).unwrap();
        fs::write(c.src.join("a"), b"original").unwrap();
        symlink("a", c.src.join("enlace")).unwrap();
        fs::hard_link(c.src.join("a"), c.src.join("b")).unwrap();
        let ino = fs::metadata(&c.src).unwrap().ino();
        let op = Operation::Move {
            from: c.src.clone(),
            to: c.dst.clone(),
        };
        let run =
            |op| finish(Task::spawn(c.trash(), vec![op], |w| w.cross_device = cross).unwrap());
        let undo = run(op).unwrap().unwrap();
        assert!(!c.src.exists());
        assert_eq!(fs::metadata(&c.dst).unwrap().ino() == ino, !cross);
        assert_eq!(fs::read(c.dst.join("enlace")).unwrap(), b"original");
        run(Operation::Undo(undo)).unwrap();
        assert!(!c.dst.exists());
        assert_eq!(fs::read(c.src.join("b")).unwrap(), b"original");
    }
}

#[test]
fn solo_la_copia_exige_descendientes_sin_cambios_al_deshacer() {
    for n in 0..4 {
        let c = Case::new();
        fs::create_dir(&c.src).unwrap();
        fs::write(c.src.join("a"), b"antes").unwrap();
        let op = match n {
            0 => c.copy(),
            1 => Operation::Move {
                from: c.src.clone(),
                to: c.dst.clone(),
            },
            2 => Operation::Rename {
                from: c.src.clone(),
                to: c.dst.clone(),
            },
            _ => Operation::Trash(c.src.clone()),
        };
        let undo = c.run(op).unwrap().unwrap();
        let path = undo.0.path.join("a");
        let mtime = fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(5));
        fs::write(&path, b"nuevo").unwrap();
        fs::File::open(&path).unwrap().set_modified(mtime).unwrap();
        let result = c.run(Operation::Undo(undo));
        if n == 0 {
            assert!(result.is_err());
            assert_eq!(fs::read(&path).unwrap(), b"nuevo");
        } else {
            result.unwrap();
            assert_eq!(fs::read(c.src.join("a")).unwrap(), b"nuevo");
        }
    }
}

#[test]
fn conflicto_sustituye_solo_con_permiso_y_deshace_ambas_partes() {
    for moving in [false, true] {
        let c = Case::new();
        fs::write(&c.src, b"nuevo").unwrap();
        fs::write(&c.dst, b"previo").unwrap();
        let op = if moving {
            Operation::Move {
                from: c.src.clone(),
                to: c.dst.clone(),
            }
        } else {
            c.copy()
        };
        let task = Task::start(c.trash(), vec![op]).unwrap();
        conflict(&task, Decision::Replace);
        let undo = finish(task).unwrap().unwrap();
        assert_eq!(fs::read(&c.dst).unwrap(), b"nuevo");
        assert_eq!(
            fs::read(c.dir.path().join("papelera/files/destino")).unwrap(),
            b"previo"
        );
        c.run(Operation::Undo(undo)).unwrap();
        assert_eq!(fs::read(&c.src).unwrap(), b"nuevo");
        assert_eq!(fs::read(&c.dst).unwrap(), b"previo");
    }
}

#[test]
fn si_cambia_el_destino_mientras_se_pregunta_no_se_sustituye() {
    let c = Case::new();
    fs::write(&c.src, b"nuevo").unwrap();
    fs::write(&c.dst, b"previo").unwrap();
    let task = Task::start(c.trash(), vec![c.copy()]).unwrap();
    assert!(matches!(next(&task), Event::Conflict { .. }));
    fs::write(&c.dst, b"modificado").unwrap();
    assert!(task.resolve(Decision::Replace, false));
    assert!(finish(task).is_err());
    assert_eq!(fs::read(c.dst).unwrap(), b"modificado");
}

#[test]
fn conflicto_aplica_a_todos_omitir_y_conservar_ambos() {
    for choice in [Decision::Skip, Decision::KeepBoth] {
        let c = Case::new();
        fs::write(&c.src, "nuevo").unwrap();
        fs::write(&c.dst, "previo").unwrap();
        let task = Task::start(c.trash(), vec![c.copy(), c.copy()]).unwrap();
        conflict(&task, choice);
        let mut count = 0;
        loop {
            match next(&task) {
                Event::Progress { .. } => (),
                Event::Skipped(_) if choice == Decision::Skip => count += 1,
                Event::Completed { .. } if choice == Decision::KeepBoth => count += 1,
                Event::Finished { cancelled: false } => break,
                other => panic!("Evento inesperado {other:?}"),
            }
        }
        assert_eq!(count, 2);
        assert_eq!(fs::read(c.dst).unwrap(), b"previo");
        for name in ["destino (2)", "destino (3)"] {
            assert_eq!(
                c.dir.path().join(name).exists(),
                choice == Decision::KeepBoth
            );
        }
    }
}

#[test]
fn pausa_reanuda_o_cancela_sin_bloquear_otra_tarea() {
    use std::sync::mpsc::channel;
    for cancel in [true, false] {
        let c = Case::new();
        fs::write(&c.src, vec![1; 2_000_000]).unwrap();
        let (ready, wait) = channel();
        let (release, go) = channel();
        let task = c.transfer(false, move || {
            ready.send(()).unwrap();
            go.recv_timeout(PATIENCE).unwrap();
            Ok(())
        });
        wait.recv_timeout(PATIENCE).unwrap();
        task.pause();
        release.send(()).unwrap();
        assert!(matches!(
            next(&task),
            Event::Progress {
                phase: Phase::Prepare,
                ..
            }
        ));
        assert!(matches!(
            next(&task),
            Event::Progress {
                phase: Phase::Copy,
                bytes: 0,
                ..
            }
        ));
        assert!(
            matches!(next(&task), Event::Progress { phase: Phase::Copy, bytes, .. } if bytes > 0)
        );
        c.run(Operation::CreateDir(c.dir.path().join("independiente")))
            .unwrap();
        assert!(!task.is_finished());
        assert!(!c.dst.exists());
        if cancel {
            task.cancel();
            assert!(matches!(next(&task), Event::Finished { cancelled: true }));
            assert!(!c.dst.exists());
        } else {
            task.resume();
            finish(task).unwrap();
            assert_eq!(fs::read(c.dst).unwrap(), vec![1; 2_000_000]);
        }
        assert!(c.src.exists());
    }
}

#[test]
fn cancela_incluso_si_espera_respuesta_a_un_conflicto() {
    let c = Case::new();
    fs::write(&c.src, "nuevo").unwrap();
    fs::write(&c.dst, "previo").unwrap();
    let task = Task::start(c.trash(), vec![c.copy()]).unwrap();
    assert!(matches!(next(&task), Event::Conflict { .. }));
    task.cancel();
    assert!(matches!(next(&task), Event::Finished { cancelled: true }));
    assert_eq!(fs::read(c.dst).unwrap(), b"previo");
}

#[test]
fn papelera_de_volumen_compartida_o_privada_y_restauracion_externa() {
    let uid = rustix::process::geteuid().as_raw();
    for shared in [true, false] {
        let c = Case::new();
        let volume = c.dir.path().join("volumen");
        let common = volume.join(".Trash");
        fs::create_dir_all(&common).unwrap();
        fs::set_permissions(
            &common,
            fs::Permissions::from_mode(if shared { 0o1777 } else { 0o777 }),
        )
        .unwrap();
        let path = volume.join("dato 1");
        fs::write(&path, "abc").unwrap();
        let trash = c.trash().with_volume(&volume);
        finish(Task::start(trash.clone(), vec![Operation::Trash(path.clone())]).unwrap()).unwrap();
        let root = if shared {
            common.join(uid.to_string())
        } else {
            volume.join(format!(".Trash-{uid}"))
        };
        let info = root.join("info/dato 1.trashinfo");
        assert!(
            fs::read_to_string(&info)
                .unwrap()
                .starts_with("[Trash Info]\nPath=dato%201\nDeletionDate=")
        );
        assert_eq!(fs::read(root.join("files/dato 1")).unwrap(), b"abc");
        let restore =
            || finish(Task::start(trash.clone(), vec![Operation::Restore(info.clone())]).unwrap());
        fs::write(
            &info,
            "[Trash Info]\nPath=%2e%2e/fuera\nDeletionDate=2026-01-01T10:00:00\n",
        )
        .unwrap();
        assert!(restore().is_err());
        assert!(!c.dir.path().join("fuera").exists());
        fs::write(
            &info,
            "[Trash Info]\nPath=dato%201\nDeletionDate=2026-01-01T10:00:00\n",
        )
        .unwrap();
        fs::write(&path, "ocupado").unwrap();
        assert!(restore().is_err());
        assert_eq!(fs::read(&path).unwrap(), b"ocupado");
        fs::remove_file(&path).unwrap();
        restore().unwrap();
        assert_eq!(fs::read(path).unwrap(), b"abc");
        assert!(!info.exists());
    }
}

#[test]
fn papelera_abierta_al_grupo_o_en_un_disco_sin_permisos() {
    // Pop!_OS deja la personal en 775 si la crea un programa con su umask, y
    // en NTFS todo sale en 777. Es del usuario: sirve, y no se le cambia nada.
    let uid = rustix::process::geteuid().as_raw();
    for (external, mode) in [(false, 0o775), (true, 0o777)] {
        let c = Case::new();
        let volume = c.dir.path().join("volumen");
        fs::create_dir(&volume).unwrap();
        let (trash, root, path) = if external {
            let root = volume.join(format!(".Trash-{uid}"));
            (c.trash().with_volume(&volume), root, volume.join("dato"))
        } else {
            (c.trash(), c.dir.path().join("papelera"), c.src.clone())
        };
        let dirs = [root.clone(), root.join("info"), root.join("files")];
        for dir in &dirs {
            fs::create_dir(dir).unwrap();
            fs::set_permissions(dir, fs::Permissions::from_mode(mode)).unwrap();
        }
        let run = |op| finish(Task::start(trash.clone(), vec![op]).unwrap()).unwrap();
        for by_card in [false, true] {
            fs::write(&path, "abc").unwrap();
            let undo = run(Operation::Trash(path.clone())).unwrap();
            assert!(!path.exists());
            let mut info = root.join("info").join(path.file_name().unwrap());
            info.as_mut_os_string().push(".trashinfo");
            run(if by_card {
                Operation::Restore(info)
            } else {
                Operation::Undo(undo)
            });
            assert_eq!(fs::read(&path).unwrap(), b"abc");
        }
        for dir in &dirs {
            assert_eq!(fs::metadata(dir).unwrap().mode() & 0o777, mode);
        }
    }
}

#[test]
fn la_papelera_no_puede_ser_un_enlace() {
    let c = Case::new();
    let other = c.dir.path().join("otra");
    fs::create_dir(&other).unwrap();
    symlink(&other, c.dir.path().join("papelera")).unwrap();
    fs::write(&c.src, "abc").unwrap();
    assert!(c.run(Operation::Trash(c.src.clone())).is_err());
    assert_eq!(fs::read(&c.src).unwrap(), b"abc");
    assert_eq!(fs::read_dir(other).unwrap().count(), 0);
}

#[test]
fn movimiento_entre_dos_puntos_de_montaje_si_estan_disponibles() {
    let mut c = Case::new();
    let other = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    c.dst = other.path().join("destino");
    fs::write(&c.src, b"traslado").unwrap();
    match rename(&c.src, &c.dst) {
        Ok(()) => {
            eprintln!("El entorno de pruebas comparte un único montaje");
            return;
        }
        Err(e) => assert_eq!(e.kind(), io::ErrorKind::CrossesDevices),
    }
    eprintln!("El sistema devolvió EXDEV al intentar el renombrado directo");
    let undo = c
        .run(Operation::Move {
            from: c.src.clone(),
            to: c.dst.clone(),
        })
        .unwrap()
        .unwrap();
    assert_eq!(fs::read(&c.dst).unwrap(), b"traslado");
    assert!(!c.src.exists());
    c.run(Operation::Undo(undo)).unwrap();
    assert_eq!(fs::read(&c.src).unwrap(), b"traslado");
    assert!(!c.dst.exists());
}

#[test]
fn una_copia_corrupta_del_mismo_tamano_no_autoriza_borrar_el_original() {
    use std::os::unix::fs::FileExt;
    let c = Case::new();
    let data = vec![3; 1_000_000];
    fs::write(&c.src, &data).unwrap();
    let parent = c.dir.path().to_owned();
    let task = c.transfer(true, move || {
        let temp = fs::read_dir(parent)?
            .find_map(|e| {
                let item = e.ok()?;
                item.file_name()
                    .as_bytes()
                    .starts_with(b".clip-shot-")
                    .then(|| item.path())
            })
            .unwrap();
        let file = fs::OpenOptions::new()
            .write(true)
            .open(temp.join("datos"))?;
        file.write_all_at(b"x", 0)
    });
    let err = finish(task).unwrap_err();
    assert!(err.to_string().contains("no coincide"));
    assert_eq!(fs::read(&c.src).unwrap(), data);
    assert!(!c.dst.exists());
}

#[test]
fn si_falla_la_copia_no_se_envia_el_anterior_a_la_papelera() {
    let c = Case::new();
    fs::write(&c.src, "nuevo").unwrap();
    fs::write(&c.dst, "anterior").unwrap();
    let task = c.transfer(false, || Err(rustix::io::Errno::NOSPC.into()));
    conflict(&task, Decision::Replace);
    assert!(finish(task).is_err());
    assert_eq!(fs::read(&c.src).unwrap(), b"nuevo");
    assert_eq!(fs::read(&c.dst).unwrap(), b"anterior");
    assert!(!c.dir.path().join("papelera").exists());
}

#[test]
fn si_aparece_un_destino_durante_la_copia_no_se_pisa() {
    let c = Case::new();
    fs::write(&c.src, "copia").unwrap();
    let dst = c.dst.clone();
    let task = c.transfer(true, move || fs::write(dst, "otro"));
    assert_eq!(
        finish(task).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&c.src).unwrap(), b"copia");
    assert_eq!(fs::read(&c.dst).unwrap(), b"otro");
}

#[test]
fn la_papelera_no_sigue_enlaces_y_no_pisa_fichas_huerfanas() {
    let c = Case::new();
    let root = c.dir.path().join("papelera");
    let other = c.dir.path().join("otra");
    fs::create_dir(&other).unwrap();
    symlink(&other, &root).unwrap();
    fs::write(&c.src, b"origen").unwrap();
    let send = || c.run(Operation::Trash(c.src.clone()));
    assert!(send().is_err());
    assert!(c.src.exists());
    assert_eq!(fs::read_dir(other).unwrap().count(), 0);
    fs::remove_file(&root).unwrap();
    fs::create_dir_all(root.join("info")).unwrap();
    fs::create_dir_all(root.join("files")).unwrap();
    for dir in [root.clone(), root.join("info"), root.join("files")] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let orphan = root.join("info/origen.trashinfo");
    let old = root.join("files/origen.1");
    fs::write(&orphan, "ficha").unwrap();
    fs::write(&old, "otro").unwrap();
    let undo = send().unwrap().unwrap();
    assert_eq!(fs::read(root.join("files/origen.2")).unwrap(), b"origen");
    assert_eq!(fs::read(orphan).unwrap(), b"ficha");
    assert_eq!(fs::read(old).unwrap(), b"otro");
    c.run(Operation::Undo(undo)).unwrap();
    assert_eq!(fs::read(c.src).unwrap(), b"origen");
}

#[test]
fn conservar_ambos_permite_duplicar_en_la_misma_carpeta() {
    let c = Case::new();
    fs::write(&c.src, b"original").unwrap();
    let op = Operation::Copy {
        from: c.src.clone(),
        to: c.src.clone(),
    };
    let task = Task::start(c.trash(), vec![op]).unwrap();
    conflict(&task, Decision::KeepBoth);
    let undo = finish(task).unwrap().unwrap();
    let copy = c.dir.path().join("origen (2)");
    assert_eq!(fs::read(&copy).unwrap(), b"original");
    c.run(Operation::Undo(undo)).unwrap();
    assert!(!copy.exists());
    assert_eq!(fs::read(c.src).unwrap(), b"original");
}

#[test]
#[ignore = "Medición de copia en release"]
fn medir_copia_pequenos() {
    let c = Case::new();
    fs::create_dir(&c.src).unwrap();
    for i in 0..3000 {
        fs::write(c.src.join(i.to_string()), [42; 4096]).unwrap();
    }
    let start = std::time::Instant::now();
    c.run(c.copy()).unwrap();
    eprintln!("3000 archivos de 4 KiB en {:?}", start.elapsed());
    assert_eq!(fs::read_dir(&c.dst).unwrap().count(), 3000);
    assert_eq!(fs::read(c.dst.join("2999")).unwrap(), [42; 4096]);
}

#[test]
fn las_operaciones_locales_no_abren_las_subcarpetas() {
    for n in 0..3 {
        let c = Case::new();
        let hidden = c.src.join("cerrada");
        fs::create_dir_all(&hidden).unwrap();
        fs::set_permissions(&hidden, fs::Permissions::from_mode(0o000)).unwrap();
        let op = match n {
            0 => Operation::Rename {
                from: c.src.clone(),
                to: c.dst.clone(),
            },
            1 => Operation::Move {
                from: c.src.clone(),
                to: c.dst.clone(),
            },
            _ => Operation::Trash(c.src.clone()),
        };
        let undo = c.run(op).unwrap().unwrap();
        let root = undo.0.path.clone();
        fs::write(root.join("posterior"), "cambio").unwrap();
        c.run(Operation::Undo(undo.clone())).unwrap();
        fs::set_permissions(&hidden, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(fs::read(c.src.join("posterior")).unwrap(), b"cambio");
        fs::create_dir(&root).unwrap();
        assert!(c.run(Operation::Undo(undo)).is_err());
    }
}

#[test]
fn no_desplaza_un_objeto_distinto_al_deshacer() {
    let c = Case::new();
    fs::write(&c.src, "primero").unwrap();
    let undo = c
        .run(Operation::Rename {
            from: c.src.clone(),
            to: c.dst.clone(),
        })
        .unwrap()
        .unwrap();
    fs::remove_file(&c.dst).unwrap();
    fs::write(&c.dst, "segundo").unwrap();
    assert!(c.run(Operation::Undo(undo)).is_err());
    assert_eq!(fs::read(c.dst).unwrap(), b"segundo");
    assert!(!c.src.exists());
}

#[test]
fn conflictos_con_carpetas_fechadas_y_extensiones_compuestas() {
    for (name, expected, dir) in [
        ("Viaje 12.05.2024", "Viaje 12.05.2024 (2)", true),
        ("mi.copia.tar.gz", "mi.copia (2).tar.gz", false),
        ("datos.TAR.XZ", "datos (2).TAR.XZ", false),
        ("copia.tar.zst", "copia (2).tar.zst", false),
        ("informe.final.pdf", "informe.final (2).pdf", false),
        (".perfil", ".perfil (2)", false),
    ] {
        let mut c = Case::new();
        c.dst = c.dir.path().join(name);
        if dir {
            fs::create_dir(&c.src).unwrap();
        } else {
            fs::write(&c.src, "dato").unwrap();
        }
        fs::write(&c.dst, "anterior").unwrap();
        let task = Task::start(c.trash(), vec![c.copy()]).unwrap();
        conflict(&task, Decision::KeepBoth);
        finish(task).unwrap();
        assert!(c.dir.path().join(expected).exists(), "{expected}");
        assert_eq!(fs::read(&c.dst).unwrap(), b"anterior");
    }
}

#[test]
fn progreso_por_elemento_y_fase_incluida_la_comprobacion() {
    let c = Case::new();
    fs::create_dir(&c.src).unwrap();
    fs::write(c.src.join("a"), [1; 40]).unwrap();
    fs::write(c.src.join("b"), [2; 300_000]).unwrap();
    symlink("a", c.src.join("enlace")).unwrap();
    let ops = vec![
        c.copy(),
        Operation::Move {
            from: c.src.clone(),
            to: c.dir.path().join("otro"),
        },
    ];
    let task = Task::spawn(c.trash(), ops, |w| w.cross_device = true).unwrap();
    let mut phases = Vec::new();
    let mut ends = Vec::new();
    loop {
        match next(&task) {
            Event::Progress {
                phase,
                bytes,
                total_bytes,
                index,
                total,
                ..
            } => {
                assert_eq!(total, 2);
                if phase != Phase::Prepare {
                    assert_eq!(total_bytes, 300040);
                }
                assert!(bytes <= total_bytes);
                if phases.last() != Some(&(index, phase)) {
                    assert_eq!(bytes, 0);
                    phases.push((index, phase));
                }
                if bytes == 300040 {
                    ends.push((index, phase));
                }
            }
            Event::Completed { .. } => (),
            Event::Finished { cancelled: false } => break,
            e => panic!("{e:?}"),
        }
    }
    use Phase::*;
    assert_eq!(
        phases,
        [
            (1, Prepare),
            (1, Copy),
            (2, Prepare),
            (2, Copy),
            (2, Verify)
        ]
    );
    assert_eq!(ends, [(1, Copy), (2, Copy), (2, Verify)]);
}

#[test]
fn error_con_ruta_e_indice_incluso_en_un_descendiente() {
    let c = Case::new();
    fs::create_dir(&c.src).unwrap();
    let bad = c.src.join("tuberia");
    rustix::fs::mknodat(
        CWD,
        &bad,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::RUSR,
        0,
    )
    .unwrap();
    let task = Task::start(
        c.trash(),
        vec![Operation::CreateDir(c.dir.path().join("bien")), c.copy()],
    )
    .unwrap();
    loop {
        match next(&task) {
            Event::Error { path, index, .. } => {
                assert_eq!(index, 2);
                assert_eq!(path, bad);
                break;
            }
            Event::Progress { .. } | Event::Completed { .. } => (),
            e => panic!("{e:?}"),
        }
    }
}

#[test]
fn borrar_no_sigue_enlaces_y_no_ofrece_deshacer() {
    let c = Case::new();
    fs::create_dir_all(c.src.join("sub")).unwrap();
    fs::write(c.src.join("sub/dato"), "borrar").unwrap();
    fs::create_dir(&c.dst).unwrap();
    fs::write(c.dst.join("fuera"), "conservar").unwrap();
    symlink(&c.dst, c.src.join("enlace")).unwrap();
    symlink(".", c.src.join("bucle")).unwrap();
    symlink(&c.dst, c.dir.path().join("alias")).unwrap();
    let link = c.dir.path().join("alias");
    assert!(c.run(Operation::Delete(link.join("fuera"))).is_err());
    assert!(c.run(Operation::Delete(link)).unwrap().is_none());
    assert!(c.run(Operation::Delete(c.src.clone())).unwrap().is_none());
    assert!(!c.src.exists());
    assert_eq!(fs::read(c.dst.join("fuera")).unwrap(), b"conservar");
    assert!(!c.dir.path().join("papelera").exists());
}

#[test]
fn cancelar_borrado_detiene_la_siguiente_entrada() {
    use std::sync::mpsc::channel;
    let c = Case::new();
    fs::create_dir(&c.src).unwrap();
    for i in 0..5 {
        fs::write(c.src.join(i.to_string()), []).unwrap();
    }
    let (ready, wait) = channel();
    let (release, go) = channel();
    let task = Task::spawn(c.trash(), vec![Operation::Delete(c.src.clone())], |w| {
        w.after_step = Some(Box::new(move || {
            ready.send(()).unwrap();
            go.recv_timeout(PATIENCE).unwrap();
            Ok(())
        }));
    })
    .unwrap();
    wait.recv_timeout(PATIENCE).unwrap();
    task.cancel();
    release.send(()).unwrap();
    assert!(matches!(next(&task), Event::Finished { cancelled: true }));
    assert_eq!(fs::read_dir(c.src).unwrap().count(), 4);
}

#[test]
fn fallo_de_escritura_indica_destino_sin_nombre_temporal() {
    let c = Case::new();
    fs::create_dir(&c.src).unwrap();
    fs::write(c.src.join("dato"), b"dato").unwrap();
    let task = c.transfer(false, || Err(rustix::io::Errno::NOSPC.into()));
    loop {
        match next(&task) {
            Event::Progress { .. } => (),
            Event::Error { path, index, error } => {
                assert_eq!(path, c.dst.join("dato"));
                assert_eq!(index, 1);
                assert_eq!(error.kind(), io::ErrorKind::StorageFull);
                break;
            }
            e => panic!("{e:?}"),
        }
    }
}

#[test]
fn un_volcado_por_elemento_antes_de_publicar_y_retirar() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let c = Case::new();
    fs::create_dir(&c.src).unwrap();
    for i in 0..10 {
        fs::write(c.src.join(i.to_string()), "datos").unwrap();
    }
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let src = c.src.clone();
    let first = c.dst.clone();
    let second = c.dir.path().join("segundo");
    let moved = second.clone();
    let jobs = vec![
        c.copy(),
        Operation::Move {
            from: c.src.clone(),
            to: second.clone(),
        },
    ];
    let task = Task::spawn(c.trash(), jobs, |w| {
        w.cross_device = true;
        w.after_sync = Some(Box::new(move || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            assert!(src.exists());
            assert!(!moved.exists());
            assert_eq!(first.exists(), n == 1);
            if n == 1 {
                return Err(rustix::io::Errno::IO.into());
            }
            Ok(())
        }));
    })
    .unwrap();
    let err = finish(task).unwrap_err();
    assert_eq!(
        err.raw_os_error(),
        Some(rustix::io::Errno::IO.raw_os_error())
    );
    assert_eq!(count.load(Ordering::SeqCst), 2);
    assert_eq!(fs::read(c.src.join("9")).unwrap(), b"datos");
    assert!(!second.exists());
}
