//! `ContainerInventory` aggregate (SDD §6.8): what is known of the containers of one server.
//! Arka **observes** the containers, it never controls them.

use chrono::{DateTime, TimeDelta, Utc};

use super::{
    ActionOutcome, ComposeProject, ComposeService, ContainerAction, ContainerEvent,
    ContainerHealth, ContainerId, ContainerName, ContainerState, ContainerStatus,
    DockerReachability, ImageRef, PublishedPort, UnreachableReason,
};
use crate::shared::{DomainError, DomainEvent, ServerId};

/// Restarts within [`RESTART_LOOP_WINDOW`] that make a restart loop.
pub const RESTART_LOOP_THRESHOLD: usize = 3;
/// The window of the restart loop detection (10 minutes).
pub const RESTART_LOOP_WINDOW: TimeDelta = TimeDelta::minutes(10);
/// An unchanged inventory is saved again after this long, so "último inventario: hace X"
/// stays true while nothing changes.
pub const REPORT_EVERY: TimeDelta = TimeDelta::minutes(5);

/// One container as read from the engine (input of [`ContainerInventory::observe`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerObservation {
    pub id: ContainerId,
    pub name: ContainerName,
    pub image: ImageRef,
    pub project: Option<ComposeProject>,
    pub service: Option<ComposeService>,
    pub state: ContainerState,
    pub health: ContainerHealth,
    pub started_at: Option<DateTime<Utc>>,
    /// `RestartCount` when the adapter knows it (inspect); `None` otherwise.
    pub restart_count: Option<u32>,
    pub ports: Vec<PublishedPort>,
}

/// Everything read from the engine in one pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventorySnapshot {
    pub engine_version: String,
    pub containers: Vec<ContainerObservation>,
}

/// The restarts seen within the detection window.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RestartHistory {
    /// When each restart was noticed, oldest first, within the window.
    restarts: Vec<DateTime<Utc>>,
    /// A loop was reported and has not calmed down yet.
    in_loop: bool,
}

impl RestartHistory {
    /// Rehydrates a history (repositories).
    #[must_use]
    pub const fn restore(restarts: Vec<DateTime<Utc>>, in_loop: bool) -> Self {
        Self { restarts, in_loop }
    }

    #[must_use]
    pub fn restarts(&self) -> &[DateTime<Utc>] {
        &self.restarts
    }

    /// Restarts within the window.
    #[must_use]
    pub fn count(&self) -> u32 {
        u32::try_from(self.restarts.len()).unwrap_or(u32::MAX)
    }

    #[must_use]
    pub const fn in_loop(&self) -> bool {
        self.in_loop
    }

    /// Records `n` restarts at `now`, forgets those out of the window and returns `true`
    /// when a loop starts now.
    fn record(&mut self, n: u32, now: DateTime<Utc>) -> bool {
        for _ in 0..n.min(50) {
            self.restarts.push(now);
        }
        self.restarts.retain(|t| now - *t < RESTART_LOOP_WINDOW);
        let looping = self.restarts.len() >= RESTART_LOOP_THRESHOLD;
        let started = looping && !self.in_loop;
        self.in_loop = looping;
        started
    }
}

/// The last known state of one container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedContainer {
    pub id: ContainerId,
    pub name: ContainerName,
    pub image: ImageRef,
    pub project: Option<ComposeProject>,
    pub service: Option<ComposeService>,
    pub state: ContainerState,
    pub health: ContainerHealth,
    pub restarts: RestartHistory,
    pub started_at: Option<DateTime<Utc>>,
    pub restart_count: Option<u32>,
    pub ports: Vec<PublishedPort>,
    /// When its state or health last changed (or when it was discovered).
    pub changed_at: DateTime<Utc>,
}

impl ObservedContainer {
    fn from_observation(o: ContainerObservation, now: DateTime<Utc>) -> Self {
        Self {
            id: o.id,
            name: o.name,
            image: o.image,
            project: o.project,
            service: o.service,
            state: o.state,
            health: o.health,
            restarts: RestartHistory::default(),
            started_at: o.started_at,
            restart_count: o.restart_count,
            ports: o.ports,
            changed_at: now,
        }
    }

    /// What the tab shows (without "sin datos", which depends on the monitoring).
    #[must_use]
    pub const fn status(&self) -> ContainerStatus {
        ContainerStatus::of(self.state, self.health, self.restarts.in_loop())
    }
}

/// Raw state of a [`ContainerInventory`], used only by repositories to rehydrate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerInventoryParts {
    pub server: ServerId,
    pub reachability: DockerReachability,
    pub containers: Vec<ObservedContainer>,
    pub observed_at: Option<DateTime<Utc>>,
    pub version: u64,
}

/// One per server with a Docker access (`id = ServerId`).
///
/// Invariants: a container appears once per [`ContainerId`]; `Exited { code }` only with
/// `code ≥ 0` (enforced by [`ContainerState::exited`]); nothing is observed with a date
/// before the last observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerInventory {
    server: ServerId,
    reachability: DockerReachability,
    containers: Vec<ObservedContainer>,
    observed_at: Option<DateTime<Utc>>,
    /// When the inventory was last reported (saved with `ContainerInventoryObserved`).
    reported_at: Option<DateTime<Utc>>,
    version: u64,
    events: Vec<DomainEvent>,
}

impl ContainerInventory {
    /// The inventory of a server never observed (no events: it is born on the first
    /// observation).
    #[must_use]
    pub const fn new(server: ServerId) -> Self {
        Self {
            server,
            reachability: DockerReachability::Unknown,
            containers: Vec::new(),
            observed_at: None,
            reported_at: None,
            version: 0,
            events: Vec::new(),
        }
    }

    /// Rehydrates an inventory. **Only for repositories**: emits no events.
    #[must_use]
    pub fn restore(parts: ContainerInventoryParts) -> Self {
        Self {
            server: parts.server,
            reachability: parts.reachability,
            containers: parts.containers,
            observed_at: parts.observed_at,
            reported_at: parts.observed_at,
            version: parts.version,
            events: Vec::new(),
        }
    }

    fn push(&mut self, event: ContainerEvent) {
        self.events.push(DomainEvent::Containers(event));
    }

    fn check_time(&self, now: DateTime<Utc>) -> Result<(), DomainError> {
        let last = match &self.reachability {
            DockerReachability::Unreachable { since, .. } => self.observed_at.max(Some(*since)),
            _ => self.observed_at,
        };
        if last.is_some_and(|last| now < last) {
            return Err(DomainError::InvalidValue {
                field: "observed_at",
                reason: "is before the last observation".to_owned(),
            });
        }
        Ok(())
    }

    /// Compares an observation with what is known and records events **only on
    /// transitions**. An identical observation records nothing (unless the inventory was
    /// not reported for [`REPORT_EVERY`]: then only `ContainerInventoryObserved`).
    pub fn observe(
        &mut self,
        snapshot: InventorySnapshot,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        self.check_time(now)?;
        for (i, c) in snapshot.containers.iter().enumerate() {
            if snapshot.containers[..i].iter().any(|o| o.id == c.id) {
                return Err(DomainError::InvalidValue {
                    field: "container_id",
                    reason: format!("{} appears twice", c.id.short()),
                });
            }
        }
        let server_id = self.server;
        let initial = self.observed_at.is_none();
        let mut changed = false;

        // The engine answers.
        let reachable = DockerReachability::Reachable {
            engine_version: snapshot.engine_version.clone(),
        };
        if self.reachability != reachable {
            let recovered = matches!(self.reachability, DockerReachability::Unreachable { .. });
            self.reachability = reachable;
            changed = true;
            self.push(ContainerEvent::DockerReachable {
                server_id,
                engine_version: snapshot.engine_version.clone(),
                recovered,
                occurred_at: now,
            });
        }

        let mut previous = std::mem::take(&mut self.containers);
        let mut next = Vec::with_capacity(snapshot.containers.len());
        let mut new_ones = Vec::new();
        for obs in snapshot.containers {
            match previous.iter().position(|p| p.id == obs.id) {
                Some(i) => {
                    let old = previous.swap_remove(i);
                    let (container, moved) = self.update(old, obs, now);
                    changed |= moved;
                    next.push(container);
                }
                None => new_ones.push(obs),
            }
        }
        for obs in new_ones {
            changed = true;
            // Same name as one that disappeared in this observation: recreated.
            let recreated = previous
                .iter()
                .position(|p| p.name == obs.name)
                .map(|i| previous.swap_remove(i));
            let container = ObservedContainer::from_observation(obs, now);
            match recreated {
                Some(old) => {
                    self.push(ContainerEvent::ContainerRecreated {
                        server_id,
                        previous_id: old.id.clone(),
                        container_id: container.id.clone(),
                        name: container.name.clone(),
                        image: container.image.clone(),
                        occurred_at: now,
                    });
                    if old.state != container.state {
                        self.push(ContainerEvent::ContainerStateChanged {
                            server_id,
                            container_id: container.id.clone(),
                            name: container.name.clone(),
                            from: old.state,
                            to: container.state,
                            occurred_at: now,
                        });
                    }
                }
                None => self.push(ContainerEvent::ContainerDiscovered {
                    server_id,
                    container_id: container.id.clone(),
                    name: container.name.clone(),
                    image: container.image.clone(),
                    project: container.project.clone(),
                    state: container.state,
                    health: container.health,
                    initial,
                    occurred_at: now,
                }),
            }
            next.push(container);
        }
        for gone in previous {
            changed = true;
            self.push(ContainerEvent::ContainerVanished {
                server_id,
                container_id: gone.id,
                name: gone.name,
                occurred_at: now,
            });
        }
        next.sort_by(|a, b| a.name.cmp(&b.name));
        self.containers = next;
        self.observed_at = Some(now);

        let stale = self.reported_at.is_none_or(|at| now - at >= REPORT_EVERY);
        if changed || stale {
            self.report(now);
        }
        Ok(())
    }

    /// Applies one observation to a known container. Returns whether anything changed.
    fn update(
        &mut self,
        mut c: ObservedContainer,
        obs: ContainerObservation,
        now: DateTime<Utc>,
    ) -> (ObservedContainer, bool) {
        let server_id = self.server;
        let mut changed = false;
        // A restart moves `started_at` forward; `RestartCount` (when known) counts every one,
        // even those that happened between two observations.
        let by_start = u32::from(matches!(
            (c.started_at, obs.started_at),
            (Some(old), Some(new)) if new > old
        ));
        let by_count = match (c.restart_count, obs.restart_count) {
            (Some(old), Some(new)) if new > old => new - old,
            _ => 0,
        };
        let restarts = by_start.max(by_count);
        let was_looping = c.restarts.in_loop();
        let loop_started = c.restarts.record(restarts, now);
        changed |= restarts > 0 || was_looping != c.restarts.in_loop();
        if loop_started {
            self.push(ContainerEvent::ContainerRestartLoopDetected {
                server_id,
                container_id: c.id.clone(),
                name: obs.name.clone(),
                restarts: c.restarts.count(),
                occurred_at: now,
            });
        }
        if c.state != obs.state {
            self.push(ContainerEvent::ContainerStateChanged {
                server_id,
                container_id: c.id.clone(),
                name: obs.name.clone(),
                from: c.state,
                to: obs.state,
                occurred_at: now,
            });
            c.state = obs.state;
            c.changed_at = now;
            changed = true;
        }
        if c.health != obs.health {
            self.push(ContainerEvent::ContainerHealthChanged {
                server_id,
                container_id: c.id.clone(),
                name: obs.name.clone(),
                from: c.health,
                to: obs.health,
                occurred_at: now,
            });
            c.health = obs.health;
            c.changed_at = now;
            changed = true;
        }
        let details_changed = c.name != obs.name
            || c.image != obs.image
            || c.project != obs.project
            || c.service != obs.service
            || c.started_at != obs.started_at
            || c.ports != obs.ports
            || (obs.restart_count.is_some() && c.restart_count != obs.restart_count);
        if details_changed {
            c.name = obs.name;
            c.image = obs.image;
            c.project = obs.project;
            c.service = obs.service;
            c.started_at = obs.started_at;
            c.ports = obs.ports;
            if obs.restart_count.is_some() {
                c.restart_count = obs.restart_count;
            }
            changed = true;
        }
        (c, changed)
    }

    /// The connection or the API failed while monitoring is active. Records
    /// `DockerUnreachable` only when the reachability (or its reason) changes. The
    /// containers keep their last known state. Turning monitoring off never calls this.
    pub fn mark_unreachable(
        &mut self,
        reason: UnreachableReason,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        self.check_time(now)?;
        let since = match &self.reachability {
            DockerReachability::Unreachable { reason: r, .. } if r.kind() == reason.kind() => {
                return Ok(());
            }
            DockerReachability::Unreachable { since, .. } => *since,
            _ => now,
        };
        self.reachability = DockerReachability::Unreachable {
            since,
            reason: reason.clone(),
        };
        self.push(ContainerEvent::DockerUnreachable {
            server_id: self.server,
            reason,
            occurred_at: now,
        });
        Ok(())
    }

    /// Records a confirmed action of the user on one of its containers (or its opened logs),
    /// whatever its outcome: the audit of RF-32. The state itself changes with the next
    /// observation, never here.
    pub fn record_action(
        &mut self,
        container: &ContainerId,
        action: ContainerAction,
        outcome: ActionOutcome,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        let name = self
            .container(container)
            .map(|c| c.name.clone())
            .ok_or_else(|| DomainError::invalid("container", "is not in the inventory"))?;
        self.push(ContainerEvent::ContainerActionPerformed {
            server_id: self.server,
            container_id: container.clone(),
            name,
            action,
            outcome,
            occurred_at: now,
        });
        Ok(())
    }

    /// Records that a backup paused or resumed a container that uses the volume it copies
    /// (RF-58): the container may not be in the inventory (the monitoring may be off), so
    /// its name comes from the engine.
    pub fn record_backup_pause(
        &mut self,
        container: ContainerId,
        name: ContainerName,
        paused: bool,
        outcome: ActionOutcome,
        now: DateTime<Utc>,
    ) {
        self.push(ContainerEvent::ContainerActionPerformed {
            server_id: self.server,
            container_id: container,
            name,
            action: if paused {
                ContainerAction::Pause
            } else {
                ContainerAction::Unpause
            },
            outcome,
            occurred_at: now,
        });
    }

    fn report(&mut self, now: DateTime<Utc>) {
        self.reported_at = Some(now);
        let containers = u32::try_from(self.containers.len()).unwrap_or(u32::MAX);
        let running = u32::try_from(
            self.containers
                .iter()
                .filter(|c| c.state.is_running())
                .count(),
        )
        .unwrap_or(u32::MAX);
        self.push(ContainerEvent::ContainerInventoryObserved {
            server_id: self.server,
            containers,
            running,
            occurred_at: now,
        });
    }

    /// Whether there is something to save (the handler saves only then).
    #[must_use]
    pub fn has_pending_events(&self) -> bool {
        !self.events.is_empty()
    }

    /// Takes the pending domain events.
    pub fn pull_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut self.events)
    }

    #[must_use]
    pub const fn server(&self) -> ServerId {
        self.server
    }

    #[must_use]
    pub const fn reachability(&self) -> &DockerReachability {
        &self.reachability
    }

    /// The containers, by name.
    #[must_use]
    pub fn containers(&self) -> &[ObservedContainer] {
        &self.containers
    }

    #[must_use]
    pub fn container(&self, id: &ContainerId) -> Option<&ObservedContainer> {
        self.containers.iter().find(|c| c.id == *id)
    }

    #[must_use]
    pub const fn observed_at(&self) -> Option<DateTime<Utc>> {
        self.observed_at
    }

    /// Optimistic-concurrency version, managed by the repository.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }
}
