//! In-memory fakes of the container ports and [`ContainersEnv`], a wired Containers context
//! for tests (feature `testing`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc
)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use arka_domain::DomainEvent;
use arka_domain::containers::{
    ComposeProject, ComposeService, ContainerAction, ContainerGroup, ContainerGroupId,
    ContainerGroupName, ContainerGroupParts, ContainerHealth, ContainerId, ContainerInventory,
    ContainerInventoryParts, ContainerName, ContainerObservation, ContainerState, ImageRef,
    InventorySnapshot, ObservedContainer,
};
use arka_domain::inventory::{
    Access, AccessKind, DockerTransport, Host, MonitoringMode, Server, ServerHealth, ServerName,
    SocketPath,
};
use arka_domain::shared::{Appearance, ServerId};
use arka_time::{SignedDuration, Timestamp};
use async_trait::async_trait;
use futures::executor::block_on;

use super::ContainersContext;
use super::dto::DockerViaDto;
use super::logs::ContainerLogSessions;
use super::ports::{
    ActionDone, ContainerActuator, ContainerDetail, ContainerGroupRepository, ContainerHistoryRow,
    ContainerInspector, ContainerInventoryRepository, ContainerMapReader,
    ContainerMonitoringSwitch, ContainerServerRow, HistoryResolution, LogSink, LogsEnd,
    LogsRequest, MetricsHistoryReader, MetricsPoint,
};
use crate::bus::{CommandBus, QueryBus};
use crate::ports::{
    ConnectorError, ConnectorErrorKind, RepoError, ResolvedAccess, ServerRepository, ServerRow,
};
use crate::testing::{
    FixedClock, MemoryOutbox, MemoryServerRepository, StaticSchematicReader, lock, sftp_access,
};

/// A copy of an inventory at another version (what a repository stores).
#[must_use]
pub fn inventory_at(inv: &ContainerInventory, version: u64) -> ContainerInventory {
    ContainerInventory::restore(ContainerInventoryParts {
        server: inv.server(),
        reachability: inv.reachability().clone(),
        containers: inv.containers().to_vec(),
        observed_at: inv.observed_at(),
        version,
    })
}

/// A copy of a group at another version.
#[must_use]
pub fn group_at(g: &ContainerGroup, version: u64) -> ContainerGroup {
    ContainerGroup::restore(ContainerGroupParts {
        id: g.id(),
        name: g.name().clone(),
        color: g.color(),
        icon: g.icon(),
        position: g.position(),
        selectors: g.selectors().to_vec(),
        version,
    })
}

/// A container id from a small number.
#[must_use]
pub fn container_id(n: u32) -> ContainerId {
    ContainerId::new(format!("{n:0>64x}")).unwrap()
}

/// A running container, optionally of a compose project (`(project, service)`).
#[must_use]
pub fn observation(n: u32, name: &str, compose: Option<(&str, &str)>) -> ContainerObservation {
    ContainerObservation {
        id: container_id(n),
        name: ContainerName::new(name).unwrap(),
        image: ImageRef::new(format!("acme/{name}:1")).unwrap(),
        project: compose.map(|(p, _)| ComposeProject::new(p).unwrap()),
        service: compose.map(|(_, s)| ComposeService::new(s).unwrap()),
        state: ContainerState::Running,
        health: ContainerHealth::None,
        started_at: None,
        restart_count: None,
        ports: vec![],
    }
}

#[derive(Default)]
pub struct MemoryInventoryRepository {
    items: Mutex<Vec<ContainerInventory>>,
    outbox: Option<Arc<MemoryOutbox>>,
    saves: AtomicUsize,
}

impl MemoryInventoryRepository {
    #[must_use]
    pub fn new(outbox: Arc<MemoryOutbox>) -> Self {
        Self {
            items: Mutex::default(),
            outbox: Some(outbox),
            saves: AtomicUsize::new(0),
        }
    }

    #[must_use]
    pub fn all(&self) -> Vec<ContainerInventory> {
        lock(&self.items).clone()
    }

    #[must_use]
    pub fn saves(&self) -> usize {
        self.saves.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ContainerInventoryRepository for MemoryInventoryRepository {
    async fn get(&self, server: ServerId) -> Result<Option<ContainerInventory>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .find(|i| i.server() == server)
            .cloned())
    }

    async fn save(&self, inventory: &mut ContainerInventory) -> Result<(), RepoError> {
        let events = inventory.pull_events();
        let mut items = lock(&self.items);
        let stored = items.iter().position(|i| i.server() == inventory.server());
        let conflict = || RepoError::Conflict {
            entity: "container_inventory",
            id: inventory.server().to_string(),
        };
        match stored {
            Some(i) if items[i].version() != inventory.version() => return Err(conflict()),
            None if inventory.version() != 0 => return Err(conflict()),
            _ => {}
        }
        let next = inventory_at(inventory, inventory.version() + 1);
        match stored {
            Some(i) => items[i] = next.clone(),
            None => items.push(next.clone()),
        }
        *inventory = next;
        self.saves.fetch_add(1, Ordering::SeqCst);
        if let Some(outbox) = &self.outbox {
            outbox.push(events);
        }
        Ok(())
    }
}

pub struct MemoryContainerGroupRepository {
    items: Mutex<Vec<ContainerGroup>>,
    outbox: Arc<MemoryOutbox>,
}

impl MemoryContainerGroupRepository {
    #[must_use]
    pub fn new(outbox: Arc<MemoryOutbox>) -> Self {
        Self {
            items: Mutex::default(),
            outbox,
        }
    }

    #[must_use]
    pub fn get_sync(&self, id: ContainerGroupId) -> Option<ContainerGroup> {
        lock(&self.items).iter().find(|g| g.id() == id).cloned()
    }
}

#[async_trait]
impl ContainerGroupRepository for MemoryContainerGroupRepository {
    async fn get(&self, id: ContainerGroupId) -> Result<Option<ContainerGroup>, RepoError> {
        Ok(self.get_sync(id))
    }

    async fn find_by_name(
        &self,
        name: &ContainerGroupName,
    ) -> Result<Option<ContainerGroup>, RepoError> {
        let wanted = name.as_str().to_lowercase();
        Ok(lock(&self.items)
            .iter()
            .find(|g| g.name().as_str().to_lowercase() == wanted)
            .cloned())
    }

    async fn list(&self) -> Result<Vec<ContainerGroup>, RepoError> {
        let mut all = lock(&self.items).clone();
        all.sort_by_key(|g| (g.position(), g.id()));
        Ok(all)
    }

    async fn save(&self, group: &mut ContainerGroup) -> Result<(), RepoError> {
        let events = group.pull_events();
        let mut items = lock(&self.items);
        let stored = items.iter().position(|g| g.id() == group.id());
        let conflict = || RepoError::Conflict {
            entity: "container_group",
            id: group.id().to_string(),
        };
        match stored {
            Some(i) if items[i].version() != group.version() => return Err(conflict()),
            None if group.version() != 0 => return Err(conflict()),
            _ => {}
        }
        let next = group_at(group, group.version() + 1);
        match stored {
            Some(i) => items[i] = next.clone(),
            None => items.push(next.clone()),
        }
        *group = next;
        self.outbox.push(events);
        Ok(())
    }

    async fn delete(&self, group: &mut ContainerGroup) -> Result<(), RepoError> {
        let events = group.pull_events();
        lock(&self.items).retain(|g| g.id() != group.id());
        self.outbox.push(events);
        Ok(())
    }
}

/// Read models computed on the fly from the write-side fakes (the SQL projector is tested
/// in the infrastructure).
pub struct DerivedMapReader {
    servers: Arc<MemoryServerRepository>,
    inventories: Arc<MemoryInventoryRepository>,
    pub history: Mutex<Vec<(ServerId, String, ContainerHistoryRow)>>,
}

#[async_trait]
impl ContainerMapReader for DerivedMapReader {
    async fn servers(&self) -> Result<Vec<ContainerServerRow>, RepoError> {
        let inventories = self.inventories.all();
        Ok(self
            .servers
            .all()
            .iter()
            .filter_map(|s| {
                let Some(Access::Docker {
                    transport,
                    monitoring,
                }) = s.access(AccessKind::Docker)
                else {
                    return None;
                };
                let inv = inventories.iter().find(|i| i.server() == s.id());
                Some(ContainerServerRow {
                    server_id: s.id(),
                    monitoring: *monitoring,
                    via: match transport {
                        DockerTransport::Ssh { .. } => DockerViaDto::Ssh,
                        DockerTransport::SftpCredentials { .. } => DockerViaDto::Sftp,
                        DockerTransport::Local { .. } => DockerViaDto::Local,
                    },
                    reachability: inv.map(|i| i.reachability().clone()).unwrap_or_default(),
                    observed_at: inv.and_then(ContainerInventory::observed_at),
                })
            })
            .collect())
    }

    async fn containers(&self) -> Result<Vec<(ServerId, ObservedContainer)>, RepoError> {
        Ok(self
            .inventories
            .all()
            .iter()
            .flat_map(|i| i.containers().iter().map(|c| (i.server(), c.clone())))
            .collect())
    }

    async fn history(
        &self,
        server: ServerId,
        name: &str,
        limit: u32,
    ) -> Result<Vec<ContainerHistoryRow>, RepoError> {
        Ok(lock(&self.history)
            .iter()
            .rev()
            .filter(|(s, n, _)| *s == server && n == name)
            .take(usize::try_from(limit).unwrap_or(usize::MAX))
            .map(|(_, _, h)| h.clone())
            .collect())
    }
}

/// The global pause in memory.
#[derive(Default)]
pub struct MemorySwitch(AtomicBool);

#[async_trait]
impl ContainerMonitoringSwitch for MemorySwitch {
    fn paused(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    async fn set_paused(&self, paused: bool) -> Result<(), RepoError> {
        self.0.store(paused, Ordering::SeqCst);
        Ok(())
    }
}

/// Answers `inspect` with a fixed detail and counts the calls (a connection each).
#[derive(Default)]
pub struct FakeInspector {
    pub calls: AtomicUsize,
    pub fail: AtomicBool,
}

#[async_trait]
impl ContainerInspector for FakeInspector {
    async fn inspect(
        &self,
        _server: ServerId,
        _id: &ContainerId,
    ) -> Result<ContainerDetail, ConnectorError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            return Err(ConnectorError::new(
                ConnectorErrorKind::Network,
                "connection refused",
            ));
        }
        Ok(ContainerDetail {
            ports: vec!["8080→80/tcp".into()],
            mounts: vec![],
            networks: vec!["shop_default".into()],
            labels: vec![("com.docker.compose.project".into(), "shop".into())],
            healthcheck: None,
            restart_count: 0,
            command: Some("mysqld".into()),
            created_at: None,
        })
    }
}

/// Records the actions and answers with a fixed result. A held gate makes `act` wait (to
/// observe the slot of the server).
#[derive(Default)]
pub struct FakeActuator {
    pub calls: Mutex<Vec<(ServerId, ContainerId, ContainerAction)>>,
    pub fail: AtomicBool,
    pub already: AtomicBool,
    pub logs_opened: AtomicUsize,
}

#[async_trait]
impl ContainerActuator for FakeActuator {
    async fn act(
        &self,
        conn: &ResolvedAccess,
        id: &ContainerId,
        action: ContainerAction,
    ) -> Result<ActionDone, ConnectorError> {
        lock(&self.calls).push((conn.server_id, id.clone(), action));
        if self.fail.load(Ordering::SeqCst) {
            return Err(ConnectorError::new(
                ConnectorErrorKind::Protocol,
                "docker: cannot stop container",
            ));
        }
        Ok(if self.already.load(Ordering::SeqCst) {
            ActionDone::AlreadyInState
        } else {
            ActionDone::Done
        })
    }

    async fn open_logs(
        &self,
        _conn: &ResolvedAccess,
        _id: &ContainerId,
        request: LogsRequest,
        sink: Arc<dyn LogSink>,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Result<(), ConnectorError> {
        self.logs_opened.fetch_add(1, Ordering::SeqCst);
        for i in 0..request.tail.min(3) {
            sink.chunk(i == 2, format!("line {i}\n").into_bytes());
        }
        if request.follow {
            // Ends when the stream is closed (like the adapter).
            std::thread::spawn(move || {
                while !cancel.is_cancelled() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                sink.ended(LogsEnd::Closed);
            });
        } else {
            sink.ended(LogsEnd::Finished);
        }
        Ok(())
    }
}

/// The history in memory (points by server and name).
#[derive(Default)]
pub struct MemoryHistory {
    pub points: Mutex<Vec<(ServerId, String, HistoryResolution, MetricsPoint)>>,
}

#[async_trait]
impl MetricsHistoryReader for MemoryHistory {
    async fn points(
        &self,
        server: ServerId,
        container: &str,
        resolution: HistoryResolution,
        from: Timestamp,
    ) -> Result<Vec<MetricsPoint>, RepoError> {
        Ok(lock(&self.points)
            .iter()
            .filter(|(s, n, r, p)| {
                *s == server && n == container && *r == resolution && p.at >= from
            })
            .map(|(_, _, _, p)| p.clone())
            .collect())
    }
}

/// Collects what a log stream sends.
#[derive(Default)]
pub struct CollectingLogSink {
    pub chunks: Mutex<Vec<(bool, String)>>,
    pub end: Mutex<Option<LogsEnd>>,
}

impl LogSink for CollectingLogSink {
    fn chunk(&self, stderr: bool, data: Vec<u8>) {
        lock(&self.chunks).push((stderr, String::from_utf8_lossy(&data).into_owned()));
    }

    fn ended(&self, end: LogsEnd) {
        *lock(&self.end) = Some(end);
    }
}

/// A wired Containers context over in-memory fakes.
pub struct ContainersEnv {
    pub outbox: Arc<MemoryOutbox>,
    pub servers: Arc<MemoryServerRepository>,
    pub inventories: Arc<MemoryInventoryRepository>,
    pub groups: Arc<MemoryContainerGroupRepository>,
    pub map: Arc<DerivedMapReader>,
    pub schematic: Arc<StaticSchematicReader>,
    pub switch: Arc<MemorySwitch>,
    pub inspector: Arc<FakeInspector>,
    pub clock: Arc<FixedClock>,
    pub actuator: Arc<FakeActuator>,
    pub slots: Arc<crate::testing::FakeServerSlots>,
    pub secrets: Arc<crate::testing::MemorySecretStore>,
    pub plans: Arc<crate::testing::MemoryPlanRepository>,
    pub history: Arc<MemoryHistory>,
    pub logs: Arc<ContainerLogSessions>,
    commands: CommandBus,
    queries: QueryBus,
}

impl Default for ContainersEnv {
    fn default() -> Self {
        Self::new()
    }
}

impl ContainersEnv {
    #[must_use]
    pub fn new() -> Self {
        let outbox = Arc::new(MemoryOutbox::default());
        let servers = Arc::new(MemoryServerRepository::new(outbox.clone()));
        let inventories = Arc::new(MemoryInventoryRepository::new(outbox.clone()));
        let groups = Arc::new(MemoryContainerGroupRepository::new(outbox.clone()));
        let map = Arc::new(DerivedMapReader {
            servers: servers.clone(),
            inventories: inventories.clone(),
            history: Mutex::default(),
        });
        let schematic = Arc::new(StaticSchematicReader::default());
        let switch = Arc::new(MemorySwitch::default());
        let inspector = Arc::new(FakeInspector::default());
        let clock = Arc::new(FixedClock::default());
        let actuator = Arc::new(FakeActuator::default());
        let slots = Arc::new(crate::testing::FakeServerSlots::default());
        let secrets = Arc::new(crate::testing::MemorySecretStore::default());
        // The SFTP login the Docker access of the seeded servers reuses.
        secrets.insert("arka/web-01/sftp", "pw");
        let plans = Arc::new(crate::testing::MemoryPlanRepository::new(outbox.clone()));
        let history = Arc::new(MemoryHistory::default());
        let logs = Arc::new(ContainerLogSessions::new());
        let ctx = ContainersContext {
            servers: servers.clone(),
            inventories: inventories.clone(),
            groups: groups.clone(),
            map: map.clone(),
            schematic: schematic.clone(),
            switch: switch.clone(),
            inspector: inspector.clone(),
            outbox: outbox.clone(),
            clock: clock.clone(),
            actuator: actuator.clone(),
            slots: slots.clone(),
            secrets: secrets.clone(),
            plans: plans.clone(),
            history: history.clone(),
            connectors: Arc::new(crate::ports::ConnectorRegistry::new()),
            logs: logs.clone(),
        };
        let commands =
            super::register_commands(CommandBus::builder_without_transactions(), &ctx).build();
        let queries = super::register_queries(QueryBus::builder(), &ctx).build();
        Self {
            outbox,
            servers,
            inventories,
            groups,
            map,
            schematic,
            switch,
            inspector,
            clock,
            actuator,
            slots,
            secrets,
            plans,
            history,
            logs,
            commands,
            queries,
        }
    }

    #[must_use]
    pub const fn commands(&self) -> &CommandBus {
        &self.commands
    }

    #[must_use]
    pub const fn queries(&self) -> &QueryBus {
        &self.queries
    }

    fn register(&self, name: &str, accesses: Vec<Access>) -> ServerId {
        let mut server = Server::register(
            ServerId::new(),
            ServerName::new(name).unwrap(),
            Host::parse("10.0.0.12").unwrap(),
            accesses,
            vec![],
            self.clock.now(),
        )
        .unwrap();
        server.pull_events();
        block_on(self.servers.save(&mut server)).unwrap();
        let id = server.id();
        let mut rows: Vec<ServerRow> =
            block_on(crate::ports::SchematicReader::servers(&*self.schematic)).unwrap();
        rows.push(ServerRow {
            id,
            name: name.to_owned(),
            host: "10.0.0.12".to_owned(),
            tags: vec![],
            health: ServerHealth::Online,
            latency_ms: Some(4),
            offline_since: None,
            accesses: server.access_kinds(),
            plan_count: 0,
            group_id: None,
            appearance: Appearance::default(),
            group_color: None,
        });
        self.schematic.set(rows, vec![]);
        id
    }

    /// A server with SFTP only (no Docker).
    pub fn seed_plain_server(&self, name: &str) -> ServerId {
        self.register(name, vec![sftp_access(None)])
    }

    /// A server whose Docker uses the SFTP credentials (`OnDemand`) and an inventory with
    /// these running containers (`(name, Some((project, service)))`).
    pub fn seed_inventory(
        &self,
        name: &str,
        containers: &[(&str, Option<(&str, &str)>)],
    ) -> ServerId {
        let id = self.register(
            name,
            vec![
                sftp_access(None),
                Access::Docker {
                    transport: DockerTransport::SftpCredentials {
                        socket: SocketPath::standard(),
                    },
                    monitoring: MonitoringMode::OnDemand,
                },
            ],
        );
        let offset = u32::try_from(self.inventories.all().len() * 100).unwrap();
        let mut inv = ContainerInventory::new(id);
        inv.observe(
            InventorySnapshot {
                engine_version: "27.3.1".into(),
                containers: containers
                    .iter()
                    .enumerate()
                    .map(|(i, (n, c))| observation(offset + u32::try_from(i).unwrap() + 1, n, *c))
                    .collect(),
            },
            self.clock.now(),
        )
        .unwrap();
        block_on(self.inventories.save(&mut inv)).unwrap();
        id
    }

    pub fn set_health(&self, server: ServerId, health: ServerHealth) {
        let mut rows = block_on(crate::ports::SchematicReader::servers(&*self.schematic)).unwrap();
        for row in &mut rows {
            if row.id == server {
                row.health = health;
            }
        }
        self.schematic.set(rows, vec![]);
    }

    #[must_use]
    pub fn group(&self, id: ContainerGroupId) -> ContainerGroup {
        self.groups.get_sync(id).expect("group")
    }

    #[must_use]
    pub fn server(&self, id: ServerId) -> Server {
        self.servers.get_sync(id).expect("server")
    }

    #[must_use]
    pub fn events(&self) -> Vec<DomainEvent> {
        self.outbox.events()
    }

    #[must_use]
    pub fn events_named(&self, name: &str) -> usize {
        self.outbox.count(name)
    }

    #[must_use]
    pub fn inventory_saves(&self) -> usize {
        self.inventories.saves()
    }

    pub fn advance(&self, by: SignedDuration) {
        self.clock.advance(by);
    }
}
