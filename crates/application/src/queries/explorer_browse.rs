//! `BrowseExplorerTable`: a page of a table of an explorer (the data sheet): sort, filters by
//! column (combined with `AND`), offset and limit, and how many rows match.

use std::sync::Arc;

use async_trait::async_trait;

use super::explorer_support::{column, ready_db, table};
use crate::bus::{Query, QueryHandler};
use crate::dto::{ExplorerResultColumnDto, ExplorerRowDto, ExplorerRowsDto};
use crate::error::AppError;
use crate::explorer::{ExplorerContext, cell_dto, kind_dto};
use crate::ports::{BrowseTableRequest, ColumnFilter, FilterOp, SortKey, SqlSandbox};

/// `'contains' | 'notContains' | 'equals' | 'notEquals' | 'startsWith' | 'endsWith' | 'gt' |
/// 'gte' | 'lt' | 'lte' | 'isNull' | 'isNotNull'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum ExplorerFilterOp {
    Contains,
    NotContains,
    Equals,
    NotEquals,
    StartsWith,
    EndsWith,
    Gt,
    Gte,
    Lt,
    Lte,
    IsNull,
    IsNotNull,
}

impl From<ExplorerFilterOp> for FilterOp {
    fn from(op: ExplorerFilterOp) -> Self {
        match op {
            ExplorerFilterOp::Contains => Self::Contains,
            ExplorerFilterOp::NotContains => Self::NotContains,
            ExplorerFilterOp::Equals => Self::Equals,
            ExplorerFilterOp::NotEquals => Self::NotEquals,
            ExplorerFilterOp::StartsWith => Self::StartsWith,
            ExplorerFilterOp::EndsWith => Self::EndsWith,
            ExplorerFilterOp::Gt => Self::Greater,
            ExplorerFilterOp::Gte => Self::GreaterOrEqual,
            ExplorerFilterOp::Lt => Self::Less,
            ExplorerFilterOp::Lte => Self::LessOrEqual,
            ExplorerFilterOp::IsNull => Self::IsNull,
            ExplorerFilterOp::IsNotNull => Self::IsNotNull,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ExplorerFilterInput {
    pub column: String,
    pub op: ExplorerFilterOp,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ExplorerSortInput {
    pub column: String,
    pub desc: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct BrowseExplorerTable {
    pub explorer_id: String,
    pub table: String,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub sort: Vec<ExplorerSortInput>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub filters: Vec<ExplorerFilterInput>,
    pub offset: u64,
    pub limit: u32,
}

impl Query for BrowseExplorerTable {
    type Output = ExplorerRowsDto;
    const NAME: &'static str = "BrowseExplorerTable";
}

pub struct BrowseExplorerTableHandler {
    sandbox: Arc<dyn SqlSandbox>,
    explorer: ExplorerContext,
}

impl BrowseExplorerTableHandler {
    #[must_use]
    pub fn new(explorer: &ExplorerContext) -> Self {
        Self {
            sandbox: explorer.sandbox.clone(),
            explorer: explorer.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<BrowseExplorerTable> for BrowseExplorerTableHandler {
    async fn handle(&self, query: BrowseExplorerTable) -> Result<ExplorerRowsDto, AppError> {
        let (db, report) = ready_db(&self.explorer.sessions, &query.explorer_id)?;
        let converted = table(&report, &query.table)?;
        let numeric =
            |name: &str| column(converted, name).is_some_and(|c| kind_dto(c.kind).is_numeric());
        for name in query
            .sort
            .iter()
            .map(|s| &s.column)
            .chain(query.filters.iter().map(|f| &f.column))
        {
            if column(converted, name).is_none() {
                return Err(AppError::not_found("column", name));
            }
        }
        let limits = self.explorer.limits;
        let req = BrowseTableRequest {
            table: query.table.clone(),
            sort: query
                .sort
                .iter()
                .map(|s| SortKey {
                    column: s.column.clone(),
                    descending: s.desc,
                    numeric: numeric(&s.column),
                })
                .collect(),
            filters: query
                .filters
                .iter()
                .filter(|f| FilterOp::from(f.op).is_unary() || f.value.is_some())
                .map(|f| ColumnFilter {
                    column: f.column.clone(),
                    op: f.op.into(),
                    value: f.value.clone(),
                    numeric: numeric(&f.column),
                })
                .collect(),
            offset: query.offset,
            limit: query.limit.clamp(1, limits.page_cap),
            cell_limit: limits.cell_chars,
        };
        let page = self.sandbox.browse(&db, &req).await?;
        Ok(ExplorerRowsDto {
            columns: page
                .columns
                .iter()
                .map(|c| ExplorerResultColumnDto {
                    name: c.name.clone(),
                    sqlite_type: c.decl_type.clone(),
                    kind: column(converted, &c.name).map(|k| kind_dto(k.kind)),
                })
                .collect(),
            rows: page
                .rows
                .into_iter()
                .map(|r| ExplorerRowDto {
                    rowid: r.rowid.map(|id| id.to_string()),
                    cells: r.cells.into_iter().map(cell_dto).collect(),
                })
                .collect(),
            total: page.total,
            offset: query.offset,
        })
    }
}
