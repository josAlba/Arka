//! `PreviewFileSelection`: files and bytes that a set of globs selects under a root (live,
//! through the `FileSource` of the access), for the plan wizard.

use std::sync::Arc;

use arka_domain::DomainError;
use arka_domain::inventory::AccessKind;
use arka_domain::shared::ServerId;
use arka_domain::tasks::{BackupOptions, Glob, RemotePath};
use async_trait::async_trait;
use futures::StreamExt;
use tokio_util::sync::CancellationToken;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::{AccessKindDto, EntryKind, FileSelectionPreviewDto};
use crate::error::AppError;
use crate::ports::{
    ConnectorErrorKind, ConnectorRegistry, FileFilter, FileSource, ResolvedAccess, SecretStore,
    ServerRepository,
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

/// Files, bytes, a sample and whether the listing was cut.
struct Tally {
    files: u64,
    bytes: u64,
    sample: Vec<String>,
    truncated: bool,
}

async fn tally(
    source: &dyn FileSource,
    conn: &ResolvedAccess,
    root: &RemotePath,
    filter: &FileFilter,
) -> Result<Tally, AppError> {
    let cancel = CancellationToken::new();
    let mut entries = source.list(conn, root, filter, &cancel).await?;
    let mut t = Tally {
        files: 0,
        bytes: 0,
        sample: Vec::new(),
        truncated: false,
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
        };
        let everything = FileFilter {
            include: vec![],
            exclude: vec![],
            follow_symlinks: query.follow_symlinks,
        };
        let picked = tally(&*source, &conn, &root, &selected).await?;
        let all = tally(&*source, &conn, &root, &everything).await?;
        Ok(FileSelectionPreviewDto {
            files: picked.files,
            bytes: picked.bytes,
            total_files: all.files,
            total_bytes: all.bytes,
            sample: picked.sample,
            truncated: picked.truncated || all.truncated,
        })
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{FINGERPRINT, TestEnv, sftp_access};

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
        }));
        assert!(bad.is_err());
    }
}
