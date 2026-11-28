//! The data explorer of a dump (SDD §14.13): the dialog before opening it, the session, the
//! pages of a table, the cells, the SQL results and the `explorer://progress` event.

use super::DbEngine;

macro_rules! ipc_dto {
    ($(#[$m:meta])* $vis:vis struct $name:ident { $($body:tt)* }) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq)]
        #[cfg_attr(
            feature = "ipc",
            derive(serde::Serialize, serde::Deserialize, specta::Type),
            serde(rename_all = "camelCase")
        )]
        $vis struct $name { $($body)* }
    };
}

/// `'queued' | 'preparing' | 'ready' | 'failed' | 'cancelled'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum ExplorerStateDto {
    /// Waiting for the conversion slot (one at a time).
    Queued,
    Preparing,
    Ready,
    Failed,
    Cancelled,
}

impl ExplorerStateDto {
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Ready | Self::Failed | Self::Cancelled)
    }
}

/// `'pending' | 'converting' | 'done'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum ExplorerTableStateDto {
    Pending,
    Converting,
    Done,
}

/// What a column holds (the sheet aligns, formats and filters by it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum ColumnKindDto {
    Integer,
    Real,
    Decimal,
    Boolean,
    Text,
    Date,
    DateTime,
    Time,
    Json,
    Enum,
    Binary,
    Bit,
    Uuid,
    Array,
    Other,
}

impl ColumnKindDto {
    /// Compared as numbers (sort and filters).
    #[must_use]
    pub const fn is_numeric(self) -> bool {
        matches!(
            self,
            Self::Integer | Self::Real | Self::Decimal | Self::Bit | Self::Boolean
        )
    }
}

ipc_dto! {
    /// The version an explorer opens (header of the dialog and of the window).
    pub struct ExplorerVersionDto {
        pub version_id: String,
        pub plan_id: String,
        pub plan_name: String,
        pub server_id: String,
        pub server_name: String,
        /// The database dumped (`shop`), when known.
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub database: Option<String>,
        pub engine: DbEngine,
        pub created_at: String,
        /// Size of the `.sql` (uncompressed).
        pub dump_bytes: u64,
    }
}

ipc_dto! {
    /// A table of the dump, from the index of the version (SDD §12.3).
    pub struct ExplorerPreviewTableDto {
        pub name: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub rows: Option<u64>,
        /// Bytes of its section in the `.sql`.
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub dump_bytes: Option<u64>,
        /// Estimated size of the table in SQLite, converted whole.
        pub estimated_bytes: u64,
    }
}

ipc_dto! {
    /// `PreviewDataExplorer`: what the dialog before opening needs.
    pub struct ExplorerPreviewDto {
        pub version: ExplorerVersionDto,
        /// MySQL/MariaDB and PostgreSQL dumps can be explored.
        pub supported: bool,
        /// Why not (`notDatabase`, `engine`, `unavailable`).
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub unsupported_reason: Option<String>,
        /// The version has an index: the tables come with rows and sizes.
        pub has_index: bool,
        pub tables: Vec<ExplorerPreviewTableDto>,
        pub views: u32,
        pub routines: u32,
        pub triggers: u32,
        /// Estimated size of everything in SQLite.
        pub estimated_bytes: u64,
        /// Free space where the temporary database goes.
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub free_bytes: Option<u64>,
        /// An explorer of this version already open (reuse it).
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub open_explorer_id: Option<String>,
    }
}

ipc_dto! {
    /// A column of a converted table (tab "Estructura").
    pub struct ExplorerColumnDto {
        pub name: String,
        pub original_type: String,
        /// `INTEGER`, `REAL`, `TEXT`, `BLOB` or `""` (no affinity).
        pub sqlite_type: String,
        pub kind: ColumnKindDto,
        pub nullable: bool,
        pub primary_key: bool,
    }
}

ipc_dto! {
    pub struct ExplorerIndexDto {
        pub name: String,
        pub columns: Vec<String>,
        pub unique: bool,
        /// Created in the temporary database.
        pub created: bool,
    }
}

ipc_dto! {
    /// A table of an explorer: its progress while it converts and its structure.
    pub struct ExplorerTableDto {
        pub name: String,
        pub state: ExplorerTableStateDto,
        /// Rows converted (so far).
        pub rows: u64,
        /// Rows in the dump, from the index.
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub rows_expected: Option<u64>,
        /// Bytes in the temporary database.
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub bytes: Option<u64>,
        /// Only a sample: the dump has more rows.
        pub sampled: bool,
        pub columns: Vec<ExplorerColumnDto>,
        pub primary_key: Vec<String>,
        pub indexes: Vec<ExplorerIndexDto>,
        /// The original `CREATE TABLE`.
        pub create_sql: String,
        pub warnings: Vec<String>,
    }
}

ipc_dto! {
    /// A view, routine or trigger of the dump: listed with its SQL, not converted.
    pub struct ExplorerObjectDto {
        pub kind: String,
        pub name: String,
        pub sql: String,
    }
}

ipc_dto! {
    /// Progress of a conversion (`explorer://progress`, ≤ 10 Hz while it runs, and once more
    /// with the final state).
    pub struct ExplorerProgressDto {
        pub explorer_id: String,
        pub state: ExplorerStateDto,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub current_table: Option<String>,
        pub tables_done: u32,
        pub tables_total: u32,
        pub rows_done: u64,
        pub bytes_done: u64,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub bytes_total: Option<u64>,
        /// Rows of each table (name, rows so far).
        pub tables: Vec<ExplorerTableProgressDto>,
    }
}

ipc_dto! {
    pub struct ExplorerTableProgressDto {
        pub name: String,
        pub state: ExplorerTableStateDto,
        pub rows: u64,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub rows_expected: Option<u64>,
    }
}

ipc_dto! {
    /// Limits of the SQL of an explorer.
    pub struct ExplorerLimitsDto {
        pub timeout_ms: u64,
        pub max_rows: u32,
        pub max_rows_cap: u32,
    }
}

ipc_dto! {
    /// `GetDataExplorer`: an open explorer.
    pub struct ExplorerSessionDto {
        pub id: String,
        pub version: ExplorerVersionDto,
        pub state: ExplorerStateDto,
        pub progress: ExplorerProgressDto,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub sample_rows: Option<u64>,
        pub create_indexes: bool,
        pub tables: Vec<ExplorerTableDto>,
        pub objects: Vec<ExplorerObjectDto>,
        pub warnings: Vec<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub error: Option<String>,
        /// Size of the temporary database.
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub db_bytes: Option<u64>,
        pub opened_at: String,
        pub limits: ExplorerLimitsDto,
    }
}

/// A cell of the sheet or of a result (cut to a limit; the inspector reads it whole).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(
        tag = "kind",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )
)]
pub enum ExplorerCellDto {
    Null,
    /// 64-bit integers travel as text (JavaScript numbers lose precision beyond 2^53).
    Integer {
        value: String,
    },
    Real {
        value: String,
    },
    Text {
        value: String,
        /// Characters of the whole text when it was cut.
        #[cfg_attr(
            feature = "ipc",
            serde(default, skip_serializing_if = "Option::is_none"),
            specta(optional)
        )]
        full_length: Option<u64>,
    },
    Blob {
        size: u64,
        /// The first bytes, in hexadecimal.
        head: String,
        /// `image/png`… when the bytes are an image.
        #[cfg_attr(
            feature = "ipc",
            serde(default, skip_serializing_if = "Option::is_none"),
            specta(optional)
        )]
        mime: Option<String>,
    },
}

ipc_dto! {
    /// A row of a page (`rowid` to read a whole cell) or of a result.
    pub struct ExplorerRowDto {
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub rowid: Option<String>,
        pub cells: Vec<ExplorerCellDto>,
    }
}

ipc_dto! {
    pub struct ExplorerResultColumnDto {
        pub name: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub sqlite_type: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub kind: Option<ColumnKindDto>,
    }
}

ipc_dto! {
    /// `BrowseExplorerTable`: a page of a table and how many rows match the filters.
    pub struct ExplorerRowsDto {
        pub columns: Vec<ExplorerResultColumnDto>,
        pub rows: Vec<ExplorerRowDto>,
        pub total: u64,
        pub offset: u64,
    }
}

ipc_dto! {
    /// `GetExplorerCell`: a whole cell (the inspector).
    pub struct ExplorerCellValueDto {
        /// `null`, `integer`, `real`, `text` or `blob`.
        pub kind: String,
        /// Numbers and text.
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub text: Option<String>,
        /// BLOB in base64.
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub base64: Option<String>,
        pub size: u64,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub mime: Option<String>,
        /// Bigger than the inspector limit: only the beginning came.
        pub truncated: bool,
    }
}

/// `'ok' | 'readOnly' | 'error' | 'timeout' | 'stopped'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum ExplorerQueryStatusDto {
    Ok,
    /// The statement tried to write: "Para modificar datos, restaura la versión…".
    ReadOnly,
    Error,
    Timeout,
    Stopped,
}

ipc_dto! {
    /// `RunExplorerQuery`: the result of a statement.
    pub struct ExplorerQueryResultDto {
        pub status: ExplorerQueryStatusDto,
        /// The message of SQLite (errors).
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub message: Option<String>,
        pub columns: Vec<ExplorerResultColumnDto>,
        pub rows: Vec<ExplorerRowDto>,
        /// The row limit cut the result.
        pub truncated: bool,
        pub max_rows: u32,
        pub elapsed_ms: u64,
    }
}

/// `'csv' | 'json'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum ExportFormatDto {
    Csv,
    Json,
}

ipc_dto! {
    /// `ExportExplorerResult`: the whole result as a file (the UI downloads it).
    pub struct ExplorerExportDto {
        pub file_name: String,
        pub mime: String,
        pub content: String,
        pub rows: u64,
        pub truncated: bool,
        pub status: ExplorerQueryStatusDto,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub message: Option<String>,
    }
}
