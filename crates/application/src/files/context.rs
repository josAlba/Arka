//! Everything the file explorer handlers need, assembled by the composition root.

use std::sync::Arc;

use super::ports::{ContentHasher, LocalFileInspector, RemoteFsRegistry, TransferQueue};
use crate::ops::ports::ActivityRecorder;
use crate::ports::{
    ArchiveReader, CatalogReader, Clock, DestinationStore, PlanRepository, SecretStore,
    ServerRepository, VersionIndexReader, VersionRepository,
};

/// The ports of the file explorer. Each handler keeps only the ones it uses.
#[derive(Clone)]
pub struct FilesContext {
    pub servers: Arc<dyn ServerRepository>,
    pub plans: Arc<dyn PlanRepository>,
    pub secrets: Arc<dyn SecretStore>,
    /// SFTP, FTP/FTPS and local folders.
    pub fs: Arc<RemoteFsRegistry>,
    pub transfers: Arc<dyn TransferQueue>,
    pub local: Arc<dyn LocalFileInspector>,
    pub hasher: Arc<dyn ContentHasher>,
    /// Audit (category `files`): path and size, never the content.
    pub activity: Arc<dyn ActivityRecorder>,
    // "Versiones en las copias" (SDD §12.3).
    pub catalog: Arc<dyn CatalogReader>,
    pub versions: Arc<dyn VersionRepository>,
    pub index: Arc<dyn VersionIndexReader>,
    pub archives: Arc<dyn ArchiveReader>,
    pub destination: Arc<dyn DestinationStore>,
    pub clock: Arc<dyn Clock>,
}
