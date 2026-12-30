//! Helpers shared by the file connectors (SFTP, FTP and local).

use std::sync::{Arc, Mutex, PoisonError};

use arka_application::dto::EntryKind;
use arka_application::ignore::{IgnoreFileLoad, IgnoreTracker};
use arka_application::ports::{
    ConnectorError, ConnectorErrorKind, EntryStream, FileFilter, FileListing, FileStat,
    IgnoreReport, ListingObserver, ListingProgress, RemoteEntry,
};
use arka_domain::tasks::{FileSelectionOptions, IgnoreRules};
use arka_engines::{
    EntryKind as EngineKind, IgnoreFileContent, IgnoreHook, ListHooks, ListOptions, Listing,
    RemoteEntry as EngineEntry, ScanProgress, ScanSink,
};
use futures::StreamExt;
use sha2::Digest;
use tokio_util::sync::CancellationToken;

/// The ignore files of a listing (SDD §6.3.2): the hook the engines call while they walk,
/// over the rules of the application ([`IgnoreTracker`]).
pub(crate) struct IgnoreCollector {
    options: FileSelectionOptions,
    names: Vec<String>,
    tracker: Mutex<IgnoreTracker>,
}

impl IgnoreCollector {
    /// `None` when the filter reads no ignore file.
    pub(crate) fn for_filter(filter: &FileFilter) -> Option<Arc<Self>> {
        filter.ignore.any().then(|| {
            let tracker = IgnoreTracker::new(filter.ignore);
            Arc::new(Self {
                options: filter.ignore,
                names: tracker.file_names().to_vec(),
                tracker: Mutex::new(tracker),
            })
        })
    }

    fn tracker(&self) -> std::sync::MutexGuard<'_, IgnoreTracker> {
        self.tracker.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the ignore files did.
    pub(crate) fn report(&self) -> IgnoreReport {
        self.tracker().clone().into_report()
    }

    /// The hook for a (new) walk: what an earlier, interrupted walk found is forgotten.
    pub(crate) fn restart(self: &Arc<Self>) -> Arc<dyn IgnoreHook> {
        *self.tracker() = IgnoreTracker::new(self.options);
        Arc::clone(self) as Arc<dyn IgnoreHook>
    }

    /// The hook for the engines.
    pub(crate) fn hook(collector: Option<&Arc<Self>>) -> Option<Arc<dyn IgnoreHook>> {
        collector.map(|c| Arc::clone(c) as Arc<dyn IgnoreHook>)
    }
}

impl IgnoreHook for IgnoreCollector {
    fn file_names(&self) -> &[String] {
        &self.names
    }

    fn max_bytes(&self) -> u64 {
        IgnoreRules::MAX_BYTES as u64
    }

    fn load(&self, dir: &str, name: &str, content: IgnoreFileContent) {
        let load = match content {
            IgnoreFileContent::Bytes(bytes) => {
                let sha256 = sha2::Sha256::digest(&bytes)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                IgnoreFileLoad::Read {
                    bytes,
                    sha256: Some(sha256),
                }
            }
            IgnoreFileContent::TooLarge(size) => IgnoreFileLoad::TooLarge(size),
            IgnoreFileContent::Unreadable(why) => IgnoreFileLoad::Unreadable(why),
        };
        self.tracker().load(dir, name, load);
    }

    fn ignored(&self, rel: &str, is_dir: bool, size: u64) -> bool {
        self.tracker().check(rel, is_dir, size)
    }
}

/// The progress of a walk of the engines, told to the observer of the port. `rename`
/// shows a folder read through another path (a local snapshot) with the path of the source.
pub(crate) struct ScanBridge {
    observer: Arc<dyn ListingObserver>,
    rename: Option<(String, String)>,
}

impl ScanBridge {
    pub(crate) fn sink(
        observer: Option<Arc<dyn ListingObserver>>,
        rename: Option<(String, String)>,
    ) -> Option<Arc<dyn ScanSink>> {
        observer.map(|observer| Arc::new(Self { observer, rename }) as Arc<dyn ScanSink>)
    }
}

impl ScanSink for ScanBridge {
    fn scanned(&self, progress: &ScanProgress) {
        let current_dir = match &self.rename {
            Some((from, to)) => match progress.current_dir.strip_prefix(from.as_str()) {
                Some(rest) => format!("{}{}", to.trim_end_matches('/'), rest.replace('\\', "/")),
                None => progress.current_dir.clone(),
            },
            None => progress.current_dir.clone(),
        };
        self.observer.listed(&ListingProgress {
            dirs: progress.dirs,
            files: progress.files,
            bytes: progress.bytes,
            current_dir,
        });
    }
}

/// The hooks of a walk: the ignore files and the progress.
pub(crate) fn hooks(
    ignore: Option<Arc<dyn IgnoreHook>>,
    progress: Option<Arc<dyn ScanSink>>,
) -> ListHooks {
    ListHooks { ignore, progress }
}

/// A listing of the engines as the port answers it, with what the ignore files did.
pub(crate) fn into_listing(
    listing: Listing,
    root: &str,
    ignore: Option<&Arc<IgnoreCollector>>,
) -> FileListing {
    FileListing {
        entries: into_stream(listing, root),
        ignore: ignore.map(|c| c.report()).unwrap_or_default(),
    }
}

/// Glob patterns and options for the engines.
pub(crate) fn engine_filter(filter: &FileFilter) -> (Vec<String>, Vec<String>, ListOptions) {
    let patterns = |globs: &[arka_domain::tasks::Glob]| {
        globs
            .iter()
            .map(|g| g.as_str().to_owned())
            .collect::<Vec<_>>()
    };
    (
        patterns(&filter.include),
        patterns(&filter.exclude),
        ListOptions {
            follow_symlinks: filter.follow_symlinks,
        },
    )
}

/// Excludes everything below the first level: `*` never crosses `/`, so `*/*` matches the
/// second level, which is pruned (one level of `read_dir`).
pub(crate) fn one_level() -> Vec<String> {
    vec!["*/*".to_owned()]
}

/// A unix time with its nanoseconds when the source gives them.
fn unix_time(seconds: Option<i64>, nanos: Option<u32>) -> Option<arka_time::Timestamp> {
    let seconds = seconds?;
    arka_time::from_unix(seconds, i32::try_from(nanos.unwrap_or(0)).unwrap_or(0))
}

pub(crate) fn to_port_entry(e: EngineEntry) -> RemoteEntry {
    RemoteEntry {
        path: e.path,
        relative: e.rel_path,
        kind: match e.kind {
            EngineKind::File => EntryKind::File,
            EngineKind::Dir => EntryKind::Directory,
            EngineKind::Symlink => EntryKind::Symlink,
        },
        size: e.size,
        modified: unix_time(e.mtime, e.stat.mtime_nsec),
        mode: e.mode,
        stat: FileStat {
            accessed: e.stat.atime.and_then(arka_time::from_unix_seconds),
            changed: unix_time(e.stat.ctime, e.stat.ctime_nsec),
            created: e.stat.btime.and_then(arka_time::from_unix_seconds),
            uid: e.stat.uid,
            gid: e.stat.gid,
            owner: e.stat.owner,
            group: e.stat.group,
            symlink_target: e.link_target,
            mode: e.mode,
            inode: e.stat.ino,
            device: e.stat.dev,
        },
    }
}

/// A listing warning of the engines (`<path>: <reason>`) as the error item the port expects
/// (`FileSource::list`): `PermissionDenied`, `NotFound` or `InvalidInput`.
pub(crate) fn listing_warning(warning: String) -> ConnectorError {
    let lower = warning.to_lowercase();
    let kind = if lower.contains("permission denied")
        || lower.contains("access is denied")
        || lower.contains("os error 13")
        || lower.contains("os error 5)")
    {
        ConnectorErrorKind::PermissionDenied
    } else if lower.contains("no such file")
        || lower.contains("not found")
        || lower.contains("cannot find")
    {
        ConnectorErrorKind::NotFound
    } else {
        ConnectorErrorKind::InvalidInput
    };
    ConnectorError::new(kind, warning)
}

/// Turns the entries into a stream, followed by the listing warnings as error items (the
/// pipeline counts them as warnings of the version).
pub(crate) fn into_stream(listing: Listing, root: &str) -> EntryStream {
    for warning in &listing.warnings {
        tracing::warn!(root, warning = %warning, "listing warning");
    }
    let entries = listing.entries.into_iter().map(|e| Ok(to_port_entry(e)));
    let warnings = listing
        .warnings
        .into_iter()
        .map(|w| Err(listing_warning(w)));
    futures::stream::iter(entries.chain(warnings)).boxed()
}

/// Races `fut` against the cancellation token.
pub(crate) async fn cancellable<T>(
    cancel: &CancellationToken,
    fut: impl Future<Output = Result<T, ConnectorError>>,
) -> Result<T, ConnectorError> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(ConnectorError::cancelled()),
        res = fut => res,
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::tasks::Glob;

    use super::*;

    #[test]
    fn converts_entries_and_filters() {
        let entry = to_port_entry(EngineEntry {
            path: "/srv/a/b.txt".into(),
            rel_path: "a/b.txt".into(),
            size: 3,
            mtime: Some(1_764_126_900),
            mode: Some(0o644),
            kind: EngineKind::File,
            link_target: None,
            stat: arka_engines::FileStat {
                uid: Some(501),
                btime: Some(1_764_000_000),
                ..arka_engines::FileStat::default()
            },
        });
        assert_eq!(entry.stat.uid, Some(501));
        assert_eq!(entry.stat.created.unwrap().as_second(), 1_764_000_000);
        assert_eq!(entry.relative, "a/b.txt");
        assert_eq!(entry.kind, EntryKind::File);
        assert_eq!(entry.modified.unwrap().as_second(), 1_764_126_900);

        let filter = FileFilter {
            include: vec![Glob::new("*.php").unwrap()],
            exclude: vec![Glob::new("cache/**").unwrap()],
            follow_symlinks: true,
            ignore: arka_domain::tasks::FileSelectionOptions::none(),
        };
        let (inc, exc, opts) = engine_filter(&filter);
        assert_eq!(inc, vec!["*.php".to_owned()]);
        assert_eq!(exc, vec!["cache/**".to_owned()]);
        assert!(opts.follow_symlinks);
    }

    #[tokio::test]
    async fn listing_warnings_follow_the_entries() {
        let listing = Listing {
            entries: vec![EngineEntry {
                path: "/srv/a.txt".into(),
                rel_path: "a.txt".into(),
                size: 1,
                mtime: None,
                mode: None,
                kind: EngineKind::File,
                link_target: None,
                stat: arka_engines::FileStat::default(),
            }],
            warnings: vec![
                "/srv/private: IO error: Permission denied (os error 13)".into(),
                r"C:\srv\x: Access is denied. (os error 5)".into(),
                "/srv/gone: No such file or directory (os error 2)".into(),
                "/srv/loop: symlink loop, skipped".into(),
            ],
        };
        let items: Vec<_> = into_stream(listing, "/srv").collect().await;
        assert!(items[0].is_ok());
        let kinds: Vec<_> = items[1..]
            .iter()
            .map(|i| i.as_ref().unwrap_err().kind)
            .collect();
        assert_eq!(
            kinds,
            vec![
                ConnectorErrorKind::PermissionDenied,
                ConnectorErrorKind::PermissionDenied,
                ConnectorErrorKind::NotFound,
                ConnectorErrorKind::InvalidInput,
            ]
        );
    }
}
