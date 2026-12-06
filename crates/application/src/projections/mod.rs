//! Projections (SDD §9.4): the contract of the projectors and the read models the queries
//! need. The SQL implementation lives in the infrastructure.
//!
//! Flow: handler → aggregate + events in the outbox (same transaction) → `OutboxRelay` →
//! `EventBus` → each [`Projector`] → `rm_*` tables → `UiBridge` emits
//! `readmodel://invalidated` with [`invalidated_keys`].
//!
//! Projectors are **idempotent** (they remember the last event id per projector in
//! `projection_offsets`) and can rebuild their tables by replaying the outbox.
//!
//! # Read models
//!
//! | Table | Fed by | Fields | Read by |
//! |---|---|---|---|
//! | `rm_servers` | `ServerRegistered`, `ServerUpdated`, `AccessAdded/Removed`, `ServerHealthChanged`, `ServerRemoved`, `ServerMovedToGroup`, `PlanCreated/Deleted` (count) | id, name, host, tags, health, latency_ms (from the health probe), offline_since (set when `current = Offline`, cleared otherwise), accesses, plan_count, group_id | [`crate::ports::ServerRow`] → `GetSchematic`, `ListServers`, `GetServer`, `GetPlanDetail`, `ListServerGroups` and the group filters |
//! | `rm_server_groups` | `ServerGroupCreated/Renamed/Recolored/Deleted`, `ServerGroupsReordered` | id, name, color, position (counts, state and space are aggregated by the handlers from `rm_servers` + `rm_resources`: the state moves with the clock) | [`crate::ports::ServerGroupRow`] → `ListServerGroups`, `GetSchematic` |
//! | `rm_resources` (`rm_schematic_*`) | `PlanCreated/Updated/Enabled/Disabled/Deleted`, `RetentionChanged`, `Run*`, `VersionRecorded/Deleted`, `RetentionQuotaExceeded` | plan_id, plan_name, server_id, kind, access, title, engine, engine_version (`ContentsSummary::server_version` of the last successful version), size_bytes, item_count (last dump / listing), schedule, retention, enabled, next_run_at (scheduler), last_run {run_id, finished_at, succeeded, duration_ms, error, warnings}, last_success_at, active_run {run_id, state}, versions_kept, stored_bytes (available versions), quota_exceeded (set by `RetentionQuotaExceeded`, cleared by the next successful retention) | [`crate::ports::ResourceRow`] → `GetSchematic`, `GetPlanDetail`, `ListPlans`, `GetServer` |
//! | `rm_local_node` | `VersionRecorded`, `VersionDeleted` | used_bytes, version_count (available) | [`crate::ports::RepositoryUsage`] → `GetSchematic` |
//! | `rm_plan_breakdown` | `Run*` / `Version*` (recomputed with `rm_resources`): the `ContentsSummary::breakdown` of the version of the last successful run (biggest tables of the dump, or file types of the tree; see [`crate::execution::breakdown`]) | plan_id, label, bytes, items | `GetPlanDetail` |
//! | `rm_versions` | `VersionRecorded/Pinned/Unpinned/Deleted/Verified/CorruptDetected/MissingDetected`, `RunSucceeded` (duration, trigger) | every field of [`crate::dto::VersionDto`] except `absolute_path`; `contents` with [`crate::format::contents_label`], `deleted_reason` = `DeletionReason::as_str` | [`crate::ports::CatalogReader`] → `ListVersions`, `GetPlanDetail` |
//! | `rm_activity` | every event (runs, retention, health, config audit) + system entries | id, ts, category, level, server_id, plan_id, run_id, version_id, message (Spanish, formatted) | [`crate::ports::ActivityReader`] → `ListActivity` |
//!
//! | `rm_plan_stats`, `rm_storage_history` | the end of the runs and the copies of the versions | see [`crate::stats`] | `GetPlanStats`, `GetStorageGrowth` |
//!
//! `GetRunDetail` reads the write tables `runs` + `run_phases` through `RunRepository`;
//! `PreviewRetention` reads `versions` through `VersionRepository`.

use arka_domain::DomainEvent;
use async_trait::async_trait;

use crate::ports::RepoError;

/// Keeps one or more read models up to date from domain events.
#[async_trait]
pub trait Projector: Send + Sync {
    /// Stable name, key of `projection_offsets`.
    fn name(&self) -> &'static str;
    /// Applies one event. Must be idempotent: the relay may deliver an event again after a
    /// crash.
    async fn handle(&self, event: &DomainEvent) -> Result<(), RepoError>;
}

/// React-query keys the UI must refetch after `event` is projected
/// (`readmodel://invalidated { keys }`). They match `ui/src/lib/ipc.ts::queryKeys`.
#[must_use]
pub fn invalidated_keys(event: &DomainEvent) -> Vec<Vec<String>> {
    let mut keys = read_model_keys(event);
    keys.extend(crate::stats::invalidated_keys(event));
    keys
}

fn read_model_keys(event: &DomainEvent) -> Vec<Vec<String>> {
    use DomainEvent as E;
    let schematic = || vec!["schematic".to_owned()];
    let plan = |id: &dyn ToString| vec!["plan".to_owned(), id.to_string()];
    let servers = || vec!["servers".to_owned()];
    let plans = || vec!["plans".to_owned()];
    let versions = || vec!["versions".to_owned()];
    let activity = || vec!["activity".to_owned()];
    let groups = || vec!["serverGroups".to_owned()];
    // The Containers tab (`['containers', …]`): servers with Docker, their names and colours.
    let containers = || vec!["containers".to_owned()];
    match event {
        // Membership changes the containers of the schematic, the sections of the Servers
        // screen, the grouping of the task list and the aggregates of both groups.
        E::ServerMovedToGroup { .. } => {
            vec![
                schematic(),
                servers(),
                plans(),
                groups(),
                activity(),
                containers(),
            ]
        }
        // The identity (colour and icon) is painted on every screen that shows a server: the
        // schematic, the Servers screen, the task list and the side panels of its tasks.
        E::ServerAppearanceChanged { .. } | E::ServerGroupAppearanceChanged { .. } => vec![
            schematic(),
            servers(),
            plans(),
            vec!["plan".to_owned()],
            groups(),
            activity(),
            containers(),
        ],
        E::ServerGroupCreated { .. }
        | E::ServerGroupRenamed { .. }
        | E::ServerGroupsReordered { .. }
        | E::ServerGroupDeleted { .. } => vec![schematic(), servers(), groups(), activity()],
        E::ServerRegistered { .. }
        | E::ServerUpdated { .. }
        | E::AccessAdded { .. }
        | E::AccessRemoved { .. }
        | E::ServerHealthChanged { .. }
        | E::ServerBandwidthChanged { .. }
        | E::ServerRemoved { .. } => {
            vec![schematic(), servers(), groups(), activity(), containers()]
        }
        E::PlanCreated { plan_id, .. }
        | E::PlanUpdated { plan_id, .. }
        | E::PlanHooksChanged { plan_id, .. }
        | E::PlanFormatChanged { plan_id, .. }
        | E::PlanEnabled { plan_id, .. }
        | E::PlanDisabled { plan_id, .. }
        | E::PlanDeleted { plan_id, .. }
        | E::RetentionChanged { plan_id, .. }
        | E::RetentionQuotaExceeded { plan_id, .. } => {
            vec![
                schematic(),
                plan(plan_id),
                plans(),
                servers(),
                groups(),
                activity(),
            ]
        }
        E::TargetsChanged { plan_id, .. } => vec![
            schematic(),
            plan(plan_id),
            plans(),
            vec!["destinations".to_owned()],
            activity(),
        ],
        // Phase changes travel through `run://state`; only the end of a run changes read
        // models.
        E::RunQueued { .. } | E::RunPhaseStarted { .. } | E::RunPhaseCompleted { .. } => {
            vec![]
        }
        E::RunStarted { plan_id, .. }
        | E::RunRetrying { plan_id, .. }
        | E::RunCancellationRequested { plan_id, .. } => {
            vec![schematic(), plan(plan_id), plans(), groups(), activity()]
        }
        // The end of a run also changes its detail and the outcome lists.
        E::RunSucceeded {
            plan_id, run_id, ..
        }
        | E::RunFailed {
            plan_id, run_id, ..
        }
        | E::RunCancelled {
            plan_id, run_id, ..
        }
        | E::RunSkipped {
            plan_id, run_id, ..
        } => vec![
            schematic(),
            plan(plan_id),
            plans(),
            groups(),
            activity(),
            vec!["runOutcomes".to_owned()],
            vec!["run".to_owned(), run_id.to_string()],
        ],
        E::VersionRecorded { plan_id, .. }
        | E::VersionPinned { plan_id, .. }
        | E::VersionUnpinned { plan_id, .. }
        | E::VersionDeleted { plan_id, .. }
        | E::VersionVerified { plan_id, .. }
        | E::VersionCorruptDetected { plan_id, .. }
        | E::VersionMissingDetected { plan_id, .. } => {
            // `plans`: versions_kept / stored_bytes of the task list.
            vec![
                schematic(),
                plan(plan_id),
                plans(),
                versions(),
                groups(),
                activity(),
            ]
        }
        // Restores: the history (`restores`), the detail (`restore`, id) and, while an item
        // writes into a resource, its "Restaurando" line. Phase changes travel through
        // `restore://state`.
        E::Restore(r) => restore_keys(r, schematic(), versions(), plans(), groups(), activity()),
        E::Containers(c) => crate::containers::invalidated_keys(c),
        E::SourceControl(e) => crate::source_control::invalidated_keys(e),
        E::Space(e) => crate::space::invalidated_keys(e),
        E::Storage(e) => crate::storage::invalidated_keys(e),
        E::Alert(e) => crate::ops::alerts::invalidated_keys(e),
        // A restore drill (SDD §10.11): the version rows ("Restauración probada"), the
        // timeline of the resource panel, the history and the report.
        E::VersionDrilled { plan_id, .. } => vec![
            plan(plan_id),
            versions(),
            vec!["drills".to_owned()],
            vec!["daily".to_owned()],
            activity(),
        ],
    }
}

fn restore_keys(
    event: &arka_domain::restore::RestoreEvent,
    schematic: Vec<String>,
    versions: Vec<String>,
    plans: Vec<String>,
    groups: Vec<String>,
    activity: Vec<String>,
) -> Vec<Vec<String>> {
    use arka_domain::restore::RestoreEvent as R;
    let restores = vec!["restores".to_owned()];
    let restore = vec!["restore".to_owned(), event.restore_id().to_string()];
    match event {
        R::RestoreItemPhaseStarted { .. } | R::RestoreItemPhaseCompleted { .. } => vec![],
        R::RestoreQueued { .. } | R::RestoreStarted { .. } => vec![restores, restore, activity],
        R::RestoreItemStarted { .. }
        | R::RestoreItemSucceeded { .. }
        | R::RestoreItemFailed { .. } => {
            vec![schematic, groups, restores, restore, activity]
        }
        // The pinned safety versions.
        R::RestoreSafetyBackupTaken { .. } => {
            vec![schematic, plans, versions, restores, restore, activity]
        }
        R::RestoreSucceeded { .. }
        | R::RestorePartiallySucceeded { .. }
        | R::RestoreFailed { .. }
        | R::RestoreCancelled { .. } => vec![schematic, groups, restores, restore, activity],
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::shared::{PlanId, ServerId, VersionId};
    use arka_time::Timestamp;

    use super::*;

    #[test]
    fn keys_match_ui_query_keys() {
        let plan_id = PlanId::new();
        let keys = invalidated_keys(&DomainEvent::VersionPinned {
            version_id: VersionId::new(),
            plan_id,
            occurred_at: Timestamp::now(),
        });
        assert!(keys.contains(&vec!["schematic".to_owned()]));
        assert!(keys.contains(&vec!["plan".to_owned(), plan_id.to_string()]));
        let keys = invalidated_keys(&DomainEvent::ServerRemoved {
            server_id: ServerId::new(),
            occurred_at: Timestamp::now(),
        });
        assert!(keys.contains(&vec!["servers".to_owned()]));
    }

    /// The end of a run changes its detail and the outcome lists.
    #[test]
    fn terminal_run_events_invalidate_the_run_and_its_outcomes() {
        let (run_id, plan_id, server_id, at) = (
            arka_domain::shared::RunId::new(),
            PlanId::new(),
            ServerId::new(),
            Timestamp::now(),
        );
        for event in [
            DomainEvent::RunSucceeded {
                run_id,
                plan_id,
                server_id,
                version_id: VersionId::new(),
                occurred_at: at,
            },
            DomainEvent::RunFailed {
                run_id,
                plan_id,
                server_id,
                error: arka_domain::execution::RunError::cancelled(),
                occurred_at: at,
            },
            DomainEvent::RunCancelled {
                run_id,
                plan_id,
                server_id,
                occurred_at: at,
            },
            DomainEvent::RunSkipped {
                run_id,
                plan_id,
                server_id,
                reason: arka_domain::execution::SkipReason::AlreadyRunning,
                occurred_at: at,
            },
        ] {
            let keys = invalidated_keys(&event);
            assert!(keys.contains(&vec!["runOutcomes".to_owned()]), "{event:?}");
            assert!(
                keys.contains(&vec!["run".to_owned(), run_id.to_string()]),
                "{event:?}"
            );
        }
    }

    /// Group events refresh the group list, the schematic and the Servers screen; moving a
    /// server also regroups the task list.
    #[test]
    fn group_events_invalidate_the_group_screens() {
        let at = Timestamp::now();
        let group_id = arka_domain::shared::ServerGroupId::new();
        let keys = invalidated_keys(&DomainEvent::ServerGroupAppearanceChanged {
            group_id,
            previous: arka_domain::shared::Appearance::default(),
            appearance: arka_domain::shared::Appearance::colored(
                arka_domain::shared::IdentityColor::Palette(
                    arka_domain::shared::PaletteColor::Identity2,
                ),
            ),
            occurred_at: at,
        });
        for key in ["schematic", "servers", "serverGroups", "plans", "plan"] {
            assert!(keys.contains(&vec![key.to_owned()]), "{key}");
        }
        let keys = invalidated_keys(&DomainEvent::ServerMovedToGroup {
            server_id: ServerId::new(),
            from: None,
            to: Some(group_id),
            occurred_at: at,
        });
        assert!(keys.contains(&vec!["plans".to_owned()]));
        assert!(keys.contains(&vec!["serverGroups".to_owned()]));
    }

    /// Restores refresh their history and detail; item events also the schematic.
    #[test]
    fn restore_events_invalidate_the_history() {
        use arka_domain::restore::RestoreEvent;
        use arka_domain::shared::{RestoreId, RestoreItemId};
        let id = RestoreId::new();
        let keys = invalidated_keys(&DomainEvent::Restore(RestoreEvent::RestoreSucceeded {
            restore_id: id,
            occurred_at: Timestamp::now(),
        }));
        assert!(keys.contains(&vec!["restores".to_owned()]));
        assert!(keys.contains(&vec!["restore".to_owned(), id.to_string()]));
        assert!(keys.contains(&vec!["schematic".to_owned()]));
        let keys = invalidated_keys(&DomainEvent::Restore(
            RestoreEvent::RestoreItemPhaseStarted {
                restore_id: id,
                item_id: RestoreItemId::new(),
                phase: arka_domain::restore::RestorePhase::Restoring,
                occurred_at: Timestamp::now(),
            },
        ));
        assert!(keys.is_empty());
    }

    /// Versions feed `versionsKept` / `storedBytes` of the task list.
    #[test]
    fn version_events_invalidate_the_plan_list() {
        let keys = invalidated_keys(&DomainEvent::VersionPinned {
            version_id: VersionId::new(),
            plan_id: PlanId::new(),
            occurred_at: Timestamp::now(),
        });
        assert!(keys.contains(&vec!["plans".to_owned()]));
    }
}
