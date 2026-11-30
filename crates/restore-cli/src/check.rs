//! `check`: the repository without the password (every pack's SHA-256 is its name, every
//! tree matches its `.sha256`) and, with it, that every chunk a version names is indexed
//! (format §8). `--read-data` reads every chunk back; `--rebuild-index` writes a
//! consolidated segment from the tables of the packs (format §6).

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;

use arka_dedup::crypto::Sealer;
use arka_dedup::repo::INDEX_DIR;
use arka_dedup::segment::{self, Segment, SegmentKind};

use crate::error::{CliError, Result, io};
use crate::index::{ChunkIndex, pack_files, verify_pack};
use crate::repo::{RECIPIENTS_FILE, Repository, VersionKind, check_sidecar, sha256_file};
use crate::restore::open_tree;
use crate::unlock::Unlocked;

/// What `check` does.
#[derive(Debug, Clone, Copy, Default)]
pub struct CheckOptions {
    pub read_data: bool,
    pub rebuild_index: bool,
}

/// Runs the check; `Ok(problems)`.
pub fn check(
    repo: &Repository,
    unlocked: Option<&Unlocked>,
    options: CheckOptions,
    scratch: &Path,
    out: &mut dyn Write,
) -> Result<usize> {
    let mut problems = 0usize;
    let mut report = |out: &mut dyn Write, m: String| {
        let _ = writeln!(out, "  ✕ {m}");
        problems += 1;
    };

    // Packs: their SHA-256 is their name (no password needed).
    let packs = pack_files(repo)?;
    let _ = writeln!(out, "Paquetes: {}", packs.len());
    for (id, (path, _)) in &packs {
        if sha256_file(path)? != id.to_hex() {
            report(
                out,
                format!("{} está dañado: su SHA-256 no es su nombre", path.display()),
            );
        }
    }

    // Versions: every file matches its `.sha256`.
    let versions = repo.versions()?;
    let _ = writeln!(out, "Versiones: {}", versions.len());
    for v in &versions {
        match check_sidecar(&v.file) {
            Ok(true) => {}
            Ok(false) => {
                let _ = writeln!(out, "  · {} no tiene .sha256", v.id);
            }
            Err(e) => report(out, e.to_string()),
        }
    }

    let readable = repo.config.is_some() && (!repo.dedup_encrypted() || unlocked.is_some());
    if repo.config.is_some() && !readable {
        let _ = writeln!(
            out,
            "El repositorio está cifrado: con la contraseña (--password-file, la variable \
             ARKA_RESTORE_PASSWORD o --read-data, que la pide) se comprueba además que cada \
             versión tiene todos sus fragmentos."
        );
    }
    if readable {
        let mut index = ChunkIndex::load(repo, unlocked)?;
        for p in std::mem::take(&mut index.problems.0) {
            report(out, p);
        }
        if options.rebuild_index {
            let found = index.scan_packs(unlocked, scratch)?;
            for p in std::mem::take(&mut index.problems.0) {
                report(out, p);
            }
            let written = write_segment(repo, found)?;
            let _ = writeln!(out, "Índice reconstruido: {written}");
        }
        let _ = writeln!(out, "Fragmentos indexados: {}", index.len());
        for v in versions.iter().filter(|v| v.kind == VersionKind::Dedup) {
            let tree = match open_tree(v, unlocked, scratch) {
                Ok(tree) => tree,
                Err(e) => {
                    report(out, e.to_string());
                    continue;
                }
            };
            let mut missing = 0u64;
            let walked = tree.for_each_chunk(|id| {
                if !index.contains(&id) {
                    missing += 1;
                }
            });
            if let Err(e) = walked {
                report(out, format!("el árbol de {}: {e}", v.id));
            } else if missing > 0 {
                report(
                    out,
                    format!("a {} le faltan {missing} fragmentos en el índice", v.id),
                );
            }
        }
        if options.read_data {
            let empty = HashMap::new();
            let keys = unlocked.map_or(&empty, |u| &u.keys);
            let mut chunks = 0usize;
            for (path, encrypted) in packs.values() {
                match verify_pack(path, *encrypted, unlocked, keys, scratch) {
                    Ok(n) => chunks += n,
                    Err(e) => report(out, e.to_string()),
                }
            }
            let _ = writeln!(out, "Fragmentos leídos y comprobados: {chunks}");
        }
    } else if options.read_data || options.rebuild_index {
        return Err(CliError::other(
            "no hay repositorio incremental (.arka/dedup/repo.json) que leer",
        ));
    }
    Ok(problems)
}

/// A fresh UUID v7.
fn uuid_v7(now_ms: u64) -> [u8; 16] {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    let ts = now_ms.to_be_bytes();
    b[..6].copy_from_slice(&ts[2..8]);
    b[6] = (b[6] & 0x0f) | 0x70;
    b[8] = (b[8] & 0x3f) | 0x80;
    b
}

/// Writes a consolidated segment with `packs` (encrypted for the destination's public
/// keys if the repository encrypts) and returns its name.
fn write_segment(repo: &Repository, packs: Vec<segment::SegmentPack>) -> Result<String> {
    let repo_id = repo
        .repo_id()?
        .ok_or_else(|| CliError::other("falta .arka/dedup/repo.json"))?;
    let since_epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let now = i64::try_from(since_epoch.as_secs()).unwrap_or(0);
    let segment = Segment {
        repo_id,
        kind: SegmentKind::Consolidated,
        created_at: now,
        packs,
    };
    let mut bytes = segment
        .encode()
        .map_err(|e| CliError::other(format!("segmento: {e}")))?;
    let encrypted = repo.dedup_encrypted();
    if encrypted {
        let path = repo.path(RECIPIENTS_FILE);
        let text = fs::read_to_string(&path).map_err(|e| io(path.display(), &e))?;
        let recipients: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        bytes = Sealer::new(recipients)
            .and_then(|s| s.seal_bytes(&bytes))
            .map_err(|e| CliError::other(format!("{}: {e}", path.display())))?;
    }
    let ms = u64::try_from(since_epoch.as_millis()).unwrap_or(0);
    let name = segment::file_name(now, uuid_v7(ms), encrypted);
    let dir = repo.path(INDEX_DIR);
    fs::create_dir_all(&dir).map_err(|e| io(dir.display(), &e))?;
    let temp = tempfile::Builder::new()
        .prefix(".arka-restore-")
        .tempfile_in(&dir)
        .map_err(|e| io(dir.display(), &e))?;
    fs::write(temp.path(), &bytes).map_err(|e| io(temp.path().display(), &e))?;
    let dest = dir.join(&name);
    temp.persist(&dest)
        .map_err(|e| io(dest.display(), &e.error))?;
    Ok(name)
}
