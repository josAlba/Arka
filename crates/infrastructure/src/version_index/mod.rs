//! The index of each version (SDD §12.3) over SQLite: one small database per version,
//! `index.sqlite` inside the zip and `<version>.index.sqlite` next to it.
//!
//! - [`SqliteIndexWriter`] creates it in the staging area while the zip is built (the rows of
//!   the files in batches, the rest when it closes) with `PRAGMA user_version = 1`.
//! - [`SqliteIndexReader`] opens the sidecar read-only; if it is missing it extracts the copy
//!   of the zip and regenerates the sidecar (or, if the destination cannot be written, keeps
//!   it in a private temporary folder). Versions without index answer `None`.
//! - Dates are Unix seconds (UTC) and fingerprints lowercase hex, so any SQLite viewer can
//!   read and compare them.

mod host;
mod reader;
mod schema;
mod tree;
mod writer;

pub use host::{index_host, os_version};
pub use reader::SqliteIndexReader;
/// Read access to one index file (`RebuildCatalog` reads the sidecars, SDD §12.3).
pub(crate) use reader::{close as close_index, open as open_index, read_meta as read_index_meta};
pub use schema::SCHEMA;
pub(crate) use tree::{
    TreeColumns, create_tree, file_counts, finish_tree, insert_tree_files, read_dedup,
};
pub use writer::SqliteIndexWriter;

use arka_application::ports::IndexError;
use chrono::{DateTime, Utc};

pub(crate) fn db_error(e: &sqlx::Error) -> IndexError {
    match e {
        sqlx::Error::Database(d) if d.message().contains("not a database") => {
            IndexError::Corrupt(d.message().to_owned())
        }
        other => IndexError::Io(other.to_string()),
    }
}

pub(crate) fn io_error(e: &std::io::Error, context: &std::path::Path) -> IndexError {
    IndexError::Io(format!("{}: {e}", context.display()))
}

pub(crate) fn secs(at: Option<DateTime<Utc>>) -> Option<i64> {
    at.map(|a| a.timestamp())
}

pub(crate) fn time(secs: Option<i64>) -> Option<DateTime<Utc>> {
    secs.and_then(|s| DateTime::<Utc>::from_timestamp(s, 0))
}

pub(crate) fn to_i64(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

pub(crate) fn to_u64(n: Option<i64>) -> Option<u64> {
    n.and_then(|n| u64::try_from(n).ok())
}

#[cfg(test)]
mod tests;
