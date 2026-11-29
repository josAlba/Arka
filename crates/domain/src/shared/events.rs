//! Domain events of every aggregate, collected with `pull_events()` and stored in the outbox.

use chrono::{DateTime, Utc};

use super::DrillId;
use super::{
    Appearance, ByteSize, DestinationId, IdentityColor, PlanId, RunId, ServerGroupId, ServerId,
    VersionFormat, VersionId,
};
use crate::catalog::{DedupStats, DeletionReason, RepositoryPath};
use crate::containers::ContainerEvent;
use crate::drill::{DrillMethod, DrillOutcome, DrillTrigger};
use crate::execution::{RunError, RunPhase, RunTrigger, SkipReason};
use crate::inventory::{
    AccessKind, Host, ServerBandwidth, ServerGroupName, ServerHealth, ServerName,
};
use crate::ops::{AlertEvent, SpaceEvent};
use crate::restore::RestoreEvent;
use crate::source_control::SourceControlEvent;
use crate::storage::StorageEvent;
use crate::tasks::{PlanName, RetentionPolicy, SourceKind};

/// Something that happened in the domain. Every variant carries `occurred_at`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DomainEvent {
    // --- Inventory -------------------------------------------------------------------------
    ServerRegistered {
        server_id: ServerId,
        name: ServerName,
        host: Host,
        accesses: Vec<AccessKind>,
        occurred_at: DateTime<Utc>,
    },
    /// Name, host, tags or the configuration of an existing access changed.
    ServerUpdated {
        server_id: ServerId,
        name: ServerName,
        host: Host,
        occurred_at: DateTime<Utc>,
    },
    AccessAdded {
        server_id: ServerId,
        access: AccessKind,
        occurred_at: DateTime<Utc>,
    },
    AccessRemoved {
        server_id: ServerId,
        access: AccessKind,
        occurred_at: DateTime<Utc>,
    },
    ServerHealthChanged {
        server_id: ServerId,
        previous: ServerHealth,
        current: ServerHealth,
        occurred_at: DateTime<Utc>,
    },
    ServerRemoved {
        server_id: ServerId,
        occurred_at: DateTime<Utc>,
    },
    /// The server changed group (`None` = "Sin grupo").
    ServerMovedToGroup {
        server_id: ServerId,
        from: Option<ServerGroupId>,
        to: Option<ServerGroupId>,
        occurred_at: DateTime<Utc>,
    },
    /// Colour and icon of a server changed (SDD §6.10.1).
    ServerAppearanceChanged {
        server_id: ServerId,
        previous: Appearance,
        appearance: Appearance,
        occurred_at: DateTime<Utc>,
    },
    ServerGroupCreated {
        group_id: ServerGroupId,
        name: ServerGroupName,
        /// `None` = the app accent.
        color: Option<IdentityColor>,
        occurred_at: DateTime<Utc>,
    },
    ServerGroupRenamed {
        group_id: ServerGroupId,
        previous: ServerGroupName,
        name: ServerGroupName,
        occurred_at: DateTime<Utc>,
    },
    /// Colour and icon of a group changed (`RecolorServerGroup` is one case of it).
    ServerGroupAppearanceChanged {
        group_id: ServerGroupId,
        previous: Appearance,
        appearance: Appearance,
        occurred_at: DateTime<Utc>,
    },
    /// The whole list of groups, in its new order.
    ServerGroupsReordered {
        order: Vec<ServerGroupId>,
        occurred_at: DateTime<Utc>,
    },
    ServerGroupDeleted {
        group_id: ServerGroupId,
        name: ServerGroupName,
        occurred_at: DateTime<Utc>,
    },
    /// The bandwidth limit of a server changed (SDD §10.17, audit; `None` = no limit).
    ServerBandwidthChanged {
        server_id: ServerId,
        from: Option<ServerBandwidth>,
        to: Option<ServerBandwidth>,
        occurred_at: DateTime<Utc>,
    },

    // --- Tasks -----------------------------------------------------------------------------
    PlanCreated {
        plan_id: PlanId,
        server_id: ServerId,
        name: PlanName,
        kind: SourceKind,
        occurred_at: DateTime<Utc>,
    },
    /// Name, source details, schedule or options changed.
    PlanUpdated {
        plan_id: PlanId,
        server_id: ServerId,
        occurred_at: DateTime<Utc>,
    },
    PlanEnabled {
        plan_id: PlanId,
        server_id: ServerId,
        occurred_at: DateTime<Utc>,
    },
    PlanDisabled {
        plan_id: PlanId,
        server_id: ServerId,
        occurred_at: DateTime<Utc>,
    },
    PlanDeleted {
        plan_id: PlanId,
        server_id: ServerId,
        occurred_at: DateTime<Utc>,
    },
    RetentionChanged {
        plan_id: PlanId,
        server_id: ServerId,
        previous: RetentionPolicy,
        current: RetentionPolicy,
        occurred_at: DateTime<Utc>,
    },
    /// Retention could not bring the plan under `max_total_size` without going below
    /// `min_keep` or deleting protected versions (SDD §7.2 step 4). Raised by the
    /// application after evaluating retention, not by an aggregate.
    RetentionQuotaExceeded {
        plan_id: PlanId,
        server_id: ServerId,
        kept_size: ByteSize,
        limit: ByteSize,
        occurred_at: DateTime<Utc>,
    },

    /// The destinations of the plan changed (SDD §6.3): its primary and its copies.
    TargetsChanged {
        plan_id: PlanId,
        server_id: ServerId,
        primary: DestinationId,
        copies: Vec<DestinationId>,
        occurred_at: DateTime<Utc>,
    },

    /// The backup mode of the plan changed (SDD §6.3.3, audit): only the next versions use
    /// the new format.
    PlanFormatChanged {
        plan_id: PlanId,
        server_id: ServerId,
        from: VersionFormat,
        to: VersionFormat,
        occurred_at: DateTime<Utc>,
    },

    // --- Execution -------------------------------------------------------------------------
    RunQueued {
        run_id: RunId,
        plan_id: PlanId,
        server_id: ServerId,
        trigger: RunTrigger,
        occurred_at: DateTime<Utc>,
    },
    /// The run started (attempt 1) or restarted after a retry (attempt > 1).
    RunStarted {
        run_id: RunId,
        plan_id: PlanId,
        server_id: ServerId,
        attempt: u8,
        occurred_at: DateTime<Utc>,
    },
    RunPhaseStarted {
        run_id: RunId,
        plan_id: PlanId,
        server_id: ServerId,
        phase: RunPhase,
        attempt: u8,
        occurred_at: DateTime<Utc>,
    },
    RunPhaseCompleted {
        run_id: RunId,
        plan_id: PlanId,
        server_id: ServerId,
        phase: RunPhase,
        attempt: u8,
        bytes: ByteSize,
        items: u64,
        occurred_at: DateTime<Utc>,
    },
    RunRetrying {
        run_id: RunId,
        plan_id: PlanId,
        server_id: ServerId,
        attempt: u8,
        error: RunError,
        occurred_at: DateTime<Utc>,
    },
    /// `Running → Cancelling`: cleanup is in progress.
    RunCancellationRequested {
        run_id: RunId,
        plan_id: PlanId,
        server_id: ServerId,
        occurred_at: DateTime<Utc>,
    },
    RunSucceeded {
        run_id: RunId,
        plan_id: PlanId,
        server_id: ServerId,
        version_id: VersionId,
        occurred_at: DateTime<Utc>,
    },
    RunFailed {
        run_id: RunId,
        plan_id: PlanId,
        server_id: ServerId,
        error: RunError,
        occurred_at: DateTime<Utc>,
    },
    RunCancelled {
        run_id: RunId,
        plan_id: PlanId,
        server_id: ServerId,
        occurred_at: DateTime<Utc>,
    },
    RunSkipped {
        run_id: RunId,
        plan_id: PlanId,
        server_id: ServerId,
        reason: SkipReason,
        occurred_at: DateTime<Utc>,
    },

    // --- Catalog ---------------------------------------------------------------------------
    VersionRecorded {
        version_id: VersionId,
        plan_id: PlanId,
        server_id: ServerId,
        run_id: RunId,
        file: RepositoryPath,
        stored_size: ByteSize,
        /// `Dedup` exactly when `dedup` is `Some` (ADR-013).
        format: VersionFormat,
        dedup: Option<DedupStats>,
        occurred_at: DateTime<Utc>,
    },
    VersionPinned {
        version_id: VersionId,
        plan_id: PlanId,
        occurred_at: DateTime<Utc>,
    },
    VersionUnpinned {
        version_id: VersionId,
        plan_id: PlanId,
        occurred_at: DateTime<Utc>,
    },
    VersionDeleted {
        version_id: VersionId,
        plan_id: PlanId,
        reason: DeletionReason,
        occurred_at: DateTime<Utc>,
    },
    VersionVerified {
        version_id: VersionId,
        plan_id: PlanId,
        occurred_at: DateTime<Utc>,
    },
    VersionCorruptDetected {
        version_id: VersionId,
        plan_id: PlanId,
        occurred_at: DateTime<Utc>,
    },
    VersionMissingDetected {
        version_id: VersionId,
        plan_id: PlanId,
        occurred_at: DateTime<Utc>,
    },

    // --- Restore ---------------------------------------------------------------------------
    /// Every event of a `RestoreJob` (SDD §6.12).
    Restore(RestoreEvent),

    // --- Containers ------------------------------------------------------------------------
    /// Every event of the Containers context (SDD §6.8, §6.9) and of the monitoring mode.
    Containers(ContainerEvent),

    // --- SourceControl ---------------------------------------------------------------------
    /// Every event of the Git repositories of the servers (SDD §6.14).
    SourceControl(SourceControlEvent),

    // --- Storage ---------------------------------------------------------------------------
    /// The destinations and the copies of the versions in them (SDD §6.5, §6.11).
    Storage(StorageEvent),

    // --- Ops -------------------------------------------------------------------------------
    /// The free space of a server, of this computer or of a destination (SDD §10.9).
    Space(SpaceEvent),
    /// The notification centre (SDD §10.10).
    Alert(AlertEvent),

    // --- Daily ops (SDD §10.12–§10.14) --------------------------------------------------
    /// The scripts before / after the copy of a task changed (SDD §10.12): audited, because
    /// they run code on a server. `before` / `after` are the new commands as displayed
    /// (`None`: no script); secrets can not be in them.
    PlanHooksChanged {
        plan_id: PlanId,
        server_id: ServerId,
        before: Option<String>,
        after: Option<String>,
        occurred_at: DateTime<Utc>,
    },

    // --- Restore drills ----------------------------------------------------------
    /// A restore drill of a version ended (SDD §10.11): passed, failed or skipped.
    VersionDrilled {
        drill_id: DrillId,
        version_id: VersionId,
        /// When the drilled version was made ("la copia del 26/11").
        version_created_at: DateTime<Utc>,
        plan_id: PlanId,
        server_id: ServerId,
        trigger: DrillTrigger,
        method: DrillMethod,
        outcome: DrillOutcome,
        /// Tables or files compared.
        checked: u64,
        /// Tables or files of the version.
        total: u64,
        /// Only the archive was checked (no index): "comprobación reducida".
        reduced: bool,
        duration_ms: u64,
        occurred_at: DateTime<Utc>,
    },
}

impl DomainEvent {
    /// When the event happened.
    #[must_use]
    pub const fn occurred_at(&self) -> DateTime<Utc> {
        match self {
            Self::ServerRegistered { occurred_at, .. }
            | Self::ServerUpdated { occurred_at, .. }
            | Self::AccessAdded { occurred_at, .. }
            | Self::AccessRemoved { occurred_at, .. }
            | Self::ServerHealthChanged { occurred_at, .. }
            | Self::ServerRemoved { occurred_at, .. }
            | Self::ServerMovedToGroup { occurred_at, .. }
            | Self::ServerAppearanceChanged { occurred_at, .. }
            | Self::ServerGroupCreated { occurred_at, .. }
            | Self::ServerGroupRenamed { occurred_at, .. }
            | Self::ServerGroupAppearanceChanged { occurred_at, .. }
            | Self::ServerGroupsReordered { occurred_at, .. }
            | Self::ServerGroupDeleted { occurred_at, .. }
            | Self::ServerBandwidthChanged { occurred_at, .. }
            | Self::PlanFormatChanged { occurred_at, .. }
            | Self::PlanCreated { occurred_at, .. }
            | Self::PlanUpdated { occurred_at, .. }
            | Self::PlanEnabled { occurred_at, .. }
            | Self::PlanDisabled { occurred_at, .. }
            | Self::PlanDeleted { occurred_at, .. }
            | Self::RetentionChanged { occurred_at, .. }
            | Self::RetentionQuotaExceeded { occurred_at, .. }
            | Self::TargetsChanged { occurred_at, .. }
            | Self::RunQueued { occurred_at, .. }
            | Self::RunStarted { occurred_at, .. }
            | Self::RunPhaseStarted { occurred_at, .. }
            | Self::RunPhaseCompleted { occurred_at, .. }
            | Self::RunRetrying { occurred_at, .. }
            | Self::RunCancellationRequested { occurred_at, .. }
            | Self::RunSucceeded { occurred_at, .. }
            | Self::RunFailed { occurred_at, .. }
            | Self::RunCancelled { occurred_at, .. }
            | Self::RunSkipped { occurred_at, .. }
            | Self::VersionRecorded { occurred_at, .. }
            | Self::VersionPinned { occurred_at, .. }
            | Self::VersionUnpinned { occurred_at, .. }
            | Self::VersionDeleted { occurred_at, .. }
            | Self::VersionVerified { occurred_at, .. }
            | Self::VersionCorruptDetected { occurred_at, .. }
            | Self::VersionMissingDetected { occurred_at, .. }
            | Self::PlanHooksChanged { occurred_at, .. }
            | Self::VersionDrilled { occurred_at, .. } => *occurred_at,
            Self::Restore(event) => event.occurred_at(),
            Self::Containers(event) => event.occurred_at(),
            Self::SourceControl(event) => event.occurred_at(),
            Self::Storage(event) => event.occurred_at(),
            Self::Space(event) => event.occurred_at(),
            Self::Alert(event) => event.occurred_at(),
        }
    }

    /// Stable event type name (used as `event_type` in the outbox).
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::ServerRegistered { .. } => "ServerRegistered",
            Self::ServerUpdated { .. } => "ServerUpdated",
            Self::AccessAdded { .. } => "AccessAdded",
            Self::AccessRemoved { .. } => "AccessRemoved",
            Self::ServerHealthChanged { .. } => "ServerHealthChanged",
            Self::ServerRemoved { .. } => "ServerRemoved",
            Self::ServerMovedToGroup { .. } => "ServerMovedToGroup",
            Self::ServerAppearanceChanged { .. } => "ServerAppearanceChanged",
            Self::ServerGroupCreated { .. } => "ServerGroupCreated",
            Self::ServerGroupRenamed { .. } => "ServerGroupRenamed",
            Self::ServerGroupAppearanceChanged { .. } => "ServerGroupAppearanceChanged",
            Self::ServerGroupsReordered { .. } => "ServerGroupsReordered",
            Self::ServerGroupDeleted { .. } => "ServerGroupDeleted",
            Self::ServerBandwidthChanged { .. } => "ServerBandwidthChanged",
            Self::PlanCreated { .. } => "PlanCreated",
            Self::PlanUpdated { .. } => "PlanUpdated",
            Self::PlanEnabled { .. } => "PlanEnabled",
            Self::PlanDisabled { .. } => "PlanDisabled",
            Self::PlanDeleted { .. } => "PlanDeleted",
            Self::RetentionChanged { .. } => "RetentionChanged",
            Self::RetentionQuotaExceeded { .. } => "RetentionQuotaExceeded",
            Self::TargetsChanged { .. } => "TargetsChanged",
            Self::PlanFormatChanged { .. } => "PlanFormatChanged",
            Self::RunQueued { .. } => "RunQueued",
            Self::RunStarted { .. } => "RunStarted",
            Self::RunPhaseStarted { .. } => "RunPhaseStarted",
            Self::RunPhaseCompleted { .. } => "RunPhaseCompleted",
            Self::RunRetrying { .. } => "RunRetrying",
            Self::RunCancellationRequested { .. } => "RunCancellationRequested",
            Self::RunSucceeded { .. } => "RunSucceeded",
            Self::RunFailed { .. } => "RunFailed",
            Self::RunCancelled { .. } => "RunCancelled",
            Self::RunSkipped { .. } => "RunSkipped",
            Self::VersionRecorded { .. } => "VersionRecorded",
            Self::VersionPinned { .. } => "VersionPinned",
            Self::VersionUnpinned { .. } => "VersionUnpinned",
            Self::VersionDeleted { .. } => "VersionDeleted",
            Self::VersionVerified { .. } => "VersionVerified",
            Self::VersionCorruptDetected { .. } => "VersionCorruptDetected",
            Self::VersionMissingDetected { .. } => "VersionMissingDetected",
            Self::Restore(event) => event.name(),
            Self::Containers(event) => event.name(),
            Self::SourceControl(event) => event.name(),
            Self::Storage(event) => event.name(),
            Self::Space(event) => event.name(),
            Self::Alert(event) => event.name(),
            Self::PlanHooksChanged { .. } => "PlanHooksChanged",
            Self::VersionDrilled { .. } => "VersionDrilled",
        }
    }
}
