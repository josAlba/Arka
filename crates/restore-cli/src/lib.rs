//! # arka-restore
//!
//! Recovers Arka's backups **without Arka** (ADR-013 point 8, SDD §16.4): lists the
//! versions of a repository folder, lists the files of an incremental version, restores a
//! version (or a selection) checking every chunk and every file, copies a zip version out
//! (decrypted if needed) and checks or rebuilds the repository.
//!
//! It only depends on the format crate (`arka-dedup`), never on the domain, the app or
//! Tauri (`app/tests/architecture.rs`), and never touches the network. Messages are in
//! Spanish: it is a tool for the end user.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod args;
pub mod check;
pub mod error;
pub mod format;
pub mod index;
pub mod repo;
pub mod restore;
pub mod unlock;
pub mod words;

use std::ffi::OsString;
use std::io::Write;

use args::{Args, Command, SecretSources};
use error::{CliError, EXIT_OK, Result};
use repo::{Repository, VersionKind};
use unlock::Unlocked;

/// Runs the tool with `args` (without the program name), writing its output to `out` and
/// its errors to the standard error. Returns the exit code.
pub fn run(args: impl IntoIterator<Item = OsString>, out: &mut dyn Write) -> i32 {
    let result = args::parse(args).and_then(|parsed| execute(parsed, out));
    match result {
        Ok(code) => code,
        Err(e) => {
            let _ = out.flush();
            eprintln!("arka-restore: {e}");
            e.code()
        }
    }
}

/// A private scratch folder for decrypted objects and trees (removed when dropped).
fn scratch() -> Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix("arka-restore-")
        .tempdir()
        .map_err(|e| CliError::other(format!("no se puede crear una carpeta temporal: {e}")))
}

/// Unlocks the destination if `needed`.
fn unlock_if(repo: &Repository, needed: bool, sources: &SecretSources) -> Result<Option<Unlocked>> {
    if !needed {
        return Ok(None);
    }
    if !repo.has_keys() && sources.identity.is_none() {
        return Err(CliError::other(
            "el destino está cifrado pero falta la carpeta de sus claves (.arka/keys/): \
             cópiala también, o usa --identity con la identidad ya descifrada",
        ));
    }
    unlock::unlock(repo, sources).map(Some)
}

fn execute(args: Args, out: &mut dyn Write) -> Result<i32> {
    let Args { command, secrets } = args;
    match command {
        Command::Help => {
            let _ = out.write_all(args::HELP.as_bytes());
            Ok(EXIT_OK)
        }
        Command::Version => {
            let _ = writeln!(out, "arka-restore {}", env!("CARGO_PKG_VERSION"));
            Ok(EXIT_OK)
        }
        Command::List { repo } => {
            let repo = Repository::open(&repo)?;
            list(&repo, out)?;
            Ok(EXIT_OK)
        }
        Command::Ls {
            repo,
            version,
            path,
        } => {
            let repo = Repository::open(&repo)?;
            let version = repo.find(&version)?;
            let needed = version.encrypted && version.kind == VersionKind::Dedup;
            let unlocked = unlock_if(&repo, needed, &secrets)?;
            let scratch = scratch()?;
            let tree = restore::open_tree(&version, unlocked.as_ref(), scratch.path())?;
            if restore::list_files(&tree, path.as_deref(), out)? == 0 {
                eprintln!("(no hay nada en esa ruta)");
            }
            Ok(EXIT_OK)
        }
        Command::Restore {
            repo,
            version,
            target,
            include,
            overwrite,
        } => {
            let repo = Repository::open(&repo)?;
            let version = repo.find(&version)?;
            let needed =
                version.encrypted || (version.kind == VersionKind::Dedup && repo.dedup_encrypted());
            if version.kind == VersionKind::Zip && !include.is_empty() {
                return Err(CliError::usage(
                    "--include solo vale con versiones incrementales: un zip se copia entero",
                ));
            }
            let unlocked = unlock_if(&repo, needed, &secrets)?;
            if version.kind == VersionKind::Zip {
                let dest = restore::copy_zip(&version, unlocked.as_ref(), &target, overwrite)?;
                let _ = writeln!(
                    out,
                    "Versión zip copiada en {}: ábrela con cualquier descompresor (unzip, el \
                     Finder, el Explorador…).",
                    dest.display()
                );
                return Ok(EXIT_OK);
            }
            let scratch = scratch()?;
            let tree = restore::open_tree(&version, unlocked.as_ref(), scratch.path())?;
            let mut index = index::ChunkIndex::load(&repo, unlocked.as_ref())?;
            for p in std::mem::take(&mut index.problems.0) {
                eprintln!("Aviso: {p}");
            }
            let done = restore::restore_tree(
                &tree,
                &mut index,
                unlocked.as_ref(),
                &target,
                &include,
                overwrite,
                scratch.path(),
            )?;
            let _ = writeln!(
                out,
                "Restaurados {} ficheros ({}) de {} en {}.",
                done.restored,
                format::bytes(done.bytes),
                version.id,
                target.display()
            );
            if done.existing > 0 {
                let _ = writeln!(
                    out,
                    "{} ya existían y no se han tocado (usa --overwrite para sustituirlos).",
                    done.existing
                );
            }
            if done.renamed > 0 {
                let _ = writeln!(
                    out,
                    "{} se guardan con otro nombre porque Windows no admite el suyo (a:b → a%3Ab).",
                    done.renamed
                );
            }
            if done.links > 0 {
                let _ = writeln!(
                    out,
                    "{} enlaces simbólicos no se restauran (Arka no guarda su contenido).",
                    done.links
                );
            }
            if done.failed > 0 {
                return Err(CliError::damaged(format!(
                    "{} ficheros no se han podido restaurar (los errores están arriba)",
                    done.failed
                )));
            }
            Ok(EXIT_OK)
        }
        Command::Check {
            repo,
            read_data,
            rebuild_index,
        } => {
            let repo = Repository::open(&repo)?;
            let deep = read_data || rebuild_index || unlock::secret_given(&secrets);
            let unlocked = unlock_if(&repo, repo.dedup_encrypted() && deep, &secrets)?;
            let scratch = scratch()?;
            let problems = check::check(
                &repo,
                unlocked.as_ref(),
                check::CheckOptions {
                    read_data,
                    rebuild_index,
                },
                scratch.path(),
                out,
            )?;
            if problems > 0 {
                return Err(CliError::damaged(format!(
                    "el repositorio tiene {problems} problemas"
                )));
            }
            let _ = writeln!(out, "Todo correcto.");
            Ok(EXIT_OK)
        }
    }
}

/// `list`: servers, tasks and versions.
fn list(repo: &Repository, out: &mut dyn Write) -> Result<()> {
    let versions = repo.versions()?;
    let _ = writeln!(out, "Repositorio: {}", repo.root.display());
    if let Some(c) = &repo.config {
        let _ = writeln!(
            out,
            "Copias incrementales: formato {}{}",
            c.format_version,
            if c.encrypted { ", cifradas" } else { "" }
        );
    }
    if versions.is_empty() {
        let _ = writeln!(out, "No hay versiones.");
        return Ok(());
    }
    let mut last: Option<(&str, &str)> = None;
    for v in &versions {
        if last != Some((v.server.as_str(), v.task.as_str())) {
            let _ = writeln!(out, "\n{} · {}", v.server, v.task);
            last = Some((v.server.as_str(), v.task.as_str()));
        }
        let kind = match v.kind {
            VersionKind::Dedup => "incremental",
            VersionKind::Zip => "zip",
        };
        let _ = writeln!(
            out,
            "  {:<22} {:<11} {:>10}{}   {}",
            v.name,
            kind,
            format::bytes(v.size),
            if v.encrypted { "  cifrada" } else { "" },
            v.id
        );
    }
    let _ = writeln!(out, "\n{} versiones.", versions.len());
    Ok(())
}
