//! The data explorer of a dump (SDD §14.13, RF-45): a database version converted into a
//! temporary SQLite database to browse its tables, filter, sort and run read-only SQL,
//! without touching any server.
//!
//! - Opening an explorer is a **command** (`OpenDataExplorer`): it validates the version and
//!   the free space, registers the session and queues its preparation in the
//!   [`ExplorerRuntime`](crate::ports::ExplorerRuntime) (one conversion at a time).
//! - Browsing and running SQL are **queries**: the [`SqlSandbox`](crate::ports::SqlSandbox)
//!   opens the database read-only (`PRAGMA query_only`), so a query never writes.
//! - [`ExplorerSessions`] keeps the open explorers in memory (they are ephemeral).

mod pipeline;
mod sessions;
mod support;

use std::sync::Arc;
use std::time::Duration;

pub use pipeline::{ExplorerDeps, ExplorerPipeline};
pub use sessions::{ExplorerSessions, NewSession, SessionView};
pub use support::{
    SQLITE_FACTOR_PERCENT, base64, cell_dto, estimate_table, hex, kind_dto, outcome_message,
    real_text, sniff_image, status_dto, to_csv, to_json, value_parts,
};
pub(crate) use support::{version_engine, version_header};

use crate::ports::{DumpConverters, ExplorerRuntime, ExplorerWorkspace, SqlSandbox};

/// Limits of the explorers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExplorerLimits {
    /// Time limit of a statement (then it is interrupted).
    pub query_timeout: Duration,
    /// Rows a statement returns by default…
    pub max_rows: u32,
    /// …and at most.
    pub max_rows_cap: u32,
    /// Rows of an export.
    pub export_rows: u32,
    /// Characters of text per cell in the sheet and in the results.
    pub cell_chars: usize,
    /// Bytes of the head of a BLOB per cell.
    pub blob_head: usize,
    /// Bytes of a whole cell in the inspector.
    pub inspector_bytes: usize,
    /// Rows of a page of the sheet, at most.
    pub page_cap: u32,
}

impl Default for ExplorerLimits {
    fn default() -> Self {
        Self {
            query_timeout: Duration::from_secs(30),
            max_rows: 10_000,
            max_rows_cap: 100_000,
            export_rows: 1_000_000,
            cell_chars: 2_000,
            blob_head: 64,
            inspector_bytes: 16 * 1024 * 1024,
            page_cap: 2_000,
        }
    }
}

/// The ports the explorer commands and queries use, next to the [`crate::AppContext`].
#[derive(Clone)]
pub struct ExplorerContext {
    pub sessions: Arc<ExplorerSessions>,
    pub runtime: Arc<dyn ExplorerRuntime>,
    pub sandbox: Arc<dyn SqlSandbox>,
    pub workspace: Arc<dyn ExplorerWorkspace>,
    pub converters: Arc<DumpConverters>,
    pub limits: ExplorerLimits,
}
