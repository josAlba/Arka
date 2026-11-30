//! The command line (a small hand-written parser: no extra dependency, Spanish messages).

use std::ffi::OsString;
use std::path::PathBuf;

use crate::error::{CliError, Result};

/// Where the secret that opens an encrypted repository comes from (besides the terminal
/// and the environment variables).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SecretSources {
    /// A file whose first line is the password.
    pub password_file: Option<PathBuf>,
    /// A file with the 24 words of the recovery key.
    pub recovery_key_file: Option<PathBuf>,
    /// An `age` identity already decrypted (`age -d .arka/keys/identity.age > id.txt`).
    pub identity: Option<PathBuf>,
}

/// What to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    List {
        repo: PathBuf,
    },
    Ls {
        repo: PathBuf,
        version: String,
        path: Option<String>,
    },
    Restore {
        repo: PathBuf,
        version: String,
        target: PathBuf,
        include: Vec<String>,
        overwrite: bool,
    },
    Check {
        repo: PathBuf,
        read_data: bool,
        rebuild_index: bool,
    },
}

/// The parsed command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub command: Command,
    pub secrets: SecretSources,
}

fn text(value: OsString, what: &str) -> Result<String> {
    value
        .into_string()
        .map_err(|_| CliError::usage(format!("{what} no es texto válido (UTF-8)")))
}

/// Parses the arguments (without the program name).
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Args> {
    let mut positional: Vec<OsString> = Vec::new();
    let mut secrets = SecretSources::default();
    let mut include = Vec::new();
    let (mut overwrite, mut read_data, mut rebuild_index) = (false, false, false);
    let (mut help, mut version) = (false, false);
    let mut options_done = false;
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        let Some(s) = arg.to_str().map(str::to_owned) else {
            positional.push(arg);
            continue;
        };
        if options_done || !s.starts_with('-') || s == "-" {
            positional.push(arg);
            continue;
        }
        let (name, inline) = match s.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_owned(), Some(OsString::from(v))),
            _ => (s.clone(), None),
        };
        let mut value = |what: &str| -> Result<OsString> {
            inline
                .clone()
                .or_else(|| it.next())
                .ok_or_else(|| CliError::usage(format!("falta el valor de {what}")))
        };
        match name.as_str() {
            "--" => options_done = true,
            "-h" | "--help" | "--ayuda" => help = true,
            "-V" | "--version" => version = true,
            "--include" | "-i" => include.push(text(value("--include")?, "--include")?),
            "--overwrite" | "--sobrescribir" => overwrite = true,
            "--read-data" => read_data = true,
            "--rebuild-index" => rebuild_index = true,
            "--password-file" => secrets.password_file = Some(value("--password-file")?.into()),
            "--recovery-key-file" => {
                secrets.recovery_key_file = Some(value("--recovery-key-file")?.into());
            }
            "--identity" => secrets.identity = Some(value("--identity")?.into()),
            other => {
                return Err(CliError::usage(format!(
                    "opción desconocida: {other} (prueba con arka-restore --help)"
                )));
            }
        }
    }
    if help {
        return Ok(Args {
            command: Command::Help,
            secrets,
        });
    }
    if version {
        return Ok(Args {
            command: Command::Version,
            secrets,
        });
    }
    let mut pos = positional.into_iter();
    let Some(cmd) = pos.next() else {
        return Ok(Args {
            command: Command::Help,
            secrets,
        });
    };
    let cmd = text(cmd, "la orden")?;
    let mut need = |what: &str| -> Result<OsString> {
        pos.next().ok_or_else(|| {
            CliError::usage(format!("falta {what} (prueba con arka-restore --help)"))
        })
    };
    let command = match cmd.as_str() {
        "help" | "ayuda" => Command::Help,
        "list" | "lista" => Command::List {
            repo: need("la carpeta del repositorio")?.into(),
        },
        "ls" => Command::Ls {
            repo: need("la carpeta del repositorio")?.into(),
            version: text(need("la versión")?, "la versión")?,
            path: pos.next().map(|p| text(p, "la ruta")).transpose()?,
        },
        "restore" | "restaurar" => Command::Restore {
            repo: need("la carpeta del repositorio")?.into(),
            version: text(need("la versión")?, "la versión")?,
            target: need("la carpeta donde restaurar")?.into(),
            include: std::mem::take(&mut include),
            overwrite,
        },
        "check" | "comprobar" => Command::Check {
            repo: need("la carpeta del repositorio")?.into(),
            read_data,
            rebuild_index,
        },
        other => {
            return Err(CliError::usage(format!(
                "orden desconocida: {other} (las órdenes son list, ls, restore y check)"
            )));
        }
    };
    if let Some(extra) = pos.next() {
        return Err(CliError::usage(format!(
            "sobra el argumento {}",
            extra.to_string_lossy()
        )));
    }
    if !include.is_empty() {
        return Err(CliError::usage("--include solo vale con restore"));
    }
    Ok(Args { command, secrets })
}

/// The help text.
pub const HELP: &str = "\
arka-restore · recupera las copias de Arka sin Arka

Lee una carpeta de copias de Arka (un disco, un pendrive o la copia en este equipo de
un destino remoto, descargada antes con rclone o la herramienta de su proveedor) y
restaura sus versiones. Nunca se conecta a la red.

USO
  arka-restore list <repositorio>
      Servidores, tareas y versiones, con su tipo (incremental o zip) y su tamaño.
      No necesita la contraseña.

  arka-restore ls <repositorio> <versión> [ruta]
      Los ficheros de una versión incremental (o solo los de dentro de <ruta>).

  arka-restore restore <repositorio> <versión> <carpeta> [--include <patrón>]… [--overwrite]
      Restaura la versión entera, o solo lo que cumpla algún --include (por ejemplo
      --include 'docs/**' --include '*.pdf'), en <carpeta>. Comprueba cada fragmento
      (zstd y, con la clave, su HMAC) y el SHA-256 de cada fichero. No sobrescribe
      ficheros que ya existan salvo con --overwrite.
      Una versión zip se copia (descifrada, si hace falta) a <carpeta>: ábrela después
      con cualquier descompresor (unzip, el Finder, el Explorador…).

  arka-restore check <repositorio> [--read-data] [--rebuild-index]
      Comprueba que cada paquete y cada árbol coinciden con su SHA-256 (sin contraseña)
      y, con la contraseña, que todo lo que nombran las versiones está en el índice.
      --read-data   lee y comprueba además cada fragmento de cada paquete.
      --rebuild-index  escribe un índice nuevo a partir de las tablas de los paquetes
                       (si se perdió o se dañó la carpeta index/).

<repositorio> es la carpeta raíz del destino (la que contiene .arka/ y una carpeta por
servidor). <versión> es su ruta tal como la muestra list (servidor/tarea/versión) o
solo el nombre de la versión (2026-11-26_031500) si no hay otra igual.

REPOSITORIOS CIFRADOS
  Si el destino cifra, arka-restore pide la contraseña por el terminal (sin mostrarla).
  También acepta las 24 palabras de la clave de recuperación en lugar de la contraseña.
  Para scripts:
    --password-file <fichero>      la contraseña (primera línea del fichero)
    --recovery-key-file <fichero>  la clave de recuperación (24 palabras)
    --identity <fichero>           la identidad ya descifrada con
                                   age -d .arka/keys/identity.age > id.txt
    ARKA_RESTORE_PASSWORD / ARKA_RESTORE_RECOVERY_KEY  variables de entorno

OTRAS OPCIONES
  -h, --help       esta ayuda
  -V, --version    la versión de arka-restore

CÓDIGOS DE SALIDA
  0  todo bien
  1  error (un fichero que no se puede leer o escribir, una versión que no existe…)
  2  uso incorrecto (orden u opción desconocida, falta un argumento)
  3  contraseña, clave de recuperación o identidad incorrecta
  4  repositorio dañado (un objeto o un fichero restaurado no coincide con su SHA-256)

El formato es abierto: docs/format/arka-dedup-1.md en https://github.com/josAlba/Arka
";

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn p(args: &[&str]) -> Result<Args> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn parses_every_command() {
        assert_eq!(p(&[]).unwrap().command, Command::Help);
        assert_eq!(p(&["--version"]).unwrap().command, Command::Version);
        assert_eq!(
            p(&["list", "/r"]).unwrap().command,
            Command::List { repo: "/r".into() }
        );
        assert_eq!(
            p(&["ls", "/r", "v", "docs"]).unwrap().command,
            Command::Ls {
                repo: "/r".into(),
                version: "v".into(),
                path: Some("docs".into())
            }
        );
        let a = p(&[
            "restore",
            "/r",
            "v",
            "/out",
            "--include",
            "*.pdf",
            "--include=docs/**",
            "--overwrite",
            "--password-file",
            "/pw",
        ])
        .unwrap();
        assert_eq!(
            a.command,
            Command::Restore {
                repo: "/r".into(),
                version: "v".into(),
                target: "/out".into(),
                include: vec!["*.pdf".into(), "docs/**".into()],
                overwrite: true
            }
        );
        assert_eq!(a.secrets.password_file, Some("/pw".into()));
        assert_eq!(
            p(&["check", "/r", "--read-data"]).unwrap().command,
            Command::Check {
                repo: "/r".into(),
                read_data: true,
                rebuild_index: false
            }
        );
    }

    #[test]
    fn rejects_bad_usage() {
        for bad in [
            &["nope"][..],
            &["list"],
            &["list", "/r", "extra"],
            &["restore", "/r", "v"],
            &["list", "/r", "--bogus"],
            &["list", "/r", "--include", "x"],
            &["restore", "/r", "v", "/o", "--include"],
        ] {
            assert_eq!(
                p(bad).unwrap_err().code(),
                crate::error::EXIT_USAGE,
                "{bad:?}"
            );
        }
    }
}
