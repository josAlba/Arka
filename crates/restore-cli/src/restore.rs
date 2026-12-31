//! Reading a version: its tree (format §7), its files (`ls`) and restoring them (§8).

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use arka_dedup::local_name;
use arka_dedup::tree::{TreeFile, TreeReader};
use globset::{Glob, GlobSet, GlobSetBuilder};
use sha2::Digest as _;

use crate::error::{CliError, Result, dedup, io};
use crate::format::{bytes, date};
use crate::index::ChunkIndex;
use crate::repo::{Version, VersionKind, check_sidecar};
use crate::unlock::Unlocked;

/// Opens the tree of a version after checking it against its `.sha256`.
pub fn open_tree(
    version: &Version,
    unlocked: Option<&Unlocked>,
    scratch: &Path,
) -> Result<TreeReader> {
    if version.kind != VersionKind::Dedup {
        return Err(CliError::other(format!(
            "{} es una versión zip: ábrela con cualquier descompresor (unzip, el Finder, el \
             Explorador…) o usa arka-restore restore para copiarla descifrada",
            version.id
        )));
    }
    if !check_sidecar(&version.file)? {
        eprintln!(
            "Aviso: {} no tiene su .sha256; no se puede comprobar el árbol antes de abrirlo.",
            version.file.display()
        );
    }
    let what = || format!("el árbol de {}", version.id);
    let sqlite = scratch.join(format!("tree-{}.sqlite", std::process::id()));
    if version.encrypted {
        let unlocked = unlocked.ok_or_else(|| {
            CliError::other(format!(
                "{} está cifrada: hace falta la contraseña",
                version.id
            ))
        })?;
        let plain = tempfile::Builder::new()
            .prefix("tree-")
            .tempfile_in(scratch)
            .map_err(|e| io(scratch.display(), &e))?
            .into_temp_path();
        unlocked
            .opener
            .open_file(&version.file, &plain)
            .map_err(|e| dedup(what(), e))?;
        let file = File::open(&plain).map_err(|e| io(plain.display(), &e))?;
        TreeReader::open(BufReader::new(file), &sqlite).map_err(|e| dedup(what(), e))
    } else {
        let file = File::open(&version.file).map_err(|e| io(version.file.display(), &e))?;
        TreeReader::open(BufReader::new(file), &sqlite).map_err(|e| dedup(what(), e))
    }
}

/// `ls`: the files of a version under `prefix`.
pub fn list_files(tree: &TreeReader, prefix: Option<&str>, out: &mut dyn Write) -> Result<usize> {
    let prefix = prefix
        .map(|p| p.trim_matches('/').to_owned())
        .filter(|p| !p.is_empty());
    let mut shown = 0usize;
    tree.for_each_file(|f| {
        if let Some(p) = &prefix
            && f.path != *p
            && !f.path.starts_with(&format!("{p}/"))
        {
            return Ok(());
        }
        let kind = match f.kind.as_str() {
            "dir" => "d",
            "symlink" => "l",
            _ => "-",
        };
        let note = match f.status.as_str() {
            "stored" => String::new(),
            "changed" => "  (cambió mientras se copiaba)".into(),
            other => format!("  (no guardado: {other})"),
        };
        let size = if f.kind == "dir" {
            String::new()
        } else {
            bytes(u64::try_from(f.size).unwrap_or(0))
        };
        let _ = writeln!(
            out,
            "{kind} {size:>10}  {:<19}  {}{note}",
            f.mtime.map(date).unwrap_or_default(),
            f.path
        );
        shown += 1;
        Ok(())
    })
    .map_err(|e| dedup("el árbol", e))?;
    Ok(shown)
}

/// A relative path of the tree as a path under `target`, refusing anything that would
/// leave it (`..`, absolute paths). A name that Windows cannot write (`a:b`) gets another
/// one there (`a%3Ab`, see [`local_name`]).
pub fn safe_join(target: &Path, relative: &str) -> Option<PathBuf> {
    join_for(target, relative, cfg!(windows))
}

fn join_for(target: &Path, relative: &str, windows: bool) -> Option<PathBuf> {
    // The path of the tree is what is checked: a new name must never hide a bad one.
    if relative.contains('\0')
        || relative
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."))
    {
        return None;
    }
    let renamed = windows
        .then(|| local_name::windows_path(relative))
        .flatten();
    let mut out = target.to_path_buf();
    out.extend(renamed.as_deref().unwrap_or(relative).split('/'));
    Some(out)
}

/// The selection of `--include`: a pattern also selects everything under a folder it
/// names.
fn selection(include: &[String]) -> Result<Option<GlobSet>> {
    if include.is_empty() {
        return Ok(None);
    }
    let mut set = GlobSetBuilder::new();
    for pattern in include {
        let p = pattern.trim().trim_start_matches('/').trim_end_matches('/');
        for glob in [p.to_owned(), format!("{p}/**")] {
            set.add(Glob::new(&glob).map_err(|e| {
                CliError::usage(format!("el patrón «{pattern}» no es válido: {e}"))
            })?);
        }
    }
    set.build()
        .map(Some)
        .map_err(|e| CliError::usage(format!("patrones no válidos: {e}")))
}

/// What a restore did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub restored: u64,
    pub bytes: u64,
    pub existing: u64,
    pub links: u64,
    /// Files written with another name, because Windows refuses theirs.
    pub renamed: u64,
    pub failed: u64,
}

/// Restores the selected files of a tree into `target`.
pub fn restore_tree(
    tree: &TreeReader,
    index: &mut ChunkIndex,
    unlocked: Option<&Unlocked>,
    target: &Path,
    include: &[String],
    overwrite: bool,
    scratch: &Path,
) -> Result<Outcome> {
    let select = selection(include)?;
    let wanted = |path: &str| select.as_ref().is_none_or(|s| s.is_match(path));
    fs::create_dir_all(target).map_err(|e| io(target.display(), &e))?;
    let mut outcome = Outcome::default();
    let mut dirs: Vec<(PathBuf, TreeFile)> = Vec::new();
    tree.for_each_file(|f| {
        if !wanted(&f.path) {
            return Ok(());
        }
        let Some(dest) = safe_join(target, &f.path) else {
            eprintln!("Error: ruta no segura en la versión, se salta: {}", f.path);
            outcome.failed += 1;
            return Ok(());
        };
        match f.kind.as_str() {
            "dir" => {
                if let Err(e) = fs::create_dir_all(&dest) {
                    eprintln!("Error: {}: {e}", dest.display());
                    outcome.failed += 1;
                } else {
                    dirs.push((dest, f));
                }
            }
            "symlink" => outcome.links += 1,
            _ if f.status != "stored" && f.status != "changed" => {}
            _ => match restore_file(&f, &dest, index, unlocked, overwrite, scratch) {
                Ok(Some(n)) => {
                    outcome.restored += 1;
                    outcome.renamed += u64::from(local_name::local_path(&f.path).is_some());
                    outcome.bytes += n;
                }
                Ok(None) => outcome.existing += 1,
                Err(e) => {
                    eprintln!("Error: {}: {e}", f.path);
                    outcome.failed += 1;
                }
            },
        }
        Ok(())
    })
    .map_err(|e| dedup("el árbol", e))?;
    // Folders last, so that writing their files does not change their dates.
    for (dest, f) in dirs.iter().rev() {
        apply_meta(dest, f, true);
    }
    Ok(outcome)
}

/// Dates and permissions of the row (best effort: a failure is not an error).
fn apply_meta(dest: &Path, f: &TreeFile, is_dir: bool) {
    #[cfg(unix)]
    if let Some(mode) = f.mode {
        use std::os::unix::fs::PermissionsExt;
        let mut mode = u32::try_from(mode).unwrap_or(0o644) & 0o777;
        if is_dir {
            // The restored folder must stay usable by whoever restores it.
            mode |= 0o700;
        }
        let _ = fs::set_permissions(dest, fs::Permissions::from_mode(mode));
    }
    if let Some(mtime) = f.mtime.and_then(|t| u64::try_from(t).ok()) {
        let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(mtime);
        let file = if is_dir {
            File::open(dest)
        } else {
            File::options().write(true).open(dest)
        };
        if let Ok(file) = file {
            let _ = file.set_modified(when);
        }
    }
}

/// Restores one file: chunk by chunk to a temporary name next to it, checks its SHA-256 and
/// renames it. `None`: it already existed and `overwrite` is off.
fn restore_file(
    f: &TreeFile,
    dest: &Path,
    index: &mut ChunkIndex,
    unlocked: Option<&Unlocked>,
    overwrite: bool,
    scratch: &Path,
) -> Result<Option<u64>> {
    if dest.exists() && !overwrite {
        return Ok(None);
    }
    let parent = dest
        .parent()
        .ok_or_else(|| CliError::other(format!("{}: sin carpeta", dest.display())))?;
    fs::create_dir_all(parent).map_err(|e| io(parent.display(), &e))?;
    let chunks = f.chunks.clone().unwrap_or_default();
    let temp = tempfile::Builder::new()
        .prefix(".arka-restore-")
        .tempfile_in(parent)
        .map_err(|e| io(parent.display(), &e))?;
    let mut hasher = sha2::Sha256::new();
    let mut written = 0u64;
    {
        let mut out = BufWriter::with_capacity(1024 * 1024, temp.as_file());
        for id in &chunks {
            let raw = index.read_chunk(id, unlocked, scratch)?;
            hasher.update(&raw);
            written += raw.len() as u64;
            out.write_all(&raw).map_err(|e| io(dest.display(), &e))?;
        }
        out.flush().map_err(|e| io(dest.display(), &e))?;
    }
    let actual = arka_dedup::hex::encode(&hasher.finalize());
    match &f.sha256 {
        Some(expected) if !expected.eq_ignore_ascii_case(&actual) => {
            return Err(CliError::damaged(format!(
                "el fichero restaurado no coincide con su SHA-256 ({actual} en vez de {expected})"
            )));
        }
        None => eprintln!(
            "Aviso: {} no tiene SHA-256 en la versión: no se comprueba.",
            f.path
        ),
        Some(_) => {}
    }
    if u64::try_from(f.size).ok() != Some(written) {
        return Err(CliError::damaged(format!(
            "el fichero restaurado mide {written} bytes en vez de {}",
            f.size
        )));
    }
    temp.as_file()
        .sync_all()
        .map_err(|e| io(dest.display(), &e))?;
    if overwrite && dest.is_dir() {
        return Err(CliError::other(format!(
            "{} es una carpeta: no se sobrescribe",
            dest.display()
        )));
    }
    temp.persist(dest)
        .map_err(|e| io(dest.display(), &e.error))?;
    apply_meta(dest, f, false);
    Ok(Some(written))
}

/// A zip version: checked against its `.sha256` and copied (decrypted if needed) to
/// `target`.
pub fn copy_zip(
    version: &Version,
    unlocked: Option<&Unlocked>,
    target: &Path,
    overwrite: bool,
) -> Result<PathBuf> {
    if !check_sidecar(&version.file)? {
        eprintln!("Aviso: {} no tiene su .sha256.", version.file.display());
    }
    fs::create_dir_all(target).map_err(|e| io(target.display(), &e))?;
    let dest = target.join(format!("{}.zip", version.name));
    if dest.exists() && !overwrite {
        return Err(CliError::other(format!(
            "{} ya existe (usa --overwrite para sustituirlo)",
            dest.display()
        )));
    }
    let temp = tempfile::Builder::new()
        .prefix(".arka-restore-")
        .tempfile_in(target)
        .map_err(|e| io(target.display(), &e))?
        .into_temp_path();
    if version.encrypted {
        let unlocked = unlocked.ok_or_else(|| {
            CliError::other(format!(
                "{} está cifrada: hace falta la contraseña",
                version.id
            ))
        })?;
        unlocked
            .opener
            .open_file(&version.file, &temp)
            .map_err(|e| dedup(version.file.display(), e))?;
    } else {
        fs::copy(&version.file, &temp).map_err(|e| io(version.file.display(), &e))?;
    }
    temp.persist(&dest)
        .map_err(|e| io(dest.display(), &e.error))?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_unix_names_are_joined_and_escapes_refused() {
        let root = Path::new("out");
        for windows in [false, true] {
            for bad in [
                "../x",
                "/etc/passwd",
                "a//b",
                "a/./b",
                "a\0b",
                "",
                "a:b/../x",
                "a:b\0",
            ] {
                assert!(join_for(root, bad, windows).is_none(), "{bad:?} {windows}");
            }
            for (name, on_windows) in [
                ("cur/1700.M1:2,S", "cur/1700.M1%3A2,S"),
                (r"a\b.txt", "a%5Cb.txt"),
                (r"..\..\evil", "..%5C..%5Cevil"),
                ("C:/x", "C%3A/x"),
                ("dir/plain.txt", "dir/plain.txt"),
            ] {
                if cfg!(windows) && !windows {
                    continue; // There `C:/x` is a drive: these names only exist elsewhere.
                }
                let expected = if windows { on_windows } else { name };
                let joined = join_for(root, name, windows).unwrap();
                assert_eq!(joined, root.join(expected), "{windows}");
            }
        }
    }
}
