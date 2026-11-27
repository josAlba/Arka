//! Fuente de ficheros local (este Mac): `walkdir` + `globset` y `tokio::fs`.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use tokio::io::AsyncRead;

use crate::common::{EngineError, Result};
use crate::files::{
    EntryKind, FileReader, FileStat, ListOptions, Listing, PathFilter, RemoteEntry,
};

/// Lista `root` recursivamente con los filtros (ver [`PathFilter`]).
/// Las entradas se devuelven ordenadas por `rel_path`.
pub async fn list(root: &Path, include: &[String], exclude: &[String]) -> Result<Vec<RemoteEntry>> {
    Ok(
        list_detailed(root, include, exclude, ListOptions::default())
            .await?
            .entries,
    )
}

/// Como [`list`], con opciones y con los avisos de lo que no se pudo leer.
pub async fn list_detailed(
    root: &Path,
    include: &[String],
    exclude: &[String],
    opts: ListOptions,
) -> Result<Listing> {
    let filter = PathFilter::new(include, exclude)?;
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || list_blocking(&root, &filter, opts)).await?
}

fn unix_mode(md: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(md.permissions().mode() & 0o7777)
    }
    #[cfg(not(unix))]
    {
        let _ = md;
        None
    }
}

fn mtime(md: &std::fs::Metadata) -> Option<i64> {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_secs()).ok())
}

fn unix_secs(t: std::io::Result<std::time::SystemTime>) -> Option<i64> {
    let t = t.ok()?;
    match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).ok(),
        Err(e) => i64::try_from(e.duration().as_secs()).ok().map(|s| -s),
    }
}

/// Names of users and groups, looked up once per listing.
#[derive(Default)]
struct Names {
    users: std::collections::HashMap<u32, Option<String>>,
    groups: std::collections::HashMap<u32, Option<String>>,
}

impl Names {
    #[cfg(unix)]
    fn user(&mut self, uid: u32) -> Option<String> {
        self.users
            .entry(uid)
            .or_insert_with(|| {
                nix::unistd::User::from_uid(nix::unistd::Uid::from_raw(uid))
                    .ok()
                    .flatten()
                    .map(|u| u.name)
            })
            .clone()
    }

    #[cfg(unix)]
    fn group(&mut self, gid: u32) -> Option<String> {
        self.groups
            .entry(gid)
            .or_insert_with(|| {
                nix::unistd::Group::from_gid(nix::unistd::Gid::from_raw(gid))
                    .ok()
                    .flatten()
                    .map(|g| g.name)
            })
            .clone()
    }
}

/// Every date, owner and group the local file system gives (SDD §12.3): `atime`, `ctime`
/// and `uid`/`gid` on Unix, creation time on macOS and Windows (and Linux file systems
/// that keep it).
fn file_stat(md: &std::fs::Metadata, names: &mut Names) -> FileStat {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (uid, gid) = (md.uid(), md.gid());
        FileStat {
            atime: Some(md.atime()),
            ctime: Some(md.ctime()),
            btime: unix_secs(md.created()),
            uid: Some(uid),
            gid: Some(gid),
            owner: names.user(uid),
            group: names.group(gid),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = names;
        FileStat {
            atime: unix_secs(md.accessed()),
            btime: unix_secs(md.created()),
            ..FileStat::default()
        }
    }
}

fn rel_string(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let mut parts = Vec::new();
    for c in rel.components() {
        parts.push(c.as_os_str().to_str()?);
    }
    Some(parts.join("/"))
}

fn list_blocking(root: &Path, filter: &PathFilter, opts: ListOptions) -> Result<Listing> {
    let ctx = root.display().to_string();
    let root_md = std::fs::metadata(root).map_err(|e| EngineError::from_io(&e, &ctx))?;
    let mut listing = Listing::default();
    let mut names = Names::default();

    if root_md.is_file() {
        // Una raíz que es un fichero se copia tal cual.
        let name = root
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| EngineError::InvalidInput(format!("invalid file name: {ctx}")))?;
        let path = root
            .to_str()
            .ok_or_else(|| EngineError::InvalidInput(format!("non UTF-8 path: {ctx}")))?;
        listing.entries.push(RemoteEntry {
            path: path.to_owned(),
            rel_path: name.to_owned(),
            size: root_md.len(),
            mtime: mtime(&root_md),
            mode: unix_mode(&root_md),
            kind: EntryKind::File,
            link_target: None,
            stat: file_stat(&root_md, &mut names),
        });
        return Ok(listing);
    }

    let walker = walkdir::WalkDir::new(root)
        .follow_links(opts.follow_symlinks)
        .min_depth(1)
        .into_iter()
        .filter_entry(|e| {
            // Poda de directorios excluidos.
            if e.file_type().is_dir() {
                rel_string(root, e.path()).is_none_or(|rel| !filter.is_excluded(&rel))
            } else {
                true
            }
        });

    for item in walker {
        let entry = match item {
            Ok(e) => e,
            Err(e) => {
                let path = e
                    .path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                if e.loop_ancestor().is_some() {
                    listing
                        .warnings
                        .push(format!("{path}: symlink loop, skipped"));
                } else {
                    listing.warnings.push(format!("{path}: {e}"));
                }
                continue;
            }
        };
        let Some(rel) = rel_string(root, entry.path()) else {
            listing.warnings.push(format!(
                "{}: non UTF-8 name, skipped",
                entry.path().display()
            ));
            continue;
        };
        if !filter.matches(&rel) {
            continue;
        }
        let Some(path) = entry.path().to_str().map(str::to_owned) else {
            continue;
        };
        let ft = entry.file_type();
        let md = match entry.metadata() {
            Ok(md) => md,
            Err(e) => {
                listing.warnings.push(format!("{rel}: {e}"));
                continue;
            }
        };
        let (kind, size, link_target) = if ft.is_symlink() {
            let target = match std::fs::read_link(entry.path()) {
                Ok(t) => t,
                Err(e) => {
                    listing.warnings.push(format!("{rel}: {e}"));
                    continue;
                }
            };
            let Some(target) = target.to_str().map(str::to_owned) else {
                listing
                    .warnings
                    .push(format!("{rel}: non UTF-8 symlink target, skipped"));
                continue;
            };
            (EntryKind::Symlink, target.len() as u64, Some(target))
        } else if ft.is_dir() {
            (EntryKind::Dir, 0, None)
        } else if ft.is_file() {
            (EntryKind::File, md.len(), None)
        } else {
            // Sockets, FIFOs y dispositivos: abrirlos podría bloquear.
            tracing::debug!(path = %rel, "skipping special file");
            continue;
        };
        listing.entries.push(RemoteEntry {
            path,
            rel_path: rel,
            size,
            mtime: mtime(&md),
            mode: unix_mode(&md),
            kind,
            link_target,
            stat: file_stat(&md, &mut names),
        });
    }
    listing.sort();
    Ok(listing)
}

/// Abre un fichero local para lectura asíncrona.
pub async fn open(path: &Path) -> Result<tokio::fs::File> {
    tokio::fs::File::open(path)
        .await
        .map_err(|e| EngineError::from_io(&e, &path.display().to_string()))
}

/// [`FileReader`] sobre el sistema de ficheros local.
#[derive(Debug, Clone, Default)]
pub struct LocalFs;

impl LocalFs {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl FileReader for LocalFs {
    async fn open_file(&self, path: &str) -> Result<Box<dyn AsyncRead + Unpin + Send>> {
        let file = open(&PathBuf::from(path)).await?;
        Ok(Box::new(file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{ArchiveOptions, spawn_streaming_zip, verify};
    use crate::common::{CancellationToken, NoProgress};
    use crate::files::copy_files_to_zip;

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        std::fs::create_dir_all(r.join("src/app")).unwrap();
        std::fs::create_dir_all(r.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(r.join("empty")).unwrap();
        std::fs::write(r.join("index.php"), b"<?php echo 1;").unwrap();
        std::fs::write(r.join("src/app/a.php"), b"a").unwrap();
        std::fs::write(r.join("src/app/b.js"), b"bb").unwrap();
        std::fs::write(r.join("debug.log"), b"log").unwrap();
        std::fs::write(r.join("node_modules/pkg/x.js"), b"x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("index.php", r.join("link.php")).unwrap();
        dir
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[tokio::test]
    async fn lists_with_globs() {
        let dir = tree();
        let all = list(dir.path(), &[], &s(&["node_modules", "*.log"]))
            .await
            .unwrap();
        let names: Vec<(&str, EntryKind)> =
            all.iter().map(|e| (e.rel_path.as_str(), e.kind)).collect();
        let mut expected = vec![
            ("empty", EntryKind::Dir),
            ("index.php", EntryKind::File),
            ("src", EntryKind::Dir),
            ("src/app", EntryKind::Dir),
            ("src/app/a.php", EntryKind::File),
            ("src/app/b.js", EntryKind::File),
        ];
        // Relative paths always use `/`, also on Windows.
        if cfg!(unix) {
            expected.insert(2, ("link.php", EntryKind::Symlink));
            let link = all.iter().find(|e| e.rel_path == "link.php").unwrap();
            assert_eq!(link.link_target.as_deref(), Some("index.php"));
        }
        assert_eq!(names, expected);
        let idx = all.iter().find(|e| e.rel_path == "index.php").unwrap();
        assert_eq!(idx.size, 13);
        assert!(idx.mtime.is_some());
        // Unix modes only exist on Unix.
        assert_eq!(idx.mode.is_some(), cfg!(unix));

        let php = list(dir.path(), &s(&["*.php"]), &[]).await.unwrap();
        let names: Vec<&str> = php.iter().map(|e| e.rel_path.as_str()).collect();
        let expected: &[&str] = if cfg!(unix) {
            &["index.php", "link.php", "src/app/a.php"]
        } else {
            &["index.php", "src/app/a.php"]
        };
        assert_eq!(names, expected);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn follow_symlinks_lists_target_as_file() {
        let dir = tree();
        let listing = list_detailed(
            dir.path(),
            &s(&["link.php"]),
            &[],
            ListOptions {
                follow_symlinks: true,
            },
        )
        .await
        .unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(listing.entries[0].kind, EntryKind::File);
        assert_eq!(listing.entries[0].size, 13);
    }

    #[tokio::test]
    async fn missing_root_is_not_found() {
        let err = list(Path::new("/definitely/not/here"), &[], &[])
            .await
            .unwrap_err();
        assert!(matches!(err, EngineError::NotFound(_)));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn copy_tree_to_zip_tolerates_vanished_files() {
        let dir = tree();
        let entries = list(dir.path(), &[], &s(&["node_modules"])).await.unwrap();
        // Desaparece un fichero entre el listado y la copia.
        std::fs::remove_file(dir.path().join("debug.log")).unwrap();
        // Y otro cambia de tamaño.
        std::fs::write(dir.path().join("src/app/b.js"), b"bbbbbb").unwrap();

        let out = tempfile::tempdir().unwrap();
        let zip_path = out.path().join("files.zip.partial");
        let (mut tx, handle) = spawn_streaming_zip(&zip_path, ArchiveOptions::default());
        let stats = copy_files_to_zip(
            &LocalFs::new(),
            &entries,
            &mut tx,
            "files/",
            &NoProgress,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        tx.add_bytes("manifest.json", bytes::Bytes::from_static(b"{}"))
            .await
            .unwrap();
        tx.finish().await.unwrap();
        let summary = handle.await.unwrap().unwrap();

        let symlinks = u64::from(cfg!(unix));
        assert_eq!(stats.files, 3, "{stats:?}");
        assert_eq!(stats.dirs, 3);
        assert_eq!(stats.symlinks, symlinks);
        assert_eq!(stats.warnings.len(), 2, "{:?}", stats.warnings);
        assert!(stats.warnings.iter().any(|w| w.rel_path == "debug.log"));
        assert!(stats.warnings.iter().any(|w| w.rel_path == "src/app/b.js"));
        assert_eq!(summary.entries.len() as u64, 7 + symlinks);

        let v = tokio::task::spawn_blocking(move || verify(&zip_path, &NoProgress))
            .await
            .unwrap()
            .unwrap();
        let names: Vec<&str> = v.entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"files/src/app/b.js"));
        assert!(names.contains(&"files/empty/"));
        assert!(!names.iter().any(|n| n.contains("debug.log")));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn copy_is_cancellable() {
        let dir = tree();
        let entries = list(dir.path(), &[], &[]).await.unwrap();
        let out = tempfile::tempdir().unwrap();
        let zip_path = out.path().join("files.zip.partial");
        let (mut tx, handle) = spawn_streaming_zip(&zip_path, ArchiveOptions::default());
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = copy_files_to_zip(&LocalFs, &entries, &mut tx, "files/", &NoProgress, &cancel)
            .await
            .unwrap_err();
        assert!(err.is_cancelled());
        drop(tx);
        assert!(handle.await.unwrap().unwrap_err().is_cancelled());
        assert!(!zip_path.exists());
    }
}
