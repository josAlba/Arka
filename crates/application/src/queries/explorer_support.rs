//! Helpers shared by the explorer queries.

use std::path::PathBuf;

use crate::error::AppError;
use crate::explorer::ExplorerSessions;
use crate::ports::{ConversionReport, ConvertedColumn, ConvertedTable};

/// The database of a ready explorer.
pub(crate) fn ready_db(
    sessions: &ExplorerSessions,
    id: &str,
) -> Result<(PathBuf, ConversionReport), AppError> {
    if !sessions.contains(id) {
        return Err(AppError::not_found("explorer", id));
    }
    sessions
        .database(id)
        .ok_or_else(|| AppError::Unavailable(format!("explorer {id} is not ready")))
}

pub(crate) fn table<'a>(
    report: &'a ConversionReport,
    name: &str,
) -> Result<&'a ConvertedTable, AppError> {
    report
        .tables
        .iter()
        .find(|t| t.name == name)
        .ok_or_else(|| AppError::not_found("table", name))
}

pub(crate) fn column<'a>(table: &'a ConvertedTable, name: &str) -> Option<&'a ConvertedColumn> {
    table.columns.iter().find(|c| c.name == name)
}
