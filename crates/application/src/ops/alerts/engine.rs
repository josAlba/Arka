//! `AlertEngine`: feeds the domain events (after projection) and the passing of time to the
//! pure `AlertPolicy`, and applies its signals through the command bus
//! (`ApplyAlertSignals`). It also purges the resolved alerts older than 90 days once a day.
//!
//! The centre records **every** alert, whatever the notification preferences: those only
//! decide what the `NotificationCenter` shows outside the app (from `AlertRaised` /
//! `AlertRepeated`).

use std::sync::{Arc, Mutex};

use arka_domain::DomainEvent;
use arka_domain::containers::ContainerEvent;
use arka_domain::inventory::{MonitoringMode, ServerHealth};
use arka_domain::ops::{AlertKind, AlertPolicy, AlertSubject, EventFacts, SpaceEvent};
use arka_domain::shared::{PlanId, ServerId};
use arka_time::{SignedDuration, Timestamp};

use super::ports::{AlertRepository, AlertSignalSink};
use crate::ops::lock;
use crate::ports::{Clock, PlanRepository, ServerRepository};

/// Resolved alerts are kept this long; open ones forever.
pub const RESOLVED_RETENTION_DAYS: u32 = 90;

/// What the engine needs.
#[derive(Clone)]
pub struct AlertEngineDeps {
    pub servers: Arc<dyn ServerRepository>,
    pub plans: Arc<dyn PlanRepository>,
    pub alerts: Arc<dyn AlertRepository>,
    pub sink: Arc<dyn AlertSignalSink>,
    pub clock: Arc<dyn Clock>,
    /// The destinations (names, kinds) and the versions (pending copies at start-up).
    pub storage: Option<AlertStorage>,
}

/// What the engine reads of the Storage context.
#[derive(Clone)]
pub struct AlertStorage {
    pub destinations: Arc<dyn crate::storage::ports::DestinationRepository>,
    pub versions: Arc<dyn crate::ports::VersionRepository>,
}

/// See the module docs.
pub struct AlertEngine {
    deps: AlertEngineDeps,
    policy: Mutex<AlertPolicy>,
    last_purge: Mutex<Option<Timestamp>>,
}

/// The server and the plan an event is about (to name them in the alert).
fn ids(event: &DomainEvent) -> (Option<ServerId>, Option<PlanId>) {
    use DomainEvent as E;
    match event {
        E::RunFailed {
            server_id, plan_id, ..
        }
        | E::RunSucceeded {
            server_id, plan_id, ..
        }
        | E::RetentionQuotaExceeded {
            server_id, plan_id, ..
        } => (Some(*server_id), Some(*plan_id)),
        E::VersionCorruptDetected { plan_id, .. } | E::VersionMissingDetected { plan_id, .. } => {
            (None, Some(*plan_id))
        }
        E::ServerHealthChanged { server_id, .. } => (Some(*server_id), None),
        E::VersionDrilled {
            server_id, plan_id, ..
        } => (Some(*server_id), Some(*plan_id)),
        E::Space(SpaceEvent::SpaceLevelChanged { subject, .. }) => (subject.server(), None),
        E::Containers(c) => (container_server(c), None),
        E::Storage(
            arka_domain::storage::StorageEvent::VersionCopyFailed { plan_id, .. }
            | arka_domain::storage::StorageEvent::VersionCopyPending { plan_id, .. },
        ) => (None, Some(*plan_id)),
        _ => (None, None),
    }
}

const fn container_server(event: &ContainerEvent) -> Option<ServerId> {
    use ContainerEvent as C;
    match event {
        C::ContainerDiscovered { server_id, .. }
        | C::ContainerRecreated { server_id, .. }
        | C::ContainerStateChanged { server_id, .. }
        | C::ContainerHealthChanged { server_id, .. }
        | C::ContainerRestartLoopDetected { server_id, .. }
        | C::ContainerVanished { server_id, .. }
        | C::DockerUnreachable { server_id, .. }
        | C::DockerReachable { server_id, .. }
        | C::ContainerMonitoringChanged { server_id, .. } => Some(*server_id),
        _ => None,
    }
}

/// A remote destination or the primary of some plan: its disconnection is an alert after
/// 5 minutes (SDD §10.10).
fn strict(d: &arka_domain::storage::Destination, plans: &[arka_domain::tasks::BackupPlan]) -> bool {
    d.kind().is_remote()
        || plans
            .iter()
            .any(|p| !p.is_deleted() && p.targets().primary().destination() == d.id())
}

impl AlertEngine {
    #[must_use]
    pub fn new(deps: AlertEngineDeps) -> Self {
        Self {
            deps,
            policy: Mutex::new(AlertPolicy::new()),
            last_purge: Mutex::new(None),
        }
    }

    /// At start-up: the servers that are `Offline` now count from now (their alert opens
    /// 5 minutes later, unless it is already open).
    pub async fn start(&self) {
        let now = self.deps.clock.now();
        let servers = match self.deps.servers.list().await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, "alerts: servers not read at start-up");
                return;
            }
        };
        let open = self.deps.alerts.list_open().await.unwrap_or_default();
        {
            let mut policy = lock(&self.policy);
            for server in servers
                .iter()
                .filter(|s| s.health() == ServerHealth::Offline)
            {
                let already = open.iter().any(|a| {
                    a.kind() == AlertKind::ServerDown
                        && a.subject() == &AlertSubject::Server(server.id())
                });
                policy.seed_offline(server.id(), server.name().as_str().to_owned(), now, already);
            }
        }
        self.seed_storage(&open).await;
    }

    /// Destinations not connected and copies pending (the 5-minute and 3-day rules survive a
    /// restart).
    async fn seed_storage(&self, open: &[arka_domain::ops::Alert]) {
        let Some(storage) = &self.deps.storage else {
            return;
        };
        let (Ok(destinations), Ok(plans)) = (
            storage.destinations.list().await,
            self.deps.plans.list().await,
        ) else {
            return;
        };
        let mut pending = Vec::new();
        for plan in &plans {
            if let Ok(versions) = storage.versions.list_by_plan(plan.id()).await {
                for v in versions.iter().filter(|v| !v.status().is_deleted()) {
                    for c in v.copies().iter().filter(|c| c.state().is_pending()) {
                        pending.push((c.destination(), v.id(), c.pending_since()));
                    }
                }
            }
        }
        let now = self.deps.clock.now();
        let mut policy = lock(&self.policy);
        for (destination, version, since) in pending.into_iter() {
            policy.copy_pending(destination, version, since.unwrap_or(now));
        }
        for d in destinations {
            if let arka_domain::storage::DestinationStatus::Disconnected { since } = d.status() {
                let strict = strict(&d, &plans);
                let already = open.iter().any(|a| {
                    a.kind() == AlertKind::DestinationDisconnected
                        && a.subject() == &AlertSubject::Destination(d.id())
                });
                policy.seed_disconnected(
                    d.id(),
                    d.name().as_str().to_owned(),
                    *since,
                    strict,
                    already,
                );
            }
        }
    }

    async fn facts(&self, event: &DomainEvent) -> EventFacts {
        let (server, plan) = ids(event);
        let mut facts = EventFacts::default();
        if let Some(id) = server
            && let Ok(Some(s)) = self.deps.servers.get(id).await
        {
            facts.server_name = Some(s.name().as_str().to_owned());
            facts.containers_always = s.container_monitoring() == Some(MonitoringMode::Always);
        }
        if let Some(id) = plan
            && let Ok(Some(p)) = self.deps.plans.get(id).await
        {
            facts.plan_name = Some(p.name().as_str().to_owned());
            if facts.server_name.is_none()
                && let Ok(Some(s)) = self.deps.servers.get(p.server_id()).await
            {
                facts.server_name = Some(s.name().as_str().to_owned());
            }
        }
        if let (DomainEvent::Storage(e), Some(storage)) = (event, &self.deps.storage)
            && let Ok(Some(d)) = storage.destinations.get(e.destination_id()).await
        {
            facts.destination_name = Some(d.name().as_str().to_owned());
            let plans = self.deps.plans.list().await.unwrap_or_default();
            facts.destination_strict = strict(&d, &plans);
        }
        facts
    }

    /// A domain event (after projection).
    pub async fn on_event(&self, event: &DomainEvent) {
        if matches!(
            event,
            DomainEvent::Alert(_) | DomainEvent::Space(SpaceEvent::SpaceObserved { .. })
        ) {
            return;
        }
        let facts = self.facts(event).await;
        let signals = lock(&self.policy).on_event(event, &facts);
        self.apply(signals).await;
    }

    /// What became due with the time, and the daily purge.
    pub async fn tick(&self) {
        let now = self.deps.clock.now();
        let signals = lock(&self.policy).tick(now);
        self.apply(signals).await;
        let due = {
            let mut last = lock(&self.last_purge);
            let due = last.is_none_or(|at| now - at >= SignedDuration::from_hours(24));
            if due {
                *last = Some(now);
            }
            due
        };
        if due && let Err(e) = self.deps.sink.purge(RESOLVED_RETENTION_DAYS).await {
            tracing::warn!(error = %e, "resolved alerts not purged");
        }
    }

    async fn apply(&self, signals: Vec<arka_domain::ops::AlertSignal>) {
        if signals.is_empty() {
            return;
        }
        if let Err(e) = self.deps.sink.apply(signals).await {
            tracing::warn!(error = %e, "alert signals not applied");
        }
    }
}
