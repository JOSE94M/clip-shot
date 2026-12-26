use files_index::{Index, Options};
use std::{
    ffi::OsStr,
    fs,
    os::unix::{
        ffi::OsStrExt,
        fs::{PermissionsExt, symlink},
    },
    path::Path,
    sync::atomic::AtomicBool,
};
use tempfile::{TempDir, tempdir};

fn build(path: &Path) -> Index {
    Index::build(path, &Options::default(), &AtomicBool::new(false)).unwrap()
}

fn directory(names: &[&str]) -> TempDir {
    let dir = tempdir().unwrap();
    for name in names {
        fs::write(dir.path().join(name), []).unwrap();
    }
    dir
}

#[test]
fn las_rutas_abren_los_originales_aunque_no_sean_utf8() {
    let dir = tempdir().unwrap();
    let folder = dir.path().join(OsStr::from_bytes(b"Carpeta\xff"));
    fs::create_dir(&folder).unwrap();
    for byte in [0xfe, 0xff] {
        let path = folder.join(OsStr::from_bytes(&[b'L', b'u', b'z', byte]));
        fs::write(path, [byte]).unwrap();
    }
    let index = build(dir.path());
    let folders = index.find("carpeta", 2);
    assert_eq!(folders.total, 1);
    assert!(folders.hits[0].is_dir);
    assert_eq!(folders.hits[0].path, folder);
    let files = index.find("luz", 2);
    assert_eq!(files.hits.len(), 2);
    let mut bytes = Vec::new();
    for hit in files.hits {
        assert!(!hit.is_dir);
        assert_eq!(hit.path.parent(), Some(folder.as_path()));
        bytes.push(fs::read(hit.path).unwrap()[0]);
    }
    bytes.sort_unstable();
    assert_eq!(bytes, [0xfe, 0xff]);
}

#[test]
fn respeta_ocultos_y_exclusiones_en_cada_nivel() {
    let dir = directory(&[".foto", "foto", "Foto.png"]);
    for folder in [".privada", "target", "normal"] {
        let path = dir.path().join(folder);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("foto"), []).unwrap();
    }
    assert_eq!(build(dir.path()).find("foto", 10).total, 3);
    let options = Options {
        hidden: true,
        skip: vec!["normal".into(), "Foto.png".into()],
        ..Options::default()
    };
    let index = Index::build(dir.path(), &options, &AtomicBool::new(false)).unwrap();
    assert_eq!(index.find("foto", 10).total, 4);
    assert_eq!(index.find("normal", 10).total, 0);
    assert_eq!(index.find("target", 10).total, 1);
    assert_eq!(index.find("privada", 10).total, 1);
}

#[test]
fn no_sigue_enlaces_ni_en_bucle_ni_en_la_raiz() {
    let dir = directory(&["dato"]);
    let link = dir.path().join("bucle");
    symlink(dir.path(), &link).unwrap();
    symlink("ausente", dir.path().join("roto")).unwrap();
    let index = build(dir.path());
    assert_eq!(index.stats().0, 3);
    assert!(!index.find("bucle", 1).hits[0].is_dir);
    assert_eq!(index.find("dato", 2).total, 1);
    assert_eq!(build(&link).stats().0, 0);
}

#[test]
fn omite_el_contenido_sin_permiso_y_sigue_buscando() {
    let dir = directory(&["publico"]);
    let private = dir.path().join("privado");
    fs::create_dir(&private).unwrap();
    fs::write(private.join("secreto"), []).unwrap();
    fs::set_permissions(&private, fs::Permissions::from_mode(0o000)).unwrap();
    let inaccessible = fs::read_dir(&private).is_err();
    let index = build(dir.path());
    fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(index.find("publico", 1).total, 1);
    // El superusuario puede leer incluso con modo 000.
    if inaccessible {
        assert_eq!(index.find("secreto", 1).total, 0);
    }
}

#[test]
fn cancelar_descarta_el_indice() {
    let dir = directory(&["ejemplo"]);
    assert!(Index::build(dir.path(), &Options::default(), &AtomicBool::new(true)).is_none());
}

#[test]
fn exige_todas_las_palabras_y_suma_solo_erratas() {
    let dir = directory(&["prefactura preluz Diciembre.pdf", "luz.txt", "factura.pdf"]);
    let index = build(dir.path());
    let found = index.find("  diciemrbe\tLUZ  facutra ", 10);
    assert_eq!(found.total, 1);
    assert_eq!(found.hits[0].typos, 2);
    assert_eq!(index.find(" \t\n ", 10).total, 0);
}

#[test]
fn ordena_por_erratas_inicio_y_longitud_antes_de_limitar() {
    let dir = directory(&[
        "xfactura",
        "Factura larga",
        "Factura",
        "Pre facutra",
        "xfacutra",
    ]);
    let index = build(dir.path());
    let found = index.find("factura", 4);
    assert_eq!(found.total, 5);
    assert_eq!(found.hits.len(), 4);
    for (hit, (name, typos)) in found.hits.iter().zip([
        ("Factura", 0),
        ("Factura larga", 0),
        ("xfactura", 0),
        ("Pre facutra", 1),
    ]) {
        assert_eq!(hit.path, dir.path().join(name));
        assert_eq!(hit.typos, typos);
    }
    let only_count = index.find("factura", 0);
    assert_eq!(only_count.total, 5);
    assert!(only_count.hits.is_empty());
}

#[test]
fn las_erratas_tienen_prioridad_aunque_haya_muchas_palabras() {
    let dir = directory(&["xa xb xc xd xe factura", "a b c d e facutra"]);
    let found = build(dir.path()).find("a b c d e factura", 1);
    assert_eq!(found.total, 2);
    assert_eq!(found.hits[0].typos, 0);
}
