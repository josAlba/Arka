//! `RunExplorerQuery` (tab "SQL"): one read-only statement against the temporary database,
//! with a time limit, a row limit and "Detener" (`StopExplorerQuery`). A statement that tries
//! to write comes back as `readOnly`, never as a failure of the app.

use std::sync::Arc;

use async_trait::async_trait;

use super::explorer_support::ready_db;
use crate::bus::{Query, QueryHandler};
use crate::dto::{ExplorerQueryResultDto, ExplorerResultColumnDto, ExplorerRowDto};
use crate::error::AppError;
use crate::explorer::{ExplorerContext, cell_dto, outcome_message, status_dto};
use crate::ports::{QueryLimits, SqlSandbox};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RunExplorerQuery {
    pub explorer_id: String,
    /// Chosen by the UI: `StopExplorerQuery` names it.
    pub query_id: String,
    pub sql: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub max_rows: Option<u32>,
}

impl Query for RunExplorerQuery {
    type Output = ExplorerQueryResultDto;
    const NAME: &'static str = "RunExplorerQuery";
}

pub struct RunExplorerQueryHandler {
    sandbox: Arc<dyn SqlSandbox>,
    explorer: ExplorerContext,
}

impl RunExplorerQueryHandler {
    #[must_use]
    pub fn new(explorer: &ExplorerContext) -> Self {
        Self {
            sandbox: explorer.sandbox.clone(),
            explorer: explorer.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<RunExplorerQuery> for RunExplorerQueryHandler {
    async fn handle(&self, query: RunExplorerQuery) -> Result<ExplorerQueryResultDto, AppError> {
        let (db, _) = ready_db(&self.explorer.sessions, &query.explorer_id)?;
        let limits = self.explorer.limits;
        let max_rows = query
            .max_rows
            .unwrap_or(limits.max_rows)
            .clamp(1, limits.max_rows_cap);
        let cancel = self
            .explorer
            .sessions
            .begin_query(&query.explorer_id, &query.query_id)
            .ok_or_else(|| AppError::not_found("explorer", &query.explorer_id))?;
        let result = self
            .sandbox
            .query(
                &db,
                &query.sql,
                &QueryLimits {
                    timeout: limits.query_timeout,
                    max_rows: u64::from(max_rows),
                    cell_limit: limits.cell_chars,
                    cancel,
                },
            )
            .await;
        self.explorer
            .sessions
            .end_query(&query.explorer_id, &query.query_id);
        let result = result?;
        tracing::debug!(
            explorer = %query.explorer_id,
            status = ?status_dto(&result.outcome),
            rows = result.rows.len(),
            "explorer statement"
        );
        Ok(ExplorerQueryResultDto {
            status: status_dto(&result.outcome),
            message: outcome_message(&result.outcome),
            columns: result
                .columns
                .iter()
                .map(|c| ExplorerResultColumnDto {
                    name: c.name.clone(),
                    sqlite_type: c.decl_type.clone(),
                    kind: None,
                })
                .collect(),
            rows: result
                .rows
                .into_iter()
                .map(|cells| ExplorerRowDto {
                    rowid: None,
                    cells: cells.into_iter().map(cell_dto).collect(),
                })
                .collect(),
            truncated: result.truncated,
            max_rows,
            elapsed_ms: u64::try_from(result.elapsed.as_millis()).unwrap_or(u64::MAX),
        })
    }
}
