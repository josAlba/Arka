//! SQLite persistence (ADR-005, SDD §13): the database, the repositories of the write side,
//! the outbox, the projectors of the read models and the readers.

mod bundle;
pub(crate) mod codec;
mod database;
pub(crate) mod model;
mod projections;
mod readers;
pub(crate) mod repos;
pub(crate) mod tx;

pub use bundle::Persistence;
pub use database::{Database, DatabaseOptions};
pub use projections::{
    ActivityProjector, CatalogProjector, ProjectionRunner, RebuildableProjector, RestoreProjector,
    SchematicProjector, SqliteActivityLog,
};
pub use readers::{
    SqliteActivityReader, SqliteCatalogReader, SqliteRestoreReader, SqliteSchematicReader,
};
pub use repos::SqliteBackgroundStore;
pub use repos::SqliteRestoreRepository;
pub use repos::SqliteUiPreferencesStore;
pub use repos::{
    PendingBatch, SqliteImageRepository, SqliteOutbox, SqlitePlanRepository, SqliteRunRepository,
    SqliteServerGroupRepository, SqliteServerRepository, SqliteSettingsRepository,
    SqliteVersionRepository, StoredEvent,
};
pub use tx::SqliteTransactionScope;
