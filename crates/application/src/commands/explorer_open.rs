//! `OpenDataExplorer`: opens a database version in the data explorer (SDD §14.13). Validates
//! the version (an available dump of MySQL/MariaDB or PostgreSQL) and the free space,
//! registers the explorer and queues its preparation (one at a time). Returns its id; the
//! progress arrives as `explorer://progress`.

use std::sync::Arc;

use arka_domain::catalog::VersionStatus;
use arka_domain::shared::{RunId, VersionId};
use arka_domain::tasks::SourceKind;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::{AppError, ConflictKind};
use crate::execution::RestoreContext;
use crate::explorer::{
    ExplorerContext, NewSession, estimate_table, version_engine, version_header,
};
use crate::ports::{
    Clock, ConnectorError, ConnectorErrorKind, ConvertOptions, DestinationStore, IndexReport,
    PlanRepository, ServerRepository, VersionIndexReader, VersionRepository,
};
use crate::support::{load_version, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct OpenDataExplorer {
    pub version_id: String,
    /// `None`: every table.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub tables: Option<Vec<String>>,
    /// Only the first rows of each table (a sample of a big dump).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub sample_rows: Option<u64>,
    /// Create the indexes of the dump at the end.
    pub create_indexes: bool,
}

impl Command for OpenDataExplorer {
    type Output = String;
    const NAME: &'static str = "OpenDataExplorer";
    /// The runtime must see the explorer as soon as it is queued.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<VersionId>(&self.version_id)?;
        if self.sample_rows == Some(0) {
            return Err(invalid("sample_rows must be at least 1"));
        }
        if self.tables.as_ref().is_some_and(Vec::is_empty) {
            return Err(invalid("choose at least one table"));
        }
        Ok(())
    }
}

fn invalid(message: &str) -> AppError {
    AppError::from(ConnectorError::new(
        ConnectorErrorKind::InvalidInput,
        message,
    ))
}

pub struct OpenDataExplorerHandler {
    versions: Arc<dyn VersionRepository>,
    plans: Arc<dyn PlanRepository>,
    servers: Arc<dyn ServerRepository>,
    destination: Arc<dyn DestinationStore>,
    index: Arc<dyn VersionIndexReader>,
    clock: Arc<dyn Clock>,
    explorer: ExplorerContext,
    storage: Option<crate::storage::StorageContext>,
}

impl OpenDataExplorerHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, restore: &RestoreContext, explorer: &ExplorerContext) -> Self {
        Self {
            versions: ctx.versions.clone(),
            plans: ctx.plans.clone(),
            servers: ctx.servers.clone(),
            destination: ctx.destination.clone(),
            index: restore.index.clone(),
            clock: ctx.clock.clone(),
            explorer: explorer.clone(),
            storage: None,
        }
    }

    /// An encrypted copy needs its destination unlocked (SDD §16.1).
    #[must_use]
    pub fn with_storage(mut self, storage: crate::storage::StorageContext) -> Self {
        self.storage = Some(storage);
        self
    }
}

/// The tables a conversion will create, with the rows the index expects, in dump order.
pub(crate) fn expected_tables(
    report: Option<&IndexReport>,
    selection: Option<&[String]>,
) -> Vec<(String, Option<u64>)> {
    match (report, selection) {
        (Some(r), _) if r.meta.tables.iter().any(|t| t.kind != "view") => r
            .meta
            .tables
            .iter()
            .filter(|t| t.kind != "view")
            .filter(|t| selection.is_none_or(|s| s.iter().any(|n| n == &t.name)))
            .map(|t| (t.name.clone(), t.rows))
            .collect(),
        (_, Some(s)) => s.iter().map(|n| (n.clone(), None)).collect(),
        _ => Vec::new(),
    }
}

/// Bytes the temporary database (and the copy of the version) will need.
pub(crate) fn needed_bytes(
    report: Option<&IndexReport>,
    selection: Option<&[String]>,
    sample: Option<u64>,
    dump_bytes: u64,
) -> u64 {
    let tables: Vec<_> = report
        .map(|r| {
            r.meta
                .tables
                .iter()
                .filter(|t| t.kind != "view")
                .filter(|t| selection.is_none_or(|s| s.iter().any(|n| n == &t.name)))
                .collect()
        })
        .unwrap_or_default();
    if tables.iter().any(|t| t.dump_bytes.is_some()) {
        tables
            .iter()
            .map(|t| estimate_table(t.dump_bytes.unwrap_or(0), t.rows, sample))
            .sum()
    } else {
        // Without an index: the whole dump.
        estimate_table(dump_bytes, None, None)
    }
}

#[async_trait]
impl CommandHandler<OpenDataExplorer> for OpenDataExplorerHandler {
    async fn handle(&self, cmd: OpenDataExplorer) -> Result<String, AppError> {
        let version = load_version(&*self.versions, parse_id(&cmd.version_id)?).await?;
        if let Some(storage) = &self.storage {
            crate::storage::support::ensure_readable(storage, &version).await?;
        }
        if version.kind() != SourceKind::Database {
            return Err(ConnectorError::new(
                ConnectorErrorKind::Unsupported,
                "only database versions can be explored",
            )
            .into());
        }
        if !matches!(version.status(), VersionStatus::Available) {
            return Err(AppError::Unavailable(format!(
                "version {} is {}",
                version.id(),
                version.status().as_str()
            )));
        }
        let report = self.index.report(version.file()).await.ok().flatten();
        let engine = version_engine(&*self.plans, &version, report.as_ref())
            .await
            .filter(|e| self.explorer.converters.get(*e).is_some())
            .ok_or_else(|| {
                AppError::from(ConnectorError::new(
                    ConnectorErrorKind::Unsupported,
                    "only MySQL/MariaDB and PostgreSQL dumps can be explored",
                ))
            })?;

        // Free space: the database, plus the copy of a version that is not on this Mac.
        let mut needed = needed_bytes(
            report.as_ref(),
            cmd.tables.as_deref(),
            cmd.sample_rows,
            version.original_size().bytes(),
        );
        if self.destination.local_file(version.file()).is_none() {
            needed = needed.saturating_add(version.stored_size().bytes());
        }
        let free = self.explorer.workspace.free_space().await?.bytes();
        if free < needed {
            return Err(AppError::Conflict(ConflictKind::InsufficientSpace {
                needed,
                free,
            }));
        }

        let id = RunId::new().to_string();
        let header = version_header(
            &*self.plans,
            &*self.servers,
            &version,
            report.as_ref(),
            engine,
        )
        .await;
        self.explorer.sessions.open(NewSession {
            id: id.clone(),
            version: header,
            options: ConvertOptions {
                tables: cmd.tables.clone(),
                sample_rows: cmd.sample_rows,
                create_indexes: cmd.create_indexes,
            },
            expected: expected_tables(report.as_ref(), cmd.tables.as_deref()),
            opened_at: self.clock.now(),
        });
        if let Err(e) = self.explorer.runtime.submit(&id) {
            self.explorer.sessions.forget(&id);
            return Err(e);
        }
        tracing::info!(explorer = %id, version = %version.id(), engine = engine.as_str(), "explorer queued");
        Ok(id)
    }
}
