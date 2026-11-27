//! The ports only restores use (SDD §11.5), assembled by the composition root next to the
//! [`crate::AppContext`].

use std::sync::Arc;

use crate::ports::{
    ArchiveReader, RestoreExecutor, RestoreReader, RestoreRegistry, VersionIndexReader,
};

/// Restore-specific ports of the command and query handlers.
#[derive(Clone)]
pub struct RestoreContext {
    /// Runs the jobs (the app's `RunExecutor`, sharing its server semaphores).
    pub executor: Arc<dyn RestoreExecutor>,
    /// Database restorers and file writers by access kind.
    pub registry: Arc<RestoreRegistry>,
    /// Reads versions (entries and manifest) for the wizard and the pipeline.
    pub archives: Arc<dyn ArchiveReader>,
    /// History of the restores (`rm_restores`).
    pub reader: Arc<dyn RestoreReader>,
    /// The index of each version (SDD §12.3): the restore tree with real dates and sizes,
    /// the report, the search and the comparison.
    pub index: Arc<dyn VersionIndexReader>,
    /// Free space where a restore writes (SDD §10.9); `None`: not checked.
    pub space: Option<Arc<dyn crate::space::ports::SpaceGauge>>,
}
