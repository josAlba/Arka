//! In-memory repositories, outbox and settings.

use std::sync::{Arc, Mutex};

use arka_domain::DomainEvent;
use arka_domain::catalog::BackupVersion;
use arka_domain::execution::{BackupRun, RunPhase};
use arka_domain::inventory::{Server, ServerGroup, ServerGroupName, ServerName};
use arka_domain::shared::{DestinationId, PlanId, RunId, ServerGroupId, ServerId, VersionId};
use arka_domain::tasks::{BackupPlan, PlanName, RepoSubdir};
use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use super::lock;
use crate::ports::{
    OutboxWriter, PlanRepository, RepoError, RunRepository, ServerGroupRepository,
    ServerRepository, Settings, SettingsRepository, VersionRepository, Versioned,
};

/// Every event stored by the fakes, in order.
#[derive(Default)]
pub struct MemoryOutbox {
    events: Mutex<Vec<DomainEvent>>,
}

impl MemoryOutbox {
    pub fn push(&self, events: Vec<DomainEvent>) {
        lock(&self.events).extend(events);
    }

    #[must_use]
    pub fn events(&self) -> Vec<DomainEvent> {
        lock(&self.events).clone()
    }

    #[must_use]
    pub fn count(&self, name: &str) -> usize {
        lock(&self.events)
            .iter()
            .filter(|e| e.name() == name)
            .count()
    }
}

#[async_trait]
impl OutboxWriter for MemoryOutbox {
    async fn append(&self, events: Vec<DomainEvent>) -> Result<(), RepoError> {
        self.push(events);
        Ok(())
    }
}

/// Optimistic-concurrency save shared by the versioned fakes.
fn save_versioned<T: Versioned + Clone>(
    items: &mut Vec<T>,
    item: &mut T,
    same: impl Fn(&T) -> bool,
    entity: &'static str,
    id: String,
) -> Result<(), RepoError> {
    let conflict = || RepoError::Conflict {
        entity,
        id: id.clone(),
    };
    match items.iter().position(&same) {
        Some(i) => {
            if items[i].version() != item.version() {
                return Err(conflict());
            }
            let next = item.clone().with_version(item.version() + 1);
            items[i] = next.clone();
            *item = next;
        }
        None if item.version() == 0 => {
            let next = item.clone().with_version(1);
            items.push(next.clone());
            *item = next;
        }
        None => return Err(conflict()),
    }
    Ok(())
}

pub struct MemoryServerRepository {
    items: Mutex<Vec<Server>>,
    outbox: Arc<MemoryOutbox>,
}

impl MemoryServerRepository {
    #[must_use]
    pub fn new(outbox: Arc<MemoryOutbox>) -> Self {
        Self {
            items: Mutex::default(),
            outbox,
        }
    }

    #[must_use]
    pub fn get_sync(&self, id: ServerId) -> Option<Server> {
        lock(&self.items).iter().find(|s| s.id() == id).cloned()
    }

    /// Every server (synchronous, for other fakes).
    #[must_use]
    pub fn all(&self) -> Vec<Server> {
        lock(&self.items).clone()
    }
}

#[async_trait]
impl ServerRepository for MemoryServerRepository {
    async fn get(&self, id: ServerId) -> Result<Option<Server>, RepoError> {
        Ok(self.get_sync(id))
    }

    async fn find_by_name(&self, name: &ServerName) -> Result<Option<Server>, RepoError> {
        let wanted = name.as_str().to_lowercase();
        Ok(lock(&self.items)
            .iter()
            .find(|s| s.name().as_str().to_lowercase() == wanted)
            .cloned())
    }

    async fn list(&self) -> Result<Vec<Server>, RepoError> {
        Ok(lock(&self.items).clone())
    }

    async fn save(&self, server: &mut Server) -> Result<(), RepoError> {
        let events = server.pull_events();
        let id = server.id();
        save_versioned(
            &mut lock(&self.items),
            server,
            |s| s.id() == id,
            "server",
            id.to_string(),
        )?;
        self.outbox.push(events);
        Ok(())
    }

    async fn delete(&self, server: &mut Server) -> Result<(), RepoError> {
        let events = server.pull_events();
        lock(&self.items).retain(|s| s.id() != server.id());
        self.outbox.push(events);
        Ok(())
    }
}

pub struct MemoryServerGroupRepository {
    items: Mutex<Vec<ServerGroup>>,
    outbox: Arc<MemoryOutbox>,
}

impl MemoryServerGroupRepository {
    #[must_use]
    pub fn new(outbox: Arc<MemoryOutbox>) -> Self {
        Self {
            items: Mutex::default(),
            outbox,
        }
    }

    #[must_use]
    pub fn get_sync(&self, id: ServerGroupId) -> Option<ServerGroup> {
        lock(&self.items).iter().find(|g| g.id() == id).cloned()
    }

    /// Every group, by position.
    #[must_use]
    pub fn all(&self) -> Vec<ServerGroup> {
        let mut all = lock(&self.items).clone();
        all.sort_by_key(|g| (g.position(), g.id()));
        all
    }
}

#[async_trait]
impl ServerGroupRepository for MemoryServerGroupRepository {
    async fn get(&self, id: ServerGroupId) -> Result<Option<ServerGroup>, RepoError> {
        Ok(self.get_sync(id))
    }

    async fn find_by_name(&self, name: &ServerGroupName) -> Result<Option<ServerGroup>, RepoError> {
        let wanted = name.as_str().to_lowercase();
        Ok(lock(&self.items)
            .iter()
            .find(|g| g.name().as_str().to_lowercase() == wanted)
            .cloned())
    }

    async fn list(&self) -> Result<Vec<ServerGroup>, RepoError> {
        Ok(self.all())
    }

    async fn save(&self, group: &mut ServerGroup) -> Result<(), RepoError> {
        let events = group.pull_events();
        let id = group.id();
        save_versioned(
            &mut lock(&self.items),
            group,
            |g| g.id() == id,
            "server_group",
            id.to_string(),
        )?;
        self.outbox.push(events);
        Ok(())
    }

    async fn delete(&self, group: &mut ServerGroup) -> Result<(), RepoError> {
        let events = group.pull_events();
        lock(&self.items).retain(|g| g.id() != group.id());
        self.outbox.push(events);
        Ok(())
    }
}

pub struct MemoryPlanRepository {
    items: Mutex<Vec<BackupPlan>>,
    outbox: Arc<MemoryOutbox>,
}

impl MemoryPlanRepository {
    #[must_use]
    pub fn new(outbox: Arc<MemoryOutbox>) -> Self {
        Self {
            items: Mutex::default(),
            outbox,
        }
    }

    #[must_use]
    pub fn get_sync(&self, id: PlanId) -> Option<BackupPlan> {
        lock(&self.items).iter().find(|p| p.id() == id).cloned()
    }

    #[must_use]
    pub fn all(&self) -> Vec<BackupPlan> {
        lock(&self.items).clone()
    }
}

#[async_trait]
impl PlanRepository for MemoryPlanRepository {
    async fn get(&self, id: PlanId) -> Result<Option<BackupPlan>, RepoError> {
        Ok(self.get_sync(id))
    }

    async fn find_by_name(
        &self,
        server: ServerId,
        name: &PlanName,
    ) -> Result<Option<BackupPlan>, RepoError> {
        let wanted = name.as_str().to_lowercase();
        Ok(lock(&self.items)
            .iter()
            .find(|p| {
                p.server_id() == server
                    && !p.is_deleted()
                    && p.name().as_str().to_lowercase() == wanted
            })
            .cloned())
    }

    async fn list_by_server(&self, server: ServerId) -> Result<Vec<BackupPlan>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .filter(|p| p.server_id() == server && !p.is_deleted())
            .cloned()
            .collect())
    }

    async fn list(&self) -> Result<Vec<BackupPlan>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .filter(|p| !p.is_deleted())
            .cloned()
            .collect())
    }

    async fn taken_subdirs(&self) -> Result<Vec<RepoSubdir>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .map(|p| p.repo_subdir().clone())
            .collect())
    }

    async fn save(&self, plan: &mut BackupPlan) -> Result<(), RepoError> {
        let events = plan.pull_events();
        let id = plan.id();
        save_versioned(
            &mut lock(&self.items),
            plan,
            |p| p.id() == id,
            "plan",
            id.to_string(),
        )?;
        self.outbox.push(events);
        Ok(())
    }
}

/// Run repository with hooks to inject cancellations and failures at a given phase.
pub struct MemoryRunRepository {
    items: Mutex<Vec<BackupRun>>,
    outbox: Arc<MemoryOutbox>,
    cancel_on_phase: Mutex<Option<(RunPhase, CancellationToken)>>,
    fail_on_phase: Mutex<Option<RunPhase>>,
    saves: Mutex<usize>,
}

impl MemoryRunRepository {
    #[must_use]
    pub fn new(outbox: Arc<MemoryOutbox>) -> Self {
        Self {
            items: Mutex::default(),
            outbox,
            cancel_on_phase: Mutex::default(),
            fail_on_phase: Mutex::default(),
            saves: Mutex::default(),
        }
    }

    #[must_use]
    pub fn get_sync(&self, id: RunId) -> Option<BackupRun> {
        lock(&self.items).iter().find(|r| r.id() == id).cloned()
    }

    #[must_use]
    pub fn all(&self) -> Vec<BackupRun> {
        lock(&self.items).clone()
    }

    /// Cancels `token` as soon as a run is saved with `phase` in progress.
    pub fn cancel_on_phase(&self, phase: RunPhase, token: CancellationToken) {
        *lock(&self.cancel_on_phase) = Some((phase, token));
    }

    /// Fails every save of a run with `phase` in progress (persistence outage).
    pub fn fail_on_phase(&self, phase: RunPhase) {
        *lock(&self.fail_on_phase) = Some(phase);
    }

    #[must_use]
    pub fn save_count(&self) -> usize {
        *lock(&self.saves)
    }
}

fn open_phase(run: &BackupRun) -> Option<RunPhase> {
    run.phases()
        .iter()
        .filter(|p| p.attempt() == run.attempt() && p.is_open())
        .map(arka_domain::execution::PhaseRecord::phase)
        .max()
}

#[async_trait]
impl RunRepository for MemoryRunRepository {
    async fn get(&self, id: RunId) -> Result<Option<BackupRun>, RepoError> {
        Ok(self.get_sync(id))
    }

    async fn find_active_by_plan(&self, plan: PlanId) -> Result<Option<BackupRun>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .find(|r| r.plan().plan_id() == plan && !r.state().is_terminal())
            .cloned())
    }

    async fn list_active(&self) -> Result<Vec<BackupRun>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .filter(|r| !r.state().is_terminal())
            .cloned()
            .collect())
    }

    async fn save(&self, run: &mut BackupRun) -> Result<(), RepoError> {
        let phase = open_phase(run);
        if phase.is_some() && phase == *lock(&self.fail_on_phase) {
            return Err(RepoError::Backend("database is locked".into()));
        }
        let events = run.pull_events();
        {
            let mut items = lock(&self.items);
            match items.iter().position(|r| r.id() == run.id()) {
                Some(i) => items[i] = run.clone(),
                None => items.push(run.clone()),
            }
        }
        *lock(&self.saves) += 1;
        self.outbox.push(events);
        if let Some((wanted, token)) = lock(&self.cancel_on_phase).as_ref()
            && phase == Some(*wanted)
        {
            token.cancel();
        }
        Ok(())
    }
}

pub struct MemoryVersionRepository {
    items: Mutex<Vec<BackupVersion>>,
    outbox: Arc<MemoryOutbox>,
}

impl MemoryVersionRepository {
    #[must_use]
    pub fn new(outbox: Arc<MemoryOutbox>) -> Self {
        Self {
            items: Mutex::default(),
            outbox,
        }
    }

    #[must_use]
    pub fn get_sync(&self, id: VersionId) -> Option<BackupVersion> {
        lock(&self.items).iter().find(|v| v.id() == id).cloned()
    }

    #[must_use]
    pub fn all(&self) -> Vec<BackupVersion> {
        lock(&self.items).clone()
    }
}

#[async_trait]
impl VersionRepository for MemoryVersionRepository {
    async fn get(&self, id: VersionId) -> Result<Option<BackupVersion>, RepoError> {
        Ok(self.get_sync(id))
    }

    async fn list_by_plan(&self, plan: PlanId) -> Result<Vec<BackupVersion>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .filter(|v| v.plan_id() == plan)
            .cloned()
            .collect())
    }

    async fn list_by_destination(
        &self,
        destination: DestinationId,
    ) -> Result<Vec<BackupVersion>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .filter(|v| !v.status().is_deleted() && v.copy(destination).is_some())
            .cloned()
            .collect())
    }

    async fn has_dedup_versions(&self, destination: DestinationId) -> Result<bool, RepoError> {
        Ok(lock(&self.items).iter().any(|v| {
            !v.status().is_deleted() && v.format().is_dedup() && v.copy(destination).is_some()
        }))
    }

    async fn save(&self, version: &mut BackupVersion) -> Result<(), RepoError> {
        let events = version.pull_events();
        let id = version.id();
        save_versioned(
            &mut lock(&self.items),
            version,
            |v| v.id() == id,
            "version",
            id.to_string(),
        )?;
        self.outbox.push(events);
        Ok(())
    }
}

pub struct MemorySettingsRepository {
    settings: Mutex<Settings>,
}

impl MemorySettingsRepository {
    #[must_use]
    pub fn new(settings: Settings) -> Self {
        Self {
            settings: Mutex::new(settings),
        }
    }

    #[must_use]
    pub fn current(&self) -> Settings {
        lock(&self.settings).clone()
    }

    pub fn update(&self, change: impl FnOnce(&mut Settings)) {
        change(&mut lock(&self.settings));
    }
}

#[async_trait]
impl SettingsRepository for MemorySettingsRepository {
    async fn get(&self) -> Result<Settings, RepoError> {
        Ok(self.current())
    }

    async fn save(&self, settings: &Settings) -> Result<(), RepoError> {
        *lock(&self.settings) = settings.clone();
        Ok(())
    }
}
