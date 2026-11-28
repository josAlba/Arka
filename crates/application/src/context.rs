//! Everything the handlers need, assembled once by the composition root (`app/src/wiring.rs`).

use std::sync::Arc;

use arka_domain::catalog::BackupVersion;
use arka_domain::services::{
    DestinationRetention, NextFireCalculator, RetentionDecision, RetentionEvaluator,
};
use arka_domain::shared::{DestinationId, VersionId};
use arka_domain::tasks::{RetentionPolicy, Schedule};
use chrono::{DateTime, TimeZone, Utc};

use crate::ports::{
    ActivityReader, CatalogReader, Clock, ConnectorRegistry, DestinationStore, ImageNormalizer,
    ImageRepository, OutboxWriter, PlanRepository, RestoreRepository, RunExecutor, RunLogReader,
    RunRepository, SchematicReader, SecretStore, ServerGroupRepository, ServerRepository,
    SettingsRepository, StagingArea, SystemInfo, VersionRepository,
};

/// The calendar of the Mac: fire times in the time zone the scheduler uses (so previews
/// match real fires), and the same days / weeks / months / years for GFS retention.
pub trait FireCalendar: Send + Sync {
    /// The next `count` fires strictly after `after`.
    fn upcoming(
        &self,
        schedule: &Schedule,
        after: DateTime<Utc>,
        count: usize,
    ) -> Vec<DateTime<Utc>>;

    /// [`RetentionEvaluator::evaluate_in`] with this calendar's time zone.
    fn retention(
        &self,
        policy: &RetentionPolicy,
        versions: &[BackupVersion],
        now: DateTime<Utc>,
        just_created: Option<VersionId>,
    ) -> RetentionDecision;

    /// [`DestinationRetention::evaluate_in`] with this calendar's time zone (SDD §7.4).
    fn destination_retention(
        &self,
        policy: &RetentionPolicy,
        versions: &[BackupVersion],
        destination: DestinationId,
        is_primary: bool,
        now: DateTime<Utc>,
        just_created: Option<VersionId>,
    ) -> RetentionDecision;
}

impl<Tz> FireCalendar for NextFireCalculator<Tz>
where
    Tz: TimeZone + Send + Sync,
    Tz::Offset: Send + Sync,
{
    fn upcoming(
        &self,
        schedule: &Schedule,
        after: DateTime<Utc>,
        count: usize,
    ) -> Vec<DateTime<Utc>> {
        Self::upcoming(self, schedule, after, count)
    }

    fn retention(
        &self,
        policy: &RetentionPolicy,
        versions: &[BackupVersion],
        now: DateTime<Utc>,
        just_created: Option<VersionId>,
    ) -> RetentionDecision {
        RetentionEvaluator::evaluate_in(self.time_zone(), policy, versions, now, just_created)
    }

    fn destination_retention(
        &self,
        policy: &RetentionPolicy,
        versions: &[BackupVersion],
        destination: DestinationId,
        is_primary: bool,
        now: DateTime<Utc>,
        just_created: Option<VersionId>,
    ) -> RetentionDecision {
        DestinationRetention::evaluate_in(
            self.time_zone(),
            policy,
            versions,
            destination,
            is_primary,
            now,
            just_created,
        )
    }
}

/// The ports shared by command and query handlers. Each handler keeps only the ones it uses.
#[derive(Clone)]
pub struct AppContext {
    // Write side.
    pub servers: Arc<dyn ServerRepository>,
    pub server_groups: Arc<dyn ServerGroupRepository>,
    pub plans: Arc<dyn PlanRepository>,
    pub runs: Arc<dyn RunRepository>,
    pub versions: Arc<dyn VersionRepository>,
    pub settings: Arc<dyn SettingsRepository>,
    pub outbox: Arc<dyn OutboxWriter>,
    /// Uploaded icons (SDD §6.10.1).
    pub images: Arc<dyn ImageRepository>,
    /// Restore jobs (SDD §6.12): the schematic shows "Restaurando" on the resources they
    /// write into.
    pub restores: Arc<dyn RestoreRepository>,
    // Read side.
    pub schematic: Arc<dyn SchematicReader>,
    pub catalog: Arc<dyn CatalogReader>,
    pub activity: Arc<dyn ActivityReader>,
    // Outside world.
    pub connectors: Arc<ConnectorRegistry>,
    /// Where versions are built and verified before they are delivered.
    pub staging: Arc<dyn StagingArea>,
    /// Where versions are kept (this Mac's repository; ADR-011).
    pub destination: Arc<dyn DestinationStore>,
    pub secrets: Arc<dyn SecretStore>,
    pub clock: Arc<dyn Clock>,
    pub system: Arc<dyn SystemInfo>,
    pub executor: Arc<dyn RunExecutor>,
    /// Detailed log of each run (`GetRunDetail`).
    pub run_logs: Arc<dyn RunLogReader>,
    /// `NextFireCalculator::new(chrono::Local)` in the app, UTC in tests.
    pub calendar: Arc<dyn FireCalendar>,
    /// Decodes uploads into normalised PNGs.
    pub image_normalizer: Arc<dyn ImageNormalizer>,
}
