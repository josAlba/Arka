//! `GetExplorerCell`: a whole cell of a table (the inspector: formatted JSON, long text, a
//! BLOB in hexadecimal or as an image).

use std::sync::Arc;

use async_trait::async_trait;

use super::explorer_support::{column, ready_db, table};
use crate::bus::{Query, QueryHandler};
use crate::dto::ExplorerCellValueDto;
use crate::error::AppError;
use crate::explorer::{ExplorerContext, base64, sniff_image, value_parts};
use crate::ports::SqlSandbox;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetExplorerCell {
    pub explorer_id: String,
    pub table: String,
    pub rowid: String,
    pub column: String,
}

impl Query for GetExplorerCell {
    type Output = ExplorerCellValueDto;
    const NAME: &'static str = "GetExplorerCell";
}

pub struct GetExplorerCellHandler {
    sandbox: Arc<dyn SqlSandbox>,
    explorer: ExplorerContext,
}

impl GetExplorerCellHandler {
    #[must_use]
    pub fn new(explorer: &ExplorerContext) -> Self {
        Self {
            sandbox: explorer.sandbox.clone(),
            explorer: explorer.clone(),
        }
    }
}

/// Cuts a text to `max` bytes at a character boundary.
fn cut(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[async_trait]
impl QueryHandler<GetExplorerCell> for GetExplorerCellHandler {
    async fn handle(&self, query: GetExplorerCell) -> Result<ExplorerCellValueDto, AppError> {
        let (db, report) = ready_db(&self.explorer.sessions, &query.explorer_id)?;
        let converted = table(&report, &query.table)?;
        if column(converted, &query.column).is_none() {
            return Err(AppError::not_found("column", &query.column));
        }
        let rowid: i64 = query
            .rowid
            .parse()
            .map_err(|_| AppError::not_found("row", &query.rowid))?;
        let value = self
            .sandbox
            .cell(&db, &query.table, rowid, &query.column)
            .await?
            .ok_or_else(|| AppError::not_found("row", &query.rowid))?;
        let max = self.explorer.limits.inspector_bytes;
        let (kind, text, blob) = value_parts(&value);
        Ok(match blob {
            Some(bytes) => ExplorerCellValueDto {
                kind: kind.to_owned(),
                text: None,
                base64: Some(base64(&bytes[..bytes.len().min(max)])),
                size: bytes.len() as u64,
                mime: sniff_image(bytes).map(str::to_owned),
                truncated: bytes.len() > max,
            },
            None => {
                let size = text.as_ref().map_or(0, |t| t.len() as u64);
                ExplorerCellValueDto {
                    kind: kind.to_owned(),
                    truncated: text.as_ref().is_some_and(|t| t.len() > max),
                    text: text.as_deref().map(|t| cut(t, max).to_owned()),
                    base64: None,
                    size,
                    mime: None,
                }
            }
        })
    }
}
