//! Ports of the data explorer of a dump (SDD §11.6, §14.13): converting a database version
//! into a temporary SQLite database and reading it, always read-only.
//!
//! - [`DumpConverter`]: a MySQL/MariaDB or PostgreSQL dump (streamed) → a SQLite file.
//! - [`SqlSandbox`]: the temporary SQLite database, opened **read-only** (`query_only`), with a
//!   time limit, a row limit and a stop button for every statement.
//! - [`ExplorerWorkspace`]: where the temporary databases live (`staging/explore/<id>.sqlite`).
//! - [`ExplorerRuntime`]: runs the conversions in the background (one at a time).

use std::path::{Path, PathBuf};
use std::time::Duration;

use arka_domain::shared::ByteSize;
use async_trait::async_trait;
use futures::io::AsyncRead;
use tokio_util::sync::CancellationToken;

use super::{ConnectorError, StoreError, TransferContext};
use crate::dto::DbEngine;
use crate::error::AppError;

// --- Conversion ------------------------------------------------------------------------------

/// What to convert.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConvertOptions {
    /// `None`: every table of the dump.
    pub tables: Option<Vec<String>>,
    /// `Some(n)`: only the first `n` rows of each table (a sample of a big dump).
    pub sample_rows: Option<u64>,
    /// Create the secondary indexes of the dump at the end (the primary keys always are).
    pub create_indexes: bool,
}

impl ConvertOptions {
    /// Whether `table` is converted.
    #[must_use]
    pub fn selects(&self, table: &str) -> bool {
        self.tables
            .as_ref()
            .is_none_or(|t| t.iter().any(|n| n == table))
    }
}

/// What a column holds, independent of the engine (the UI aligns, formats and filters by it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColumnKind {
    Integer,
    Real,
    /// `DECIMAL`/`NUMERIC`: exact digits kept as text.
    Decimal,
    Boolean,
    Text,
    Date,
    DateTime,
    Time,
    Json,
    /// `ENUM`/`SET` and PostgreSQL enums.
    Enum,
    Binary,
    Bit,
    Uuid,
    /// PostgreSQL arrays (their literal, `{1,2,3}`).
    Array,
    Other,
}

/// A column of a converted table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedColumn {
    pub name: String,
    /// The type in the dump (`bigint unsigned`, `decimal(30,10)`, `timestamp with time zone`).
    pub original_type: String,
    /// The declared type in SQLite (`INTEGER`, `REAL`, `TEXT`, `BLOB` or `""`: no affinity,
    /// for integers that may not fit in 64 signed bits).
    pub sqlite_type: String,
    pub kind: ColumnKind,
    pub nullable: bool,
    pub primary_key: bool,
}

/// An index of a converted table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedIndex {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    /// Created in SQLite (indexes are optional; expression indexes are never created).
    pub created: bool,
}

/// A table of the dump, as converted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedTable {
    pub name: String,
    pub columns: Vec<ConvertedColumn>,
    pub primary_key: Vec<String>,
    pub indexes: Vec<ConvertedIndex>,
    /// Rows inserted.
    pub rows: u64,
    /// The sample limit stopped the conversion of this table (it has more rows in the dump).
    pub sampled: bool,
    /// The original `CREATE TABLE` of the dump.
    pub create_sql: String,
    /// Remarks for the user (zero dates kept as text, values stored as BLOB…).
    pub warnings: Vec<String>,
}

/// A view, routine, trigger, event or sequence: listed with its SQL, never converted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnconvertedObject {
    /// `view`, `procedure`, `function`, `trigger`, `event`, `sequence`, `type`…
    pub kind: String,
    pub name: String,
    pub sql: String,
}

/// What a conversion did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConversionReport {
    pub tables: Vec<ConvertedTable>,
    pub objects: Vec<UnconvertedObject>,
    pub warnings: Vec<String>,
    /// Bytes of SQL read.
    pub bytes_read: u64,
}

/// Converts a dump into a SQLite database.
///
/// Progress (`ctx.report`): `bytes` = SQL read, `items` = rows inserted so far (cumulative,
/// across tables), `current_item` = the table being converted. The cancellation is checked
/// between statements and every few thousand rows. On error or cancellation the caller
/// deletes `target`.
#[async_trait]
pub trait DumpConverter: Send + Sync {
    fn supports(&self, engine: DbEngine) -> bool;
    async fn convert(
        &self,
        sql: Box<dyn AsyncRead + Unpin + Send>,
        target: &Path,
        opts: &ConvertOptions,
        ctx: &TransferContext,
    ) -> Result<ConversionReport, ConnectorError>;
}

/// The converters by engine (OCP, like `ConnectorRegistry`).
#[derive(Clone, Default)]
pub struct DumpConverters {
    converters: Vec<std::sync::Arc<dyn DumpConverter>>,
}

impl DumpConverters {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with(mut self, converter: std::sync::Arc<dyn DumpConverter>) -> Self {
        self.converters.push(converter);
        self
    }

    #[must_use]
    pub fn get(&self, engine: DbEngine) -> Option<std::sync::Arc<dyn DumpConverter>> {
        self.converters.iter().find(|c| c.supports(engine)).cloned()
    }
}

impl std::fmt::Debug for DumpConverters {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DumpConverters")
            .field("converters", &self.converters.len())
            .finish()
    }
}

// --- Sandbox ---------------------------------------------------------------------------------

/// A value read from the sandbox, complete.
#[derive(Debug, Clone, PartialEq)]
pub enum SqlValue {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

/// A value of a page or a result, cut to the cell limit.
#[derive(Debug, Clone, PartialEq)]
pub enum SqlCell {
    Null,
    Integer(i64),
    Real(f64),
    /// `full_chars`: the length of the whole text when it was cut.
    Text {
        value: String,
        full_chars: Option<u64>,
    },
    /// The first bytes of a BLOB and its size.
    Blob {
        head: Vec<u8>,
        size: u64,
    },
}

/// A column of a table or of a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxColumn {
    pub name: String,
    /// Declared type (`None` in results of expressions).
    pub decl_type: Option<String>,
}

/// A table of the sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxTable {
    pub name: String,
    pub rows: u64,
    /// Bytes of its pages (data and indexes), when the SQLite build can tell.
    pub bytes: Option<u64>,
    pub columns: Vec<SandboxColumn>,
}

/// Sort of a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SortKey {
    pub column: String,
    pub descending: bool,
    /// Compare as a number (`DECIMAL` kept as text).
    pub numeric: bool,
}

/// Filter operators of the data sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterOp {
    Contains,
    NotContains,
    Equals,
    NotEquals,
    StartsWith,
    EndsWith,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
    IsNull,
    IsNotNull,
}

impl FilterOp {
    /// Operators without a value.
    #[must_use]
    pub const fn is_unary(self) -> bool {
        matches!(self, Self::IsNull | Self::IsNotNull)
    }
}

/// A filter on one column (filters are combined with `AND`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnFilter {
    pub column: String,
    pub op: FilterOp,
    pub value: Option<String>,
    /// Compare as a number.
    pub numeric: bool,
}

/// A page of a table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseTableRequest {
    pub table: String,
    pub sort: Vec<SortKey>,
    pub filters: Vec<ColumnFilter>,
    pub offset: u64,
    pub limit: u32,
    /// Characters of text (and bytes of BLOB heads) per cell.
    pub cell_limit: usize,
}

/// A row with its `rowid` (to read a whole cell later).
#[derive(Debug, Clone, PartialEq)]
pub struct SandboxRow {
    pub rowid: Option<i64>,
    pub cells: Vec<SqlCell>,
}

/// A page of a table: its rows and how many match the filters.
#[derive(Debug, Clone, PartialEq)]
pub struct RowPage {
    pub columns: Vec<SandboxColumn>,
    pub rows: Vec<SandboxRow>,
    pub total: u64,
}

/// Limits of a statement.
#[derive(Debug, Clone)]
pub struct QueryLimits {
    pub timeout: Duration,
    pub max_rows: u64,
    pub cell_limit: usize,
    /// "Detener": interrupts the statement.
    pub cancel: CancellationToken,
}

/// How a statement ended. Only `Rows` is a success; the others are answers for the user, not
/// failures of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryOutcome {
    Rows,
    /// The statement tried to write (`INSERT`, `UPDATE`, `DROP`…): the sandbox is read-only.
    ReadOnly(String),
    /// Syntax error, unknown table…
    Error(String),
    Timeout,
    Stopped,
}

/// Result of a statement.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryResult {
    pub outcome: QueryOutcome,
    pub columns: Vec<SandboxColumn>,
    pub rows: Vec<Vec<SqlCell>>,
    /// The row limit cut the result.
    pub truncated: bool,
    pub elapsed: Duration,
}

/// The temporary SQLite database of an explorer, opened **always read-only**
/// (`SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only`).
#[async_trait]
pub trait SqlSandbox: Send + Sync {
    /// User tables (not `sqlite_*`), with their rows and columns.
    async fn tables(&self, db: &Path) -> Result<Vec<SandboxTable>, ConnectorError>;
    /// A page of a table: sort, filters, offset and limit.
    async fn browse(&self, db: &Path, req: &BrowseTableRequest) -> Result<RowPage, ConnectorError>;
    /// Runs one statement of the user (SQL errors come back as [`QueryOutcome`]).
    async fn query(
        &self,
        db: &Path,
        sql: &str,
        limits: &QueryLimits,
    ) -> Result<QueryResult, ConnectorError>;
    /// A whole cell of a table (the inspector), `None` if the row does not exist.
    async fn cell(
        &self,
        db: &Path,
        table: &str,
        rowid: i64,
        column: &str,
    ) -> Result<Option<SqlValue>, ConnectorError>;
}

// --- Workspace and runtime -----------------------------------------------------------------

/// Where the temporary databases live: `staging/explore/<id>.sqlite`.
#[async_trait]
pub trait ExplorerWorkspace: Send + Sync {
    /// Path of the database of an explorer (creating the private folder).
    async fn database(&self, explorer: &str) -> Result<PathBuf, StoreError>;
    /// Free space of the volume.
    async fn free_space(&self) -> Result<ByteSize, StoreError>;
    /// Deletes everything of an explorer (database, journal, copies). Idempotent.
    async fn remove(&self, explorer: &str) -> Result<(), StoreError>;
    /// Deletes every leftover (start-up and shutdown). Returns how many files.
    async fn purge(&self) -> Result<u32, StoreError>;
    /// Size of the database of an explorer.
    async fn size(&self, explorer: &str) -> Result<Option<ByteSize>, StoreError>;
}

/// Runs the conversions in the background, **one at a time** (they never compete with the
/// backups for the disk).
pub trait ExplorerRuntime: Send + Sync {
    /// Queues the preparation of an explorer.
    fn submit(&self, explorer: &str) -> Result<(), AppError>;
    /// Cancels it (queued or running). `false` if it is not known.
    fn cancel(&self, explorer: &str) -> bool;
}
