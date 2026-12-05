//! Ports (SDD §11.1): traits the infrastructure implements. Handlers receive them as
//! `Arc<dyn Port>`.

mod bandwidth;
mod connectors;
mod errors;
mod explorer;
mod images;
mod readers;
mod repositories;
mod restore;
mod storage;
mod system;
mod version_index;

pub use bandwidth::{
    BandwidthDirection, BandwidthGovernor, BandwidthScope, BandwidthTrace, Throttle, eta_seconds,
};
pub use connectors::{
    AccessTestReport, AccessTester, ConnectorRegistry, DatabaseDumper, DatabaseInfo, DbCatalog,
    DbObjectStats, DumpStats, DumpWarning, EntryStream, FileFilter, FileListing, FileSource,
    FileStat, HealthProbe, HealthReport, IgnoreFileReport, IgnoreReport, IgnoreWarning,
    IgnoredEntry, ListingObserver, ListingProgress, RemoteEntry, ResolvedAccess, TableDumpDetail,
    TableDumpStats, TableInfo, Transfer, TransferContext, secret_refs,
};
pub use connectors::{DockerVolumeInfo, DockerVolumes, VolumeUserInfo};
pub use errors::{
    ArchiveError, ConnectorError, ConnectorErrorKind, RepoError, SecretError, StoreError,
};
pub use explorer::{
    BrowseTableRequest, ColumnFilter, ColumnKind, ConversionReport, ConvertOptions,
    ConvertedColumn, ConvertedIndex, ConvertedTable, DumpConverter, DumpConverters,
    ExplorerRuntime, ExplorerWorkspace, FilterOp, QueryLimits, QueryOutcome, QueryResult, RowPage,
    SandboxColumn, SandboxRow, SandboxTable, SortKey, SqlCell, SqlSandbox, SqlValue,
    UnconvertedObject,
};
pub use images::{ImageError, ImageNormalizer, ImageRepository, NormalizedImage, StoredImage};
pub use readers::{
    ActiveRunRow, ActivityFilter, ActivityPageRequest, ActivityReader, CatalogReader,
    FinishedRunFilter, LastRunRow, PageRequest, RepositoryUsage, ResourceRow, SchematicReader,
    ServerGroupRow, ServerRow, SourceVolumeRow, VersionFilter,
};
pub use repositories::{
    OutboxWriter, PlanRepository, RunRepository, ServerGroupRepository, ServerRepository, Settings,
    SettingsRepository, VersionRepository, Versioned,
};
pub use restore::{
    ArchiveEntries, ArchiveEntryInfo, ArchiveEntryKind, ArchiveReader, BackupLauncher,
    DatabaseCreation, DatabaseRestorer, DbRestoreStats, FileWriter, ManifestTable, RemoteStat,
    RestoreExecutor, RestoreReader, RestoreRegistry, RestoreRepository, ServerSlot, ServerSlots,
    VersionManifest, VersionReader,
};
pub use storage::{
    ArchiveOptions, ArchiveSummary, ArchiveWriter, Archiver, BrowseEntry, Delivery,
    DestinationStore, EntryMeta, EntryStats, META_DIR, RepositoryStatus, StagingArea, StoredFile,
    VerifiedArchive, valid_meta_name,
};
pub use system::{
    Clock, PowerAssertion, PowerGuard, ProgressRegistry, ProgressSink, ProgressUpdate, RunExecutor,
    RunLogLevel, RunLogLine, RunLogReader, SecretStore, Sleeper, SystemInfo,
};
pub use version_index::{
    DirScope, FileChange, FileDiff, FilePattern, INDEX_FORMAT_VERSION, INDEX_STAGING_NAME,
    INDEX_ZIP_ENTRY, IndexBackup, IndexComparison, IndexDirEntry, IndexError, IndexFile,
    IndexFileKind, IndexFileStatus, IndexHost, IndexIgnoreFile, IndexLogLine, IndexMeta,
    IndexObject, IndexPhase, IndexPlan, IndexReport, IndexServer, IndexTable, IndexTreeStats,
    IndexWarning, TableDiff, VersionIndexReader, VersionIndexSink, VersionIndexWriter,
    index_sidecar_name,
};
