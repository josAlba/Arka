//! Fuente de ficheros local (este Mac): `walkdir` + `globset` y `tokio::fs`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use tokio::io::AsyncRead;

use crate::common::{EngineError, Result};
use crate::files::{
    EntryKind, FileReader, FileStat, IgnoreFileContent, IgnoreHook, ListHooks, ListOptions,
    Listing, PathFilter, RemoteEntry, ScanMeter, ScanSink, ignore_files_in,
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
    list_ignoring(root, include, exclude, opts, None).await
}

/// Like [`list_detailed`], applying the ignore files of the tree (SDD §6.3.2).
pub async fn list_ignoring(
    root: &Path,
    include: &[String],
    exclude: &[String],
    opts: ListOptions,
    ignore: Option<Arc<dyn IgnoreHook>>,
) -> Result<Listing> {
    list_walking(root, include, exclude, opts, ListHooks::ignoring(ignore)).await
}

/// Like [`list_ignoring`], reporting what it finds to `hooks.progress` while it walks.
pub async fn list_walking(
    root: &Path,
    include: &[String],
    exclude: &[String],
    opts: ListOptions,
    hooks: ListHooks,
) -> Result<Listing> {
    let filter = PathFilter::new(include, exclude)?;
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || {
        list_blocking(
            &root,
            &filter,
            opts,
            hooks.ignore.as_deref(),
            hooks.progress.as_deref(),
        )
    })
    .await?
}

/// Reads the ignore files of `dir` (relative path `rel_dir`) into the hook.
fn load_ignore_files(hook: &dyn IgnoreHook, dir: &Path, rel_dir: &str) {
    let names = ignore_files_in(hook, |name| {
        std::fs::metadata(dir.join(name)).is_ok_and(|m| m.is_file())
    });
    for name in names {
        let path = dir.join(name);
        let content = match std::fs::metadata(&path) {
            Ok(md) if md.len() > hook.max_bytes() => IgnoreFileContent::TooLarge(md.len()),
            Ok(_) => {
                let mut bytes = Vec::new();
                match std::fs::File::open(&path)
                    .and_then(|f| f.take(hook.max_bytes() + 1).read_to_end(&mut bytes))
                {
                    Ok(n) if n as u64 > hook.max_bytes() => IgnoreFileContent::TooLarge(n as u64),
                    Ok(_) => IgnoreFileContent::Bytes(bytes),
                    Err(e) => IgnoreFileContent::Unreadable(e.to_string()),
                }
            }
            Err(e) => IgnoreFileContent::Unreadable(e.to_string()),
        };
        hook.load(rel_dir, name, content);
    }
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

/// Names of users and groups, looked up once per listing (Unix only: Windows has no uids).
#[derive(Default)]
#[cfg_attr(not(unix), allow(dead_code))]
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
            mtime_nsec: u32::try_from(md.mtime_nsec()).ok(),
            ctime_nsec: u32::try_from(md.ctime_nsec()).ok(),
            uid: Some(uid),
            gid: Some(gid),
            owner: names.user(uid),
            group: names.group(gid),
            ino: Some(md.ino()),
            dev: Some(md.dev()),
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

fn list_blocking(
    root: &Path,
    filter: &PathFilter,
    opts: ListOptions,
    ignore: Option<&dyn IgnoreHook>,
    progress: Option<&dyn ScanSink>,
) -> Result<Listing> {
    let ctx = root.display().to_string();
    // Read by the pruning closure of the walker and by the loop.
    let meter = std::cell::RefCell::new(ScanMeter::new(progress));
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

    meter.borrow_mut().enter(&ctx);
    if let Some(hook) = ignore {
        load_ignore_files(hook, root, "");
    }
    let walker = walkdir::WalkDir::new(root)
        .follow_links(opts.follow_symlinks)
        .min_depth(1)
        .into_iter()
        .filter_entry(|e| {
            // Poda de directorios excluidos (por la tarea o por un `.arkaignore`); los
            // `.arkaignore` de una carpeta se leen antes de recorrerla.
            if !e.file_type().is_dir() {
                return true;
            }
            let Some(rel) = rel_string(root, e.path()) else {
                return true;
            };
            if filter.is_excluded(&rel) {
                return false;
            }
            if let Some(hook) = ignore {
                if hook.ignored(&rel, true, 0) {
                    return false;
                }
                load_ignore_files(hook, e.path(), &rel);
            }
            meter.borrow_mut().enter(&e.path().display().to_string());
            true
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
        if let Some(hook) = ignore
            && !entry.file_type().is_dir()
            && hook.ignored(&rel, false, entry.metadata().map_or(0, |m| m.len()))
        {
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
        meter.borrow_mut().entry(kind, size);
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
    meter.borrow_mut().finish();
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

    /// A hook that ignores the names listed (one per line) in each `.arkaignore` of a folder
    /// and records the order of the calls.
    #[derive(Default)]
    struct NamesHook {
        names: Vec<String>,
        rules: std::sync::Mutex<Vec<(String, String)>>,
        calls: std::sync::Mutex<Vec<String>>,
    }

    impl IgnoreHook for NamesHook {
        fn file_names(&self) -> &[String] {
            &self.names
        }

        fn max_bytes(&self) -> u64 {
            16
        }

        fn load(&self, dir: &str, name: &str, content: IgnoreFileContent) {
            self.calls
                .lock()
                .unwrap()
                .push(format!("load {dir}/{name}"));
            if let IgnoreFileContent::Bytes(bytes) = content {
                for line in String::from_utf8_lossy(&bytes).lines() {
                    self.rules
                        .lock()
                        .unwrap()
                        .push((dir.to_owned(), line.to_owned()));
                }
            } else {
                self.calls
                    .lock()
                    .unwrap()
                    .push(format!("skip {dir}/{name}"));
            }
        }

        fn ignored(&self, rel: &str, _is_dir: bool, _size: u64) -> bool {
            self.calls.lock().unwrap().push(format!("ask {rel}"));
            let name = rel.rsplit('/').next().unwrap_or(rel);
            self.rules.lock().unwrap().iter().any(|(dir, rule)| {
                (dir.is_empty() || rel.starts_with(&format!("{dir}/"))) && rule == name
            })
        }
    }

    /// Records every report of a walk.
    #[derive(Default)]
    struct Reports(std::sync::Mutex<Vec<crate::files::ScanProgress>>);

    impl crate::files::ScanSink for Reports {
        fn scanned(&self, progress: &crate::files::ScanProgress) {
            self.0.lock().unwrap().push(progress.clone());
        }
    }

    #[tokio::test]
    async fn a_walk_reports_what_it_finds() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for d in 0..40 {
            let sub = root.join(format!("d{d:02}/inner"));
            std::fs::create_dir_all(&sub).unwrap();
            for f in 0..10 {
                std::fs::write(sub.join(format!("f{f}.txt")), [b'x'; 7]).unwrap();
            }
        }
        std::fs::write(root.join("skip.log"), "no").unwrap();
        let reports = Arc::new(Reports::default());
        let listing = list_walking(
            root,
            &[],
            &["*.log".to_owned()],
            ListOptions::default(),
            ListHooks {
                ignore: None,
                progress: Some(reports.clone()),
            },
        )
        .await
        .unwrap();
        let reports = reports.0.lock().unwrap();
        assert!(!reports.is_empty());
        let last = reports.last().unwrap();
        assert_eq!(last.files, 400);
        assert_eq!(last.bytes, 400 * 7);
        assert_eq!(last.dirs, 81, "the root and 80 folders");
        assert_eq!(listing.total_bytes(), last.bytes);
        assert!(reports.windows(2).all(|w| w[0].files <= w[1].files));
    }

    #[tokio::test]
    async fn ignore_files_are_read_first_and_excluded_folders_not_descended() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("cache/deep")).unwrap();
        std::fs::create_dir_all(root.join("web")).unwrap();
        std::fs::write(root.join(".arkaignore"), "cache\nx.log\n").unwrap();
        std::fs::write(root.join("x.log"), "x").unwrap();
        std::fs::write(root.join("cache/deep/a"), "a").unwrap();
        std::fs::write(root.join("web/.arkaignore"), "b.txt\nlong-line-over-16\n").unwrap();
        std::fs::write(root.join("web/b.txt"), "b").unwrap();
        std::fs::write(root.join("web/c.txt"), "c").unwrap();
        let hook = Arc::new(NamesHook {
            names: vec![".arkaignore".into()],
            ..NamesHook::default()
        });
        let listing = list_ignoring(root, &[], &[], ListOptions::default(), Some(hook.clone()))
            .await
            .unwrap();
        let rels: Vec<_> = listing
            .entries
            .iter()
            .map(|e| e.rel_path.as_str())
            .collect();
        // `web/.arkaignore` is too large for the hook (16 bytes): skipped, so `b.txt` stays.
        assert_eq!(
            rels,
            vec![
                ".arkaignore",
                "web",
                "web/.arkaignore",
                "web/b.txt",
                "web/c.txt"
            ]
        );
        let calls = hook.calls.lock().unwrap().clone();
        assert_eq!(calls.first().map(String::as_str), Some("load /.arkaignore"));
        assert!(
            calls.contains(&"skip web/.arkaignore".to_owned()),
            "{calls:?}"
        );
        assert!(calls.contains(&"ask cache".to_owned()));
        assert!(
            !calls.iter().any(|c| c.contains("cache/")),
            "an excluded folder is not descended: {calls:?}"
        );
        // The folder's ignore file is read before anything inside it is asked about.
        let load = calls
            .iter()
            .position(|c| c == "load web/.arkaignore")
            .unwrap();
        let ask = calls.iter().position(|c| c == "ask web/b.txt").unwrap();
        assert!(load < ask);
        // Without a hook, everything.
        let all = list_detailed(root, &[], &[], ListOptions::default())
            .await
            .unwrap();
        assert!(all.entries.iter().any(|e| e.rel_path == "cache/deep/a"));
    }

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
        // Unix modes only exist on Unix; local times carry nanoseconds (ADR-013 §9).
        assert_eq!(idx.mode.is_some(), cfg!(unix));
        #[cfg(unix)]
        assert!(idx.stat.mtime_nsec.is_some());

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

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_absolute_symlink_is_left_out_and_the_version_restores() {
        let dir = tree();
        std::os::unix::fs::symlink("/etc/nginx/sites-enabled/x", dir.path().join("abs-link"))
            .unwrap();
        let entries = list(dir.path(), &[], &s(&["node_modules", "*.log"]))
            .await
            .unwrap();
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
        let _ = handle.await.unwrap().unwrap();
        assert!(
            stats.warnings.iter().any(|w| w.rel_path == "abs-link"),
            "{:?}",
            stats.warnings
        );
        // The archive is readable (the rejected link is not in it).
        let v = tokio::task::spawn_blocking(move || verify(&zip_path, &NoProgress))
            .await
            .unwrap()
            .unwrap();
        assert!(!v.entries.iter().any(|e| e.name.contains("abs-link")));
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_name_with_a_backslash_makes_the_round_trip() {
        let dir = tree();
        std::fs::write(dir.path().join("a\\b.txt"), b"backslash").unwrap();
        let entries = list(dir.path(), &[], &s(&["node_modules", "*.log"]))
            .await
            .unwrap();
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
        assert!(stats.warnings.is_empty(), "{:?}", stats.warnings);
        tx.finish().await.unwrap();
        handle.await.unwrap().unwrap();
        let reader = crate::archive::ZipReader::open(&zip_path).await.unwrap();
        let entry = reader
            .entries()
            .iter()
            .find(|e| e.path == "files/a\\b.txt")
            .unwrap();
        let mut bytes = Vec::new();
        let mut data = reader.open_entry(entry.index).unwrap();
        tokio::io::AsyncReadExt::read_to_end(&mut data, &mut bytes)
            .await
            .unwrap();
        assert_eq!(bytes, b"backslash");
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
