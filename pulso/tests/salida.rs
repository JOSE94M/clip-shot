#![forbid(unsafe_code)]
use std::{
    fs,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

#[test]
fn waybar_recarga_ajustes_sin_reiniciar() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("pulso-rs/config.toml");
    fs::create_dir(config.parent().unwrap()).unwrap();
    fs::write(&config, "intervalo_ms=500\n").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_pulso-rs"))
        .arg("--waybar")
        .env("XDG_CONFIG_HOME", dir.path())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let first = lines.next().unwrap().unwrap();
    let next = config.with_extension("tmp");
    fs::write(
        &next,
        "intervalo_ms=500\nuso=[false,false,true]\ntemperatura=[false,false,false]\n",
    )
    .unwrap();
    fs::rename(next, config).unwrap();
    let second = lines.next().unwrap().unwrap();
    drop(lines);
    assert!(child.wait().unwrap().success());
    let first: serde_json::Value = serde_json::from_str(&first).unwrap();
    let second: serde_json::Value = serde_json::from_str(&second).unwrap();
    let before = first["text"].as_str().unwrap();
    let after = second["text"].as_str().unwrap();
    assert!(before.contains("CPU") && before.contains("RAM"));
    assert!(after.contains("RAM") && !after.contains("CPU") && !after.contains("GPU"));
}
