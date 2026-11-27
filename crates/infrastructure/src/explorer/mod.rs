//! The data explorer of a dump (SDD §14.13): the converters (engines → `DumpConverter`), the
//! read-only sandbox (`SqlSandbox`), the workspace (`staging/explore/<id>.sqlite`) and the
//! runtime that runs one conversion at a time.

mod converter;
mod runtime;
mod sandbox;
mod workspace;

pub use converter::EngineDumpConverter;
pub use runtime::TokioExplorerRuntime;
pub use sandbox::SqliteSandbox;
pub use workspace::{EXPLORE_DIR, LocalExplorerWorkspace};

use std::sync::Arc;

use arka_application::ports::DumpConverters;

/// The converters of MySQL/MariaDB and PostgreSQL.
#[must_use]
pub fn default_converters() -> DumpConverters {
    DumpConverters::new()
        .with(Arc::new(EngineDumpConverter::mysql()))
        .with(Arc::new(EngineDumpConverter::postgres()))
}

#[cfg(test)]
mod tests;
