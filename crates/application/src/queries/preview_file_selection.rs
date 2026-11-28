//! `PreviewFileSelection`: files and bytes that a set of globs selects under a root (live,
//! through the `FileSource` of the access), for the plan wizard; and what the ignore files of
//! the source exclude, with the rule of each excluded entry of the first levels (SDD §6.3.2).

use std::sync::Arc;

use arka_domain::DomainError;
use arka_domain::inventory::AccessKind;
use arka_domain::shared::ServerId;
use arka_domain::tasks::{BackupOptions, FileSelectionOptions, Glob, RemotePath};
use async_trait::async_trait;
use futures::StreamExt;
use tokio_util::sync::CancellationToken;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::{
    AccessKindDto, EntryKind, FileSelectionPreviewDto, IgnoreFileDto, IgnoreWarningDto,
    IgnoredEntryDto,
};
use crate::error::AppError;
use crate::ports::{
    ConnectorErrorKind, ConnectorRegistry, FileFilter, FileListing, FileSource, IgnoreReport,
    ResolvedAccess, SecretStore, ServerRepository,
};
use crate::support::{load_server, parse_id, resolve_access};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewFileSelection {
    pub server_id: String,
    pub access: AccessKindDto,
    pub root: String,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub include: Vec<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub exclude: Vec<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub follow_symlinks: bool,
    /// Apply the `.arkaignore` files of the source (on by default).
    #[cfg_attr(feature = "ipc", serde(default = "default_true"))]
    pub respect_arkaignore: bool,
    /// Apply its `.gitignore` files too.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub respect_gitignore: bool,
}

#[cfg(feature = "ipc")]
const fn default_true() -> bool {
    true
}

impl PreviewFileSelection {
    /// Entries listed at most (per listing).
    pub const MAX_ENTRIES: u64 = 200_000;
    /// Paths returned in `sample`.
    pub const SAMPLE: usize = 20;

    fn globs(patterns: &[String]) -> Result<Vec<Glob>, AppError> {
        Ok(patterns
            .iter()
            .map(Glob::new)
            .collect::<Result<_, DomainError>>()?)
    }
}

impl Query for PreviewFileSelection {
    type Output = FileSelectionPreviewDto;
    const NAME: &'static str = "PreviewFileSelection";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        RemotePath::new(&self.root)?;
        Self::globs(&self.include)?;
        Self::globs(&self.exclude).map(drop)
    }
}

pub struct PreviewFileSelectionHandler {
    servers: Arc<dyn ServerRepository>,
    secrets: Arc<dyn SecretStore>,
    connectors: Arc<ConnectorRegistry>,
}

impl PreviewFileSelectionHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            secrets: ctx.secrets.clone(),
            connectors: ctx.connectors.clone(),
        }
    }
}

/// Files, bytes, a sample, whether the listing was cut and what the ignore files did.
struct Tally {
    files: u64,
    bytes: u64,
    sample: Vec<String>,
    truncated: bool,
    ignore: IgnoreReport,
}

async fn tally(
    source: &dyn FileSource,
    conn: &ResolvedAccess,
    root: &RemotePath,
    filter: &FileFilter,
) -> Result<Tally, AppError> {
    let cancel = CancellationToken::new();
    let FileListing {
        mut entries,
        ignore,
    } = source.list(conn, root, filter, &cancel).await?;
    let mut t = Tally {
        files: 0,
        bytes: 0,
        sample: Vec::new(),
        truncated: false,
        ignore,
    };
    let mut seen = 0u64;
    while let Some(entry) = entries.next().await {
        let entry = match entry {
            Ok(entry) => entry,
            // A path the listing could not read: the preview counts what it can see.
            Err(e)
                if matches!(
                    e.kind,
                    ConnectorErrorKind::PermissionDenied
                        | ConnectorErrorKind::NotFound
                        | ConnectorErrorKind::InvalidInput
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        seen += 1;
        if seen > PreviewFileSelection::MAX_ENTRIES {
            t.truncated = true;
            cancel.cancel();
            break;
        }
        if entry.kind != EntryKind::File {
            continue;
        }
        t.files += 1;
        t.bytes = t.bytes.saturating_add(entry.size);
        if t.sample.len() < PreviewFileSelection::SAMPLE {
            t.sample.push(entry.relative);
        }
    }
    Ok(t)
}

#[async_trait]
impl QueryHandler<PreviewFileSelection> for PreviewFileSelectionHandler {
    async fn handle(
        &self,
        query: PreviewFileSelection,
    ) -> Result<FileSelectionPreviewDto, AppError> {
        let id: ServerId = parse_id(&query.server_id)?;
        let kind: AccessKind = query.access.into();
        let server = load_server(&*self.servers, id).await?;
        let access = server
            .access(kind)
            .ok_or(DomainError::AccessNotFound(kind.as_str()))?;
        let conn = resolve_access(
            &*self.secrets,
            id,
            server.host(),
            access,
            BackupOptions::default().connect_timeout(),
        )
        .await?;
        let source = self.connectors.file_source(kind)?;
        let root = RemotePath::new(&query.root)?;
        let selected = FileFilter {
            include: PreviewFileSelection::globs(&query.include)?,
            exclude: PreviewFileSelection::globs(&query.exclude)?,
            follow_symlinks: query.follow_symlinks,
            ignore: FileSelectionOptions::new(query.respect_arkaignore, query.respect_gitignore),
        };
        let everything = FileFilter {
            include: vec![],
            exclude: vec![],
            follow_symlinks: query.follow_symlinks,
            ignore: FileSelectionOptions::none(),
        };
        let picked = tally(&*source, &conn, &root, &selected).await?;
        let all = tally(&*source, &conn, &root, &everything).await?;
        let ignore = picked.ignore;
        let absolute = |rel: &str| absolute(&root, rel);
        Ok(FileSelectionPreviewDto {
            files: picked.files,
            bytes: picked.bytes,
            total_files: all.files,
            total_bytes: all.bytes,
            sample: picked.sample,
            truncated: picked.truncated || all.truncated,
            ignore_files: ignore
                .files
                .iter()
                .map(|f| IgnoreFileDto {
                    path: absolute(&f.path),
                    dir: absolute(f.path.rsplit_once('/').map_or("", |(dir, _)| dir)),
                    rules: u32::try_from(f.rules.len()).unwrap_or(u32::MAX),
                })
                .collect(),
            ignored_files: ignore.ignored_files,
            ignored_bytes: ignore.ignored_bytes,
            ignored_dirs: ignore.ignored_dirs,
            ignored: ignore
                .excluded
                .iter()
                .map(|e| IgnoredEntryDto {
                    path: e.path.clone(),
                    is_dir: e.is_dir,
                    size: e.size,
                    file: absolute(&e.file),
                    line: e.line,
                    pattern: e.pattern.clone(),
                })
                .collect(),
            ignore_warnings: ignore
                .warnings
                .iter()
                .map(|w| IgnoreWarningDto {
                    file: absolute(&w.file),
                    line: w.line,
                    message: w.message.clone(),
                })
                .collect(),
        })
    }
}

/// `rel` (relative to `root`, `""` = the root itself) as an absolute path.
fn absolute(root: &RemotePath, rel: &str) -> String {
    match (root.as_str().trim_end_matches('/'), rel) {
        ("", "") => "/".to_owned(),
        (r, "") => r.to_owned(),
        (r, rel) => format!("{r}/{rel}"),
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{FINGERPRINT, TestEnv, sftp_access};

    /// SDD §6.3.2: the preview lists the ignore files and explains each excluded entry of the
    /// first levels with its rule; `.gitignore` counts only when asked; a `!` never undoes a
    /// task exclusion.
    #[test]
    fn explains_what_the_ignore_files_exclude() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![sftp_access(Some(FINGERPRINT))]);
        env.secrets.insert("arka/web-01/sftp", "pw");
        env.files
            .add_file("/var/www/.arkaignore", b"cache/\n*.log\n!keep.log\n");
        env.files
            .add_file("/var/www/.gitignore", b"node_modules/\n");
        env.files
            .add_file("/var/www/web/.arkaignore", b"!debug.log\n");
        env.files.add_file("/var/www/index.php", b"<?php");
        env.files.add_file("/var/www/a.log", b"0123456789");
        env.files.add_file("/var/www/keep.log", b"k");
        env.files.add_file("/var/www/cache/x/y.bin", b"xxxx");
        env.files.add_file("/var/www/web/debug.log", b"dd");
        env.files.add_file("/var/www/node_modules/a.js", b"j");
        let ask = |git: bool, exclude: Vec<String>| {
            block_on(env.queries().ask(PreviewFileSelection {
                server_id: server.id().to_string(),
                access: AccessKindDto::Sftp,
                root: "/var/www".into(),
                include: vec![],
                exclude,
                follow_symlinks: false,
                respect_arkaignore: true,
                respect_gitignore: git,
            }))
            .unwrap()
        };
        let p = ask(false, vec![]);
        let files: Vec<_> = p
            .ignore_files
            .iter()
            .map(|f| (f.path.as_str(), f.dir.as_str(), f.rules))
            .collect();
        assert_eq!(
            files,
            vec![
                ("/var/www/.arkaignore", "/var/www", 3),
                ("/var/www/web/.arkaignore", "/var/www/web", 1),
            ]
        );
        assert_eq!(
            (p.ignored_files, p.ignored_bytes, p.ignored_dirs),
            (1, 10, 1)
        );
        let why: Vec<_> = p
            .ignored
            .iter()
            .map(|e| {
                (
                    e.path.as_str(),
                    e.is_dir,
                    e.file.as_str(),
                    e.line,
                    e.pattern.as_str(),
                )
            })
            .collect();
        assert_eq!(
            why,
            vec![
                ("a.log", false, "/var/www/.arkaignore", 2, "*.log"),
                ("cache", true, "/var/www/.arkaignore", 1, "cache/"),
            ]
        );
        // index.php, keep.log, web/debug.log, node_modules/a.js and the three ignore files.
        assert_eq!(p.files, 7);
        assert_eq!(p.total_files, 9, "the total applies no ignore file");
        // With `.gitignore`: node_modules is excluded too.
        let p = ask(true, vec![]);
        assert_eq!(p.ignored_dirs, 2);
        assert_eq!(p.ignore_files.len(), 3);
        // A task exclusion wins over `!keep.log` and is not counted as ignored.
        let p = ask(false, vec!["keep.log".into()]);
        assert_eq!(p.files, 6);
        assert_eq!(p.ignored_files, 1);
    }

    #[test]
    fn counts_the_files_the_globs_select() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![sftp_access(Some(FINGERPRINT))]);
        env.secrets.insert("arka/web-01/sftp", "pw");
        env.files.add_file("/var/www/index.php", b"<?php");
        env.files
            .add_file("/var/www/assets/app.js", b"console.log(1)");
        env.files.add_file("/var/www/logs/a.log", b"0123456789");
        env.files.add_file("/etc/passwd", b"outside");
        let preview = block_on(env.queries().ask(PreviewFileSelection {
            server_id: server.id().to_string(),
            access: AccessKindDto::Sftp,
            root: "/var/www".into(),
            include: vec![],
            exclude: vec!["logs/**".into()],
            follow_symlinks: false,
            respect_arkaignore: true,
            respect_gitignore: false,
        }))
        .unwrap();
        assert_eq!((preview.files, preview.bytes), (2, 5 + 14));
        assert_eq!((preview.total_files, preview.total_bytes), (3, 5 + 14 + 10));
        assert_eq!(preview.sample.len(), 2);
        assert!(!preview.truncated);
        let bad = block_on(env.queries().ask(PreviewFileSelection {
            server_id: server.id().to_string(),
            access: AccessKindDto::Mysql,
            root: "/var/www".into(),
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            respect_arkaignore: true,
            respect_gitignore: false,
        }));
        assert!(bad.is_err());
    }
}
