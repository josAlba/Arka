//! Ports of the restore drills (SDD §10.11).

use std::collections::BTreeMap;
use std::path::Path;

use arka_domain::drill::{
    DEFAULT_EVERY_DAYS, DrillCadence, LastDrill, PlanCadence, RestoreDrill, TestServerChoice,
};
use arka_domain::inventory::AccessKind;
use arka_domain::shared::{DrillId, PlanId, ServerId, VersionId};
use arka_domain::tasks::DbName;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::dto::DrillDto;
use crate::AppError;
use crate::dto::Page;
use crate::ports::{PageRequest, RepoError, StoreError};

/// The global settings of the drills (Ajustes → Prueba de restauración).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrillSettings {
    /// Scheduled drills on (manual ones always work).
    pub enabled: bool,
    /// Days between two drills of a task (1..=365).
    pub every_days: u16,
    /// Where database versions are really restored (`None`: only the SQLite conversion).
    pub test_server: Option<ServerId>,
}

impl Default for DrillSettings {
    /// Every 30 days, no test server.
    fn default() -> Self {
        Self {
            enabled: true,
            every_days: DEFAULT_EVERY_DAYS,
            test_server: None,
        }
    }
}

impl DrillSettings {
    /// The global cadence.
    #[must_use]
    pub fn cadence(&self) -> DrillCadence {
        if self.enabled {
            DrillCadence::every(self.every_days).unwrap_or_default()
        } else {
            DrillCadence::OFF
        }
    }
}

/// The settings of one task (inherit by default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PlanDrillSettings {
    pub cadence: PlanCadence,
    pub test_server: TestServerChoice,
}

impl PlanDrillSettings {
    /// Nothing of its own.
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Where the settings live.
#[async_trait]
pub trait DrillStore: Send + Sync {
    async fn settings(&self) -> Result<DrillSettings, RepoError>;
    async fn save_settings(&self, settings: &DrillSettings) -> Result<(), RepoError>;
    /// The settings of every task that has its own.
    async fn plans(&self) -> Result<BTreeMap<PlanId, PlanDrillSettings>, RepoError>;
    /// Default settings remove the row.
    async fn save_plan(&self, plan: PlanId, settings: &PlanDrillSettings) -> Result<(), RepoError>;
}

/// The finished drills (write side).
#[async_trait]
pub trait DrillRepository: Send + Sync {
    /// Saves a finished drill and its events (outbox) in one transaction.
    async fn save(&self, drill: &mut RestoreDrill) -> Result<(), RepoError>;
    /// The last drill of every task (the cadence).
    async fn last_by_plan(&self) -> Result<BTreeMap<PlanId, LastDrill>, RepoError>;
}

/// The temporary database of a drill on the test server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestDatabase {
    pub server: ServerId,
    pub access: AccessKind,
    pub database: DbName,
}

/// A drill in progress: written before it touches anything, removed when it ends, so the
/// start-up purge cleans what a crash left (its staging folder and its test database).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalEntry {
    pub drill: DrillId,
    pub version: VersionId,
    pub test_database: Option<TestDatabase>,
    pub started_at: DateTime<Utc>,
}

#[async_trait]
pub trait DrillJournal: Send + Sync {
    async fn begin(&self, entry: &JournalEntry) -> Result<(), RepoError>;
    async fn end(&self, drill: DrillId) -> Result<(), RepoError>;
    async fn leftovers(&self) -> Result<Vec<JournalEntry>, RepoError>;
}

/// Filters of `ListDrills`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DrillFilter {
    pub plan: Option<PlanId>,
    pub version: Option<VersionId>,
}

/// The history of the drills (read model `rm_drills`).
#[async_trait]
pub trait DrillReader: Send + Sync {
    /// Newest first.
    async fn list(
        &self,
        filter: &DrillFilter,
        page: PageRequest,
    ) -> Result<Page<DrillDto>, RepoError>;
}

/// SHA-256 of a file of this computer (the extracted sample), off the async runtime.
#[async_trait]
pub trait FileDigester: Send + Sync {
    /// Lowercase hex.
    async fn sha256(&self, path: &Path) -> Result<String, StoreError>;
}

/// A drill to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrillJob {
    pub id: DrillId,
    pub version: VersionId,
    pub trigger: arka_domain::drill::DrillTrigger,
}

/// Runs the drills one at a time (its own semaphore of 1), in the background.
pub trait DrillRunner: Send + Sync {
    /// Queues `job` (the progress registry already knows it).
    fn submit(&self, job: DrillJob) -> Result<(), AppError>;
    /// Cancels a queued or running drill; `false` if unknown.
    fn cancel(&self, drill: DrillId) -> bool;
}
