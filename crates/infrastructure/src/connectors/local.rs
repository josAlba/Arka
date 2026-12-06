//! Files of this computer (`Access::Local`) over `arka_engines::local_fs`.

use std::path::PathBuf;
use std::sync::Arc;

use arka_application::dto::EntryKind;
use arka_application::ports::{
    AccessTestReport, AccessTester, ConnectorError, FileFilter, FileListing, FileSource,
    ListingObserver, RemoteEntry, ResolvedAccess,
};
use arka_domain::inventory::AccessKind;
use arka_domain::tasks::RemotePath;
use arka_engines::local_fs;
use arka_time::Timestamp;
use async_trait::async_trait;
use futures::io::AsyncRead;
use tokio_util::sync::CancellationToken;

use super::compat::TokioRead;
use super::errors::{map_engine_error, map_io_error};
use super::files::{IgnoreCollector, ScanBridge, cancellable, engine_filter, hooks, into_listing};

/// `FileSource` + `AccessTester` for [`AccessKind::Local`].
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalConnector;

impl LocalConnector {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

/// `/C:/Users/ana` (the [`RemotePath`] form of a Windows drive path) → `C:\Users\ana`.
/// `None` for any other path.
#[must_use]
pub fn drive_native(path: &str) -> Option<String> {
    let rest = path.strip_prefix('/')?;
    let bytes = rest.as_bytes();
    let drive = matches!(bytes, [letter, b':', ..] if letter.is_ascii_alphabetic());
    if !drive || !matches!(bytes.get(2), None | Some(b'/')) {
        return None;
    }
    let native = rest.replace('/', "\\");
    Some(if native.len() == 2 {
        format!("{native}\\")
    } else {
        native
    })
}

/// The path to hand to the file system: on Windows the drive form is turned into a native
/// path; anything else (and every path on Unix) is used as is.
#[must_use]
pub fn native_path(path: &str) -> PathBuf {
    if cfg!(windows)
        && let Some(native) = drive_native(path)
    {
        return PathBuf::from(native);
    }
    PathBuf::from(path)
}

/// Like [`native_path`], for reads of a copy: on Windows a run with its own VSS snapshot
/// (SDD §11.7, carried by `conn`) reads the file from that snapshot. Writes never use it.
#[must_use]
pub fn native_read_path(conn: &ResolvedAccess, path: &str) -> PathBuf {
    if cfg!(windows)
        && let Some(native) = drive_native(path)
    {
        return PathBuf::from(conn.snapshot_read_path(&native).unwrap_or(native));
    }
    PathBuf::from(path)
}

/// Windows: the drives that exist, as the folders of the root `/` (`/C:`, `/D:`…).
#[cfg(windows)]
fn drives() -> Vec<RemoteEntry> {
    (b'A'..=b'Z')
        .map(char::from)
        .filter(|letter| PathBuf::from(format!("{letter}:\\")).is_dir())
        .map(|letter| RemoteEntry {
            path: format!("/{letter}:"),
            relative: format!("{letter}:"),
            kind: EntryKind::Directory,
            size: 0,
            modified: None,
            mode: None,
            stat: arka_application::ports::FileStat::default(),
        })
        .collect()
}

/// Unix permissions of a file (`None` on Windows, which has ACLs instead).
fn unix_mode(meta: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode() & 0o7777)
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

/// `root` followed by `rest`, the native tail of a path below it (`\a\b.txt` on Windows),
/// with `/` as the separator.
fn below(root: &str, rest: &str) -> String {
    let rest = if cfg!(windows) {
        rest.replace('\\', "/")
    } else {
        rest.to_owned()
    };
    let rest = rest.trim_start_matches('/');
    if rest.is_empty() {
        root.to_owned()
    } else {
        join(root, rest)
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with(['/', '\\']) {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

impl LocalConnector {
    async fn list_with(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
        observer: Option<Arc<dyn ListingObserver>>,
    ) -> Result<FileListing, ConnectorError> {
        let (include, exclude, options) = engine_filter(filter);
        let read_root = native_read_path(conn, root.as_str());
        let ignore = IgnoreCollector::for_filter(filter);
        let progress = ScanBridge::sink(
            observer,
            Some((
                read_root.to_string_lossy().into_owned(),
                root.as_str().to_owned(),
            )),
        );
        let mut listing = cancellable(cancel, async {
            local_fs::list_walking(
                &read_root,
                &include,
                &exclude,
                options,
                hooks(IgnoreCollector::hook(ignore.as_ref()), progress),
            )
            .await
            .map_err(map_engine_error)
        })
        .await?;
        // The entries get the form of the listed root (`/C:/x/a.txt` on Windows, like
        // `read_dir`), not the native one; read from a snapshot, they keep the paths of the
        // source.
        let from = read_root.to_string_lossy().into_owned();
        for entry in &mut listing.entries {
            if let Some(rest) = entry.path.strip_prefix(&from) {
                entry.path = below(root.as_str(), rest);
            }
        }
        Ok(into_listing(listing, root.as_str(), ignore.as_ref()))
    }
}

#[async_trait]
impl FileSource for LocalConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Local
    }

    async fn list(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
    ) -> Result<FileListing, ConnectorError> {
        self.list_with(conn, root, filter, cancel, None).await
    }

    async fn list_observed(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
        observer: Arc<dyn ListingObserver>,
    ) -> Result<FileListing, ConnectorError> {
        self.list_with(conn, root, filter, cancel, Some(observer))
            .await
    }

    async fn read_dir(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError> {
        let dir = path.as_str();
        #[cfg(windows)]
        if path.is_root() {
            return Ok(drives());
        }
        let mut read = tokio::fs::read_dir(native_path(dir))
            .await
            .map_err(|e| map_io_error(&e, dir))?;
        let mut out = Vec::new();
        while let Some(item) = read.next_entry().await.map_err(|e| map_io_error(&e, dir))? {
            let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                tracing::debug!(dir, "skipping a non UTF-8 name");
                continue;
            };
            let file_type = item.file_type().await.map_err(|e| map_io_error(&e, dir))?;
            let kind = if file_type.is_symlink() {
                EntryKind::Symlink
            } else if file_type.is_dir() {
                EntryKind::Directory
            } else if file_type.is_file() {
                EntryKind::File
            } else {
                continue;
            };
            let meta = tokio::fs::symlink_metadata(item.path()).await.ok();
            out.push(RemoteEntry {
                path: join(dir, &name),
                relative: name,
                kind,
                size: meta
                    .as_ref()
                    .filter(|_| kind == EntryKind::File)
                    .map_or(0, std::fs::Metadata::len),
                modified: meta
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|m| Timestamp::try_from(m).ok()),
                mode: meta.as_ref().and_then(unix_mode),
                stat: arka_application::ports::FileStat::default(),
            });
        }
        out.sort_by(|a, b| a.relative.cmp(&b.relative));
        Ok(out)
    }

    async fn open(
        &self,
        conn: &ResolvedAccess,
        path: &str,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError> {
        let file = local_fs::open(&native_read_path(conn, path))
            .await
            .map_err(map_engine_error)?;
        Ok(Box::new(TokioRead(file)))
    }
}

#[async_trait]
impl AccessTester for LocalConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Local
    }

    /// This Mac is always reachable.
    async fn test(&self, _conn: &ResolvedAccess) -> Result<AccessTestReport, ConnectorError> {
        Ok(AccessTestReport {
            latency_ms: 0,
            server_version: None,
            host_key: None,
            authenticated: true,
            jump: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use arka_domain::inventory::{Access, Host};
    use arka_domain::shared::ServerId;
    use futures::{AsyncReadExt, StreamExt};

    use super::*;

    fn conn() -> ResolvedAccess {
        ResolvedAccess::new(
            ServerId::new(),
            Host::localhost(),
            Access::local(),
            Duration::from_secs(1),
            vec![],
        )
    }

    #[tokio::test]
    async fn lists_reads_and_opens_local_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("a.txt"), b"aaa").unwrap();
        std::fs::write(dir.path().join("sub/b.log"), b"b").unwrap();
        let root = RemotePath::new(dir.path().to_str().unwrap()).unwrap();
        let filter = FileFilter {
            include: vec![],
            exclude: vec![arka_domain::tasks::Glob::new("*.log").unwrap()],
            follow_symlinks: false,
            ignore: arka_domain::tasks::FileSelectionOptions::none(),
        };
        let entries: Vec<_> = LocalConnector
            .list(&conn(), &root, &filter, &CancellationToken::new())
            .await
            .unwrap()
            .entries
            .map(Result::unwrap)
            .collect()
            .await;
        let names: Vec<_> = entries.iter().map(|e| e.relative.as_str()).collect();
        assert_eq!(names, vec!["a.txt", "sub"]);
        // In the form of the root (`/C:/…/a.txt` on Windows), like `read_dir`.
        assert_eq!(entries[0].path, format!("{}/a.txt", root.as_str()));

        let level = LocalConnector.read_dir(&conn(), &root).await.unwrap();
        assert_eq!(level.len(), 2);
        assert_eq!(level[0].size, 3);
        assert_eq!(level[1].kind, EntryKind::Directory);

        let mut reader = LocalConnector
            .open(&conn(), &entries[0].path)
            .await
            .unwrap();
        let mut text = String::new();
        reader.read_to_string(&mut text).await.unwrap();
        assert_eq!(text, "aaa");

        let gone = LocalConnector
            .open(&conn(), &format!("{}/nope", root.as_str()))
            .await
            .err()
            .unwrap();
        assert!(gone.is_not_found());
    }

    #[test]
    fn drive_paths_become_native_paths() {
        assert_eq!(
            drive_native("/C:/Users/ana").as_deref(),
            Some(r"C:\Users\ana")
        );
        assert_eq!(drive_native("/d:").as_deref(), Some(r"d:\"));
        assert_eq!(drive_native("/var/www"), None);
        assert_eq!(drive_native("/C:x"), None);
        #[cfg(unix)]
        assert_eq!(native_path("/C:/x"), PathBuf::from("/C:/x"));
        #[cfg(windows)]
        assert_eq!(native_path("/C:/x"), PathBuf::from(r"C:\x"));
    }

    /// Unreadable folders and files of a real tree are warnings of the listing, which still
    /// returns everything else (they used to be dropped silently).
    #[cfg(unix)]
    #[tokio::test]
    async fn unreadable_folders_are_listing_warnings() {
        use std::os::unix::fs::PermissionsExt;

        use arka_application::ports::ConnectorErrorKind;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"a").unwrap();
        let private = dir.path().join("private");
        std::fs::create_dir(&private).unwrap();
        std::fs::write(private.join("secret.txt"), b"s").unwrap();
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&private).is_ok() {
            // Running as root (a container): permissions do not apply.
            std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700)).unwrap();
            return;
        }
        let root = RemotePath::new(dir.path().to_str().unwrap()).unwrap();
        let filter = FileFilter {
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            ignore: arka_domain::tasks::FileSelectionOptions::none(),
        };
        let items: Vec<_> = LocalConnector
            .list(&conn(), &root, &filter, &CancellationToken::new())
            .await
            .unwrap()
            .entries
            .collect()
            .await;
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700)).unwrap();
        let names: Vec<_> = items
            .iter()
            .filter_map(|i| i.as_ref().ok())
            .map(|e| e.relative.as_str())
            .collect();
        assert!(names.contains(&"a.txt"), "{names:?}");
        let warnings: Vec<_> = items.iter().filter_map(|i| i.as_ref().err()).collect();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].kind, ConnectorErrorKind::PermissionDenied);
    }

    #[tokio::test]
    async fn listing_honours_cancellation() {
        let token = CancellationToken::new();
        token.cancel();
        let root = RemotePath::new("/").unwrap();
        let filter = FileFilter {
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            ignore: arka_domain::tasks::FileSelectionOptions::none(),
        };
        let err = LocalConnector
            .list(&conn(), &root, &filter, &token)
            .await
            .err()
            .unwrap();
        assert!(err.is_cancelled());
    }
}
