//! Helpers shared by the file connectors (SFTP and local).

use arka_application::dto::EntryKind;
use arka_application::ports::{
    ConnectorError, ConnectorErrorKind, EntryStream, FileFilter, FileStat, RemoteEntry,
};
use arka_engines::{EntryKind as EngineKind, ListOptions, Listing, RemoteEntry as EngineEntry};
use chrono::{DateTime, Utc};
use futures::StreamExt;
use tokio_util::sync::CancellationToken;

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
        modified: e.mtime.and_then(|s| DateTime::<Utc>::from_timestamp(s, 0)),
        mode: e.mode,
        stat: FileStat {
            accessed: e
                .stat
                .atime
                .and_then(|s| DateTime::<Utc>::from_timestamp(s, 0)),
            changed: e
                .stat
                .ctime
                .and_then(|s| DateTime::<Utc>::from_timestamp(s, 0)),
            created: e
                .stat
                .btime
                .and_then(|s| DateTime::<Utc>::from_timestamp(s, 0)),
            uid: e.stat.uid,
            gid: e.stat.gid,
            owner: e.stat.owner,
            group: e.stat.group,
            symlink_target: e.link_target,
            mode: e.mode,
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
        assert_eq!(entry.stat.created.unwrap().timestamp(), 1_764_000_000);
        assert_eq!(entry.relative, "a/b.txt");
        assert_eq!(entry.kind, EntryKind::File);
        assert_eq!(entry.modified.unwrap().timestamp(), 1_764_126_900);

        let filter = FileFilter {
            include: vec![Glob::new("*.php").unwrap()],
            exclude: vec![Glob::new("cache/**").unwrap()],
            follow_symlinks: true,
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
