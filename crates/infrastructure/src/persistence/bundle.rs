//! Every persistence component over one database, ready for the composition root.

use std::path::PathBuf;
use std::sync::Arc;

use arka_application::FireCalendar;
use arka_application::ports::Clock;

use super::{
    ActivityProjector, CatalogProjector, Database, ProjectionRunner, RestoreProjector,
    SchematicProjector, SqliteActivityLog, SqliteActivityReader, SqliteCatalogReader,
    SqliteImageRepository, SqliteOutbox, SqlitePlanRepository, SqliteRestoreReader,
    SqliteRestoreRepository, SqliteRunRepository, SqliteSchematicReader,
    SqliteServerGroupRepository, SqliteServerRepository, SqliteSettingsRepository,
    SqliteTransactionScope, SqliteVersionRepository,
};

/// The SQLite adapters of every persistence port, sharing one [`Database`].
///
/// ```ignore
/// let db = Database::open(app_support.join("arka.db")).await?;
/// let p = Persistence::new(db, home.join("ArkaBackups"), calendar, clock);
/// // AppContext { servers: p.servers.clone(), …, schematic: p.schematic.clone(), … }
/// // CommandBus::builder(p.scope.clone())
/// // OutboxRelay::new(p.db.clone(), bus).with_projections(p.projections.clone()).spawn(cancel)
/// ```
#[derive(Clone)]
pub struct Persistence {
    pub db: Database,
    pub servers: Arc<SqliteServerRepository>,
    pub server_groups: Arc<SqliteServerGroupRepository>,
    pub plans: Arc<SqlitePlanRepository>,
    pub runs: Arc<SqliteRunRepository>,
    pub versions: Arc<SqliteVersionRepository>,
    pub settings: Arc<SqliteSettingsRepository>,
    pub outbox: Arc<SqliteOutbox>,
    /// Uploaded icons (SDD §6.10.1).
    pub images: Arc<SqliteImageRepository>,
    /// Restore jobs (SDD §6.12).
    pub restores: Arc<SqliteRestoreRepository>,
    /// History of the restores (`rm_restores`).
    pub restore_history: Arc<SqliteRestoreReader>,
    pub schematic: Arc<SqliteSchematicReader>,
    pub catalog: Arc<SqliteCatalogReader>,
    pub activity: Arc<SqliteActivityReader>,
    /// System entries of the activity log (not domain events).
    pub activity_log: Arc<SqliteActivityLog>,
    /// `TransactionScope` for `CommandBus::builder`.
    pub scope: Arc<SqliteTransactionScope>,
    /// The destinations (SDD §6.11): aggregate, `rm_destinations` and the copies.
    pub destinations: Arc<crate::storage::SqliteDestinationRepository>,
    /// The transfers between destinations (SDD §6.11.2).
    pub transfers: Arc<crate::storage::SqliteTransferRepository>,
    /// The schematic projector (also inside `projections`), to record probe latencies.
    pub schematic_projector: Arc<SchematicProjector>,
    /// Schematic + catalog + activity + restore projectors, for the `OutboxRelay`.
    pub projections: ProjectionRunner,
}

impl Persistence {
    /// `default_root`: repository root until the user chooses one. `calendar` and `clock`
    /// compute `next_run_at` (use the scheduler's calendar).
    #[must_use]
    pub fn new(
        db: Database,
        default_root: PathBuf,
        calendar: Arc<dyn FireCalendar>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let schematic_projector = Arc::new(SchematicProjector::new(db.clone()));
        let projections = ProjectionRunner::new(db.clone())
            .with(schematic_projector.clone())
            .with(Arc::new(CatalogProjector::new(db.clone())))
            .with(Arc::new(ActivityProjector::new(db.clone())))
            .with(Arc::new(RestoreProjector::new(db.clone())))
            // The read models of the Containers tab.
            .with(Arc::new(crate::containers::ContainerMapProjector::new(
                db.clone(),
            )))
            // `rm_space` and `rm_alerts`.
            .with(Arc::new(crate::space::SpaceProjector::new(db.clone())))
            .with(Arc::new(crate::alerts::AlertsProjector::new(db.clone())))
            // `rm_destinations` and the copies of `rm_versions` (after the catalog).
            .with(Arc::new(crate::storage::StorageProjector::new(db.clone())))
            // `rm_destination_stats`.
            .with(Arc::new(crate::storage::DestinationStatsProjector::new(
                db.clone(),
            )))
            // `rm_drills` (after the catalog: the names of the versions).
            .with(Arc::new(crate::drill::DrillProjector::new(db.clone())))
            // the charts: `rm_plan_stats` and `rm_storage_history`.
            .with(Arc::new(crate::stats::StatsProjector::new(db.clone())));
        Self {
            servers: Arc::new(SqliteServerRepository::new(db.clone())),
            server_groups: Arc::new(SqliteServerGroupRepository::new(db.clone())),
            plans: Arc::new(SqlitePlanRepository::new(db.clone())),
            runs: Arc::new(SqliteRunRepository::new(db.clone())),
            versions: Arc::new(SqliteVersionRepository::new(db.clone())),
            settings: Arc::new(SqliteSettingsRepository::new(db.clone(), default_root)),
            outbox: Arc::new(SqliteOutbox::new(db.clone())),
            images: Arc::new(SqliteImageRepository::new(db.clone())),
            restores: Arc::new(SqliteRestoreRepository::new(db.clone())),
            restore_history: Arc::new(SqliteRestoreReader::new(db.clone())),
            schematic: Arc::new(
                SqliteSchematicReader::new(db.clone()).with_calendar(calendar, clock),
            ),
            catalog: Arc::new(SqliteCatalogReader::new(db.clone())),
            activity: Arc::new(SqliteActivityReader::new(db.clone())),
            activity_log: Arc::new(SqliteActivityLog::new(db.clone())),
            scope: Arc::new(SqliteTransactionScope::new(db.clone())),
            destinations: Arc::new(crate::storage::SqliteDestinationRepository::new(db.clone())),
            transfers: Arc::new(crate::storage::SqliteTransferRepository::new(db.clone())),
            schematic_projector,
            projections,
            db,
        }
    }
}
