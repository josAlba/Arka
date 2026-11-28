//! `ExportExplorerResult`: the whole result of a statement as CSV or JSON (every value
//! complete, unlike the sheet). The UI downloads the file.

use std::sync::Arc;

use async_trait::async_trait;

use super::explorer_support::ready_db;
use crate::bus::{Query, QueryHandler};
use crate::dto::{ExplorerExportDto, ExportFormatDto};
use crate::error::AppError;
use crate::explorer::{ExplorerContext, outcome_message, status_dto, to_csv, to_json};
use crate::ports::{QueryLimits, QueryOutcome, SqlSandbox};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ExportExplorerResult {
    pub explorer_id: String,
    pub query_id: String,
    pub sql: String,
    pub format: ExportFormatDto,
}

impl Query for ExportExplorerResult {
    type Output = ExplorerExportDto;
    const NAME: &'static str = "ExportExplorerResult";
}

pub struct ExportExplorerResultHandler {
    sandbox: Arc<dyn SqlSandbox>,
    explorer: ExplorerContext,
}

impl ExportExplorerResultHandler {
    #[must_use]
    pub fn new(explorer: &ExplorerContext) -> Self {
        Self {
            sandbox: explorer.sandbox.clone(),
            explorer: explorer.clone(),
        }
    }
}

/// A safe file name: lowercase letters, digits, `-` and `_`.
fn file_stem(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches('-');
    if stem.is_empty() {
        "datos".to_owned()
    } else {
        stem.to_owned()
    }
}

#[async_trait]
impl QueryHandler<ExportExplorerResult> for ExportExplorerResultHandler {
    async fn handle(&self, query: ExportExplorerResult) -> Result<ExplorerExportDto, AppError> {
        let (db, _) = ready_db(&self.explorer.sessions, &query.explorer_id)?;
        let session = self.explorer.sessions.view(&query.explorer_id);
        let limits = self.explorer.limits;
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
                    timeout: limits.query_timeout.saturating_mul(4),
                    max_rows: u64::from(limits.export_rows),
                    cell_limit: usize::MAX,
                    cancel,
                },
            )
            .await;
        self.explorer
            .sessions
            .end_query(&query.explorer_id, &query.query_id);
        let result = result?;
        let columns: Vec<String> = result.columns.iter().map(|c| c.name.clone()).collect();
        let (content, extension, mime) = match (&result.outcome, query.format) {
            (QueryOutcome::Rows, ExportFormatDto::Csv) => {
                (to_csv(&columns, &result.rows), "csv", "text/csv")
            }
            (QueryOutcome::Rows, ExportFormatDto::Json) => {
                (to_json(&columns, &result.rows), "json", "application/json")
            }
            (_, ExportFormatDto::Csv) => (String::new(), "csv", "text/csv"),
            (_, ExportFormatDto::Json) => (String::new(), "json", "application/json"),
        };
        let stem = session
            .and_then(|s| s.version.database.clone())
            .unwrap_or_else(|| "consulta".to_owned());
        Ok(ExplorerExportDto {
            file_name: format!("{}-consulta.{extension}", file_stem(&stem)),
            mime: mime.to_owned(),
            content,
            rows: result.rows.len() as u64,
            truncated: result.truncated,
            status: status_dto(&result.outcome),
            message: outcome_message(&result.outcome),
        })
    }
}
