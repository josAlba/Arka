//! `GetDataExplorer`: an open explorer (SDD §14.13): its header, its state and progress, and
//! once ready its tables (rows, size and structure), the objects not converted and the
//! warnings.

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::dto::{
    ExplorerColumnDto, ExplorerIndexDto, ExplorerLimitsDto, ExplorerObjectDto, ExplorerSessionDto,
    ExplorerStateDto, ExplorerTableDto, ExplorerTableStateDto, timestamp,
};
use crate::error::AppError;
use crate::explorer::{ExplorerContext, kind_dto};
use crate::ports::{SandboxTable, SqlSandbox};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetDataExplorer {
    pub explorer_id: String,
}

impl Query for GetDataExplorer {
    type Output = ExplorerSessionDto;
    const NAME: &'static str = "GetDataExplorer";
}

pub struct GetDataExplorerHandler {
    sandbox: Arc<dyn SqlSandbox>,
    explorer: ExplorerContext,
}

impl GetDataExplorerHandler {
    #[must_use]
    pub fn new(explorer: &ExplorerContext) -> Self {
        Self {
            sandbox: explorer.sandbox.clone(),
            explorer: explorer.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetDataExplorer> for GetDataExplorerHandler {
    async fn handle(&self, query: GetDataExplorer) -> Result<ExplorerSessionDto, AppError> {
        let view = self
            .explorer
            .sessions
            .view(&query.explorer_id)
            .ok_or_else(|| AppError::not_found("explorer", &query.explorer_id))?;
        let limits = self.explorer.limits;
        let mut dto = ExplorerSessionDto {
            id: view.id.clone(),
            version: view.version.clone(),
            state: view.state,
            progress: view.progress.clone(),
            sample_rows: view.options.sample_rows,
            create_indexes: view.options.create_indexes,
            tables: Vec::new(),
            objects: Vec::new(),
            warnings: Vec::new(),
            error: view.error.clone(),
            db_bytes: None,
            opened_at: timestamp(view.opened_at),
            limits: ExplorerLimitsDto {
                timeout_ms: u64::try_from(limits.query_timeout.as_millis()).unwrap_or(u64::MAX),
                max_rows: limits.max_rows,
                max_rows_cap: limits.max_rows_cap,
            },
        };
        let (Some(report), Some(db), ExplorerStateDto::Ready) =
            (&view.report, &view.db, view.state)
        else {
            // Still converting: the tables of the progress, without structure.
            dto.tables = view
                .progress
                .tables
                .iter()
                .map(|t| ExplorerTableDto {
                    name: t.name.clone(),
                    state: t.state,
                    rows: t.rows,
                    rows_expected: t.rows_expected,
                    bytes: None,
                    sampled: false,
                    columns: Vec::new(),
                    primary_key: Vec::new(),
                    indexes: Vec::new(),
                    create_sql: String::new(),
                    warnings: Vec::new(),
                })
                .collect();
            return Ok(dto);
        };
        let live: Vec<SandboxTable> = self.sandbox.tables(db).await?;
        dto.db_bytes = self
            .explorer
            .workspace
            .size(&view.id)
            .await
            .ok()
            .flatten()
            .map(|b| b.bytes());
        dto.tables = report
            .tables
            .iter()
            .map(|t| {
                let sandbox = live.iter().find(|l| l.name == t.name);
                ExplorerTableDto {
                    name: t.name.clone(),
                    state: ExplorerTableStateDto::Done,
                    rows: sandbox.map_or(t.rows, |l| l.rows),
                    rows_expected: view
                        .progress
                        .tables
                        .iter()
                        .find(|p| p.name == t.name)
                        .and_then(|p| p.rows_expected),
                    bytes: sandbox.and_then(|l| l.bytes),
                    sampled: t.sampled,
                    columns: t
                        .columns
                        .iter()
                        .map(|c| ExplorerColumnDto {
                            name: c.name.clone(),
                            original_type: c.original_type.clone(),
                            sqlite_type: c.sqlite_type.clone(),
                            kind: kind_dto(c.kind),
                            nullable: c.nullable,
                            primary_key: c.primary_key,
                        })
                        .collect(),
                    primary_key: t.primary_key.clone(),
                    indexes: t
                        .indexes
                        .iter()
                        .map(|i| ExplorerIndexDto {
                            name: i.name.clone(),
                            columns: i.columns.clone(),
                            unique: i.unique,
                            created: i.created,
                        })
                        .collect(),
                    create_sql: t.create_sql.clone(),
                    warnings: t.warnings.clone(),
                }
            })
            .collect();
        dto.objects = report
            .objects
            .iter()
            .map(|o| ExplorerObjectDto {
                kind: o.kind.clone(),
                name: o.name.clone(),
                sql: o.sql.clone(),
            })
            .collect();
        dto.warnings = report.warnings.clone();
        Ok(dto)
    }
}
