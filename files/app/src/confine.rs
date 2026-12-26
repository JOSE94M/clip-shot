//! Programas ajenos que leen archivos de los que no hay que fiarse. El núcleo
//! no les deja más que lo que necesitan, diga lo que diga el archivo.

use anyhow::{Result, bail};
use landlock::{
    ABI, Access, AccessFs, AccessNet, BitFlags, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreated, RulesetCreatedAttr, Scope,
};
use std::{
    io::{self, Read},
    path::Path,
    process::{Child, Command, Stdio},
};

const KERNEL: ABI = ABI::V6;

/// Lanza la orden sin permiso para escribir fuera de `dir`.
pub fn writing_in(command: Command, dir: &Path) -> Result<io::Result<Child>> {
    let writes = AccessFs::from_write(KERNEL);
    let rules = Ruleset::default().handle_access(writes)?.create()?;
    let rules = rules.add_rule(PathBeneath::new(PathFd::new(dir)?, writes))?;
    start(command, rules.add_rule(PathBeneath::new(PathFd::new("/dev/null")?, AccessFs::WriteFile))?)
}

/// Lo que escribe por su salida un programa que solo puede leer `file` y lo que
/// trae el sistema: ni el resto de archivos, ni escribir, ni la red.
pub fn read_only(program: &str, args: &[&str], file: &Path, most: u64) -> Result<Vec<u8>> {
    let reads = AccessFs::from_read(KERNEL);
    let mut rules = Ruleset::default()
        .handle_access(AccessFs::from_all(KERNEL))?
        .handle_access(AccessNet::from_all(KERNEL))?
        .scope(Scope::from_all(KERNEL))?
        .create()?
        .add_rule(PathBeneath::new(PathFd::new(file)?, AccessFs::ReadFile))?
        .add_rule(PathBeneath::new(PathFd::new("/dev/null")?, AccessFs::ReadFile | AccessFs::WriteFile))?;
    for system in ["/usr", "/etc", "/var/cache/fontconfig"] {
        let access: BitFlags<AccessFs> = reads;
        if let Ok(fd) = PathFd::new(system) {
            rules = rules.add_rule(PathBeneath::new(fd, access))?;
        }
    }
    let mut command = Command::new("timeout");
    // Un archivo hecho a mala idea tampoco puede gastar tiempo ni memoria sin fin.
    command.args(["-s", "KILL", "15", "nice", "prlimit", "--as=2000000000", "--core=0", "--", program]).args(args);
    command.current_dir("/").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = start(command, rules)??;
    let mut out = Vec::new();
    let read = child.stdout.take().map(|o| o.take(most + 1).read_to_end(&mut out));
    // Al dejar de leerle, si seguía escribiendo se para solo.
    let status = child.wait()?;
    read.transpose()?;
    if !status.success() || out.is_empty() || out.len() as u64 > most {
        bail!("«{program}» no ha podido con el archivo");
    }
    Ok(out)
}

/// El límite es del hilo que lanza la orden y de lo que nazca de él: por eso
/// lleva uno propio.
fn start(mut command: Command, rules: RulesetCreated) -> Result<io::Result<Child>> {
    let start = move || -> Result<io::Result<Child>> {
        rules.restrict_self()?;
        Ok(command.spawn())
    };
    std::thread::spawn(start).join().unwrap_or_else(|_| bail!("No se ha podido preparar el programa"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn solo_lee_su_archivo() {
        let dir = crate::test_dir("encerrado");
        let (own, other) = (dir.join("suyo"), dir.join("ajeno"));
        fs::write(&own, "suyo").unwrap();
        fs::write(&other, "ajeno").unwrap();
        let run = |script: &str| {
            let args = ["-c", script, "bash", own.to_str().unwrap(), other.to_str().unwrap()];
            read_only("bash", &args, &own, 100).map(|out| String::from_utf8(out).unwrap())
        };
        assert_eq!(run("cat $1").unwrap(), "suyo");
        for bad in ["cat $2", "ls ${2%/*}", "echo x > $1 && echo mal", "echo x > $2.nuevo && echo mal", "yes", "exec 3<>/dev/tcp/127.0.0.1/9; [ $? = 0 ] && echo mal"] {
            assert!(run(bad).is_err(), "{bad}");
        }
        // Cerrado no: prohibido.
        assert!(run("LC_ALL=C; (exec 3<>/dev/tcp/127.0.0.1/9) 2>&1 | grep -o 'Permission denied' | head -1").unwrap().contains("denied"));
        assert_eq!((fs::read_to_string(&own).unwrap(), fs::read_dir(&dir).unwrap().count()), ("suyo".into(), 2));
        fs::remove_dir_all(dir).unwrap();
    }
}
