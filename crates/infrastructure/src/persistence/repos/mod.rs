//! Write side: repositories of the aggregates, the outbox and the settings.

mod background;
mod images;
pub(crate) mod outbox;
mod plans;
mod restores;
mod runs;
mod server_groups;
mod servers;
mod settings;
mod ui_prefs;
mod versions;

pub use background::SqliteBackgroundStore;
pub use images::SqliteImageRepository;
pub use outbox::{PendingBatch, SqliteOutbox, StoredEvent};
pub use plans::SqlitePlanRepository;
pub use restores::SqliteRestoreRepository;
pub(crate) use restores::load as load_restore;
pub use runs::SqliteRunRepository;
pub use server_groups::SqliteServerGroupRepository;
pub use servers::SqliteServerRepository;
pub use settings::SqliteSettingsRepository;
pub use ui_prefs::SqliteUiPreferencesStore;
pub use versions::SqliteVersionRepository;
