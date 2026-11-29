//! Preparation of an explorer (SDD §14.13): the version → its `.sql`, streamed → the
//! converter → `staging/explore/<id>.sqlite`.
//!
//! ```text
//! Queued ─(the runtime's slot: one at a time)─▶ Preparing ─▶ Ready | Failed | Cancelled
//! ```
//!
//! - The version is read in place when its destination is a local volume; otherwise it is
//!   copied to the staging area first (and deleted at the end).
//! - On failure or cancellation the temporary database is deleted; it is also deleted when
//!   the explorer closes while it converts.
//! - Nothing of the data reaches the logs: only table names and counts.

use std::str::FromStr;
use std::sync::Arc;

use arka_domain::shared::{RunId, VersionId};
use futures::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use super::sessions::ExplorerSessions;
use crate::dto::ExplorerStateDto;
use crate::error::AppError;
use crate::ports::{
    ArchiveEntryKind, ArchiveReader, ConnectorError, DestinationStore, DumpConverters,
    ExplorerWorkspace, StagingArea, TransferContext, VersionRepository,
};

/// The ports the preparation uses.
#[derive(Clone)]
pub struct ExplorerDeps {
    pub sessions: Arc<ExplorerSessions>,
    pub converters: Arc<DumpConverters>,
    pub workspace: Arc<dyn ExplorerWorkspace>,
    pub versions: Arc<dyn VersionRepository>,
    pub destination: Arc<dyn DestinationStore>,
    pub staging: Arc<dyn StagingArea>,
    pub archives: Arc<dyn ArchiveReader>,
}

/// Prepares explorers (the runtime calls [`Self::prepare`] holding its slot).
pub struct ExplorerPipeline {
    d: ExplorerDeps,
}

/// Why a preparation ended without a database.
enum Stop {
    Cancelled,
    Failed(String),
}

impl From<ConnectorError> for Stop {
    fn from(e: ConnectorError) -> Self {
        if e.is_cancelled() {
            Self::Cancelled
        } else {
            Self::Failed(e.message)
        }
    }
}

impl From<AppError> for Stop {
    fn from(e: AppError) -> Self {
        Self::Failed(e.to_string())
    }
}

impl From<crate::ports::StoreError> for Stop {
    fn from(e: crate::ports::StoreError) -> Self {
        Self::Failed(e.to_string())
    }
}

impl From<crate::ports::ArchiveError> for Stop {
    fn from(e: crate::ports::ArchiveError) -> Self {
        match e {
            crate::ports::ArchiveError::Cancelled => Self::Cancelled,
            crate::ports::ArchiveError::Source(c) => c.into(),
            other => Self::Failed(other.to_string()),
        }
    }
}

impl From<std::io::Error> for Stop {
    fn from(e: std::io::Error) -> Self {
        Self::Failed(e.to_string())
    }
}

/// The staging folder of the copy of a version (`staging/<explorer id>`).
fn staging_run(explorer: &str) -> Result<RunId, Stop> {
    RunId::from_str(explorer).map_err(|e| Stop::Failed(e.to_string()))
}

impl ExplorerPipeline {
    #[must_use]
    pub const fn new(deps: ExplorerDeps) -> Self {
        Self { d: deps }
    }

    #[must_use]
    pub fn sessions(&self) -> &Arc<ExplorerSessions> {
        &self.d.sessions
    }

    /// Converts the version of the explorer `id`. Never fails: the outcome is the state of
    /// the session.
    pub async fn prepare(&self, id: &str, cancel: CancellationToken) {
        let mut staged = false;
        let outcome = if cancel.is_cancelled() {
            Err(Stop::Cancelled)
        } else {
            self.convert(id, &cancel, &mut staged).await
        };
        if staged
            && let Ok(run) = staging_run(id)
            && let Err(e) = self.d.staging.cleanup(run).await
        {
            tracing::warn!(explorer = id, error = %e, "copy of the version not deleted");
        }
        let closed = !self.d.sessions.contains(id);
        match outcome {
            Ok(report) if !closed && !cancel.is_cancelled() => {
                tracing::info!(
                    explorer = id,
                    tables = report.tables.len(),
                    rows = report.tables.iter().map(|t| t.rows).sum::<u64>(),
                    "explorer ready"
                );
                self.d.sessions.ready(id, report);
                return;
            }
            Ok(_) | Err(Stop::Cancelled) => {
                tracing::info!(explorer = id, "explorer preparation cancelled");
                self.d.sessions.end(id, ExplorerStateDto::Cancelled, None);
            }
            Err(Stop::Failed(message)) => {
                tracing::warn!(explorer = id, error = %message, "explorer preparation failed");
                self.d
                    .sessions
                    .end(id, ExplorerStateDto::Failed, Some(message));
            }
        }
        if let Err(e) = self.d.workspace.remove(id).await {
            tracing::warn!(explorer = id, error = %e, "temporary database not deleted");
        }
    }

    async fn convert(
        &self,
        id: &str,
        cancel: &CancellationToken,
        staged: &mut bool,
    ) -> Result<crate::ports::ConversionReport, Stop> {
        let view = self
            .d
            .sessions
            .view(id)
            .ok_or_else(|| Stop::Failed("explorer closed".into()))?;
        let version_id = VersionId::from_str(&view.version.version_id)
            .map_err(|e| Stop::Failed(e.to_string()))?;
        let version = self
            .d
            .versions
            .get(version_id)
            .await
            .map_err(AppError::from)?
            .ok_or_else(|| Stop::Failed("version not found".into()))?;
        let converter = self.d.converters.get(view.version.engine).ok_or_else(|| {
            Stop::Failed(format!("no converter for {}", view.version.engine.as_str()))
        })?;

        // The version file: in place, or copied to the staging area.
        let file = if let Some(local) = self.d.destination.local_file(version.file()) {
            local
        } else {
            let run = staging_run(id)?;
            let name = version.file().file_name().to_owned();
            let mut reader = self.d.destination.open(version.file()).await?;
            *staged = true;
            let mut out = self.d.staging.writer(run, &name).await?;
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                if cancel.is_cancelled() {
                    return Err(Stop::Cancelled);
                }
                let n = reader.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n]).await?;
            }
            out.close().await?;
            drop(out);
            self.d.staging.path(run, &name).await?
        };

        let archive = self.d.archives.open(&file).await?;
        let (index, entry) = archive
            .entries()
            .iter()
            .enumerate()
            .find(|(_, e)| {
                e.kind == ArchiveEntryKind::File && crate::support::is_database_entry(&e.path)
            })
            .ok_or_else(|| {
                Stop::Failed("la versión no contiene un volcado .sql ni una base SQLite".into())
            })?;
        let total = entry.size;
        let sql = archive.read(index).await?;
        let target = self.d.workspace.database(id).await?;
        self.d.sessions.start(id, Some(total), target.clone());
        let sessions = self.d.sessions.clone();
        let session = id.to_owned();
        let ctx = TransferContext::new(cancel.clone(), move |t| sessions.advance(&session, &t));
        let report = converter.convert(sql, &target, &view.options, &ctx).await?;
        drop(archive);
        Ok(report)
    }
}
