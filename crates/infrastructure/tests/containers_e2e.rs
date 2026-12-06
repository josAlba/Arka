//! The Containers context over SQLite (SDD §6.8, §6.9, §13): repositories, outbox codec,
//! read models (`rm_container_*`), their rebuild, the activity entries and the persisted
//! pause; and, with a real Docker engine reachable only over SSH (`docker:dind` +
//! `linuxserver/openssh-server`), the contract battery of `ContainerProbe` over the API and
//! the CLI, and the monitor end to end (inventory, telemetry, a recreated container that
//! keeps its group, `Off` closing the connection).
//!
//! `cargo test -p arka-infrastructure --test containers_e2e -- --include-ignored` (Docker).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

#[path = "../../engines/tests/docker_lab/mod.rs"]
mod docker_lab;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use arka_application::bus::{CommandBus, QueryBus};
use arka_application::containers::commands::{
    CreateContainerGroup, MarkDockerUnreachable, MoveContainerToGroup, ObserveContainers,
    SetContainerMonitoring,
};
use arka_application::containers::dto::{
    ConnectionStatusDto, ContainerConnectionEvent, ContainerMetricsEvent, ContainerStatusDto,
    ContainerTargetDto, MonitoringModeDto, ReachabilityDto,
};
use arka_application::containers::ports::{
    ContainerDetail, ContainerInspector, ContainerMonitoringSwitch, ContainerProbe,
    ContainerSession,
};
use arka_application::containers::queries::GetContainerMap;
use arka_application::containers::{ContainersContext, register_commands, register_queries};
use arka_application::ports::{
    AccessTester, ActivityFilter, ActivityPageRequest, ActivityReader, ConnectorError,
    ConnectorErrorKind, ResolvedAccess, ServerRepository,
};
use arka_application::testing::{FixedClock, MemorySecretStore};
use arka_domain::containers::{
    ContainerHealth, ContainerId, ContainerName, ContainerObservation, ContainerState, ImageRef,
    InventorySnapshot, UnreachableKind, UnreachableReason,
};
use arka_domain::inventory::{
    Access, DockerTransport, Host, HostKeyFingerprint, KeyFilePath, MonitoringMode, Port,
    SecretRef, Server, ServerName, SocketPath, SshAuth, Username,
};
use arka_domain::services::NextFireCalculator;
use arka_domain::shared::ServerId;
use arka_infrastructure::containers::{
    ContainerMonitor, ContainerTelemetry, DockerProbe, MonitorConfig, MonitorDeps,
    SqliteContainerGroupRepository, SqliteContainerInventoryRepository, SqliteContainerMapReader,
    SqliteMonitoringSwitch,
};
use arka_infrastructure::persistence::{Database, Persistence};
use arka_time::{SignedDuration, Timestamp};
use async_trait::async_trait;
use secrecy::SecretString;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

struct NoInspector;

#[async_trait]
impl ContainerInspector for NoInspector {
    async fn inspect(
        &self,
        _s: ServerId,
        _id: &ContainerId,
    ) -> Result<ContainerDetail, ConnectorError> {
        Err(ConnectorError::new(ConnectorErrorKind::Unsupported, "test"))
    }
}

struct Lab {
    _dir: TempDir,
    p: Persistence,
    clock: Arc<FixedClock>,
    switch: Arc<SqliteMonitoringSwitch>,
    commands: Arc<CommandBus>,
    queries: QueryBus,
}

async fn lab(inspector: Arc<dyn ContainerInspector>) -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let clock = Arc::new(FixedClock::at(
        arka_time::utc_at(2026, 11, 27, 10, 0, 0).unwrap(),
    ));
    let p = Persistence::new(
        db.clone(),
        dir.path().join("ArkaBackups"),
        Arc::new(NextFireCalculator::utc()),
        clock.clone(),
    );
    let switch = Arc::new(SqliteMonitoringSwitch::load(db.clone()).await.unwrap());
    let ctx = ContainersContext {
        servers: p.servers.clone(),
        inventories: Arc::new(SqliteContainerInventoryRepository::new(db.clone())),
        groups: Arc::new(SqliteContainerGroupRepository::new(db.clone())),
        map: Arc::new(SqliteContainerMapReader::new(db.clone())),
        schematic: p.schematic.clone(),
        switch: switch.clone(),
        inspector,
        outbox: p.outbox.clone(),
        clock: clock.clone(),
        actuator: Arc::new(arka_infrastructure::containers::DockerActuator::new()),
        slots: Arc::new(arka_application::testing::FakeServerSlots::default()),
        secrets: Arc::new(MemorySecretStore::default()),
        plans: p.plans.clone(),
        history: Arc::new(arka_infrastructure::containers::SqliteMetricsHistory::new(
            db.clone(),
        )),
        connectors: Arc::new(arka_infrastructure::connectors::default_registry()),
        logs: Arc::new(arka_application::containers::logs::ContainerLogSessions::new()),
    };
    let commands = Arc::new(register_commands(CommandBus::builder(p.scope.clone()), &ctx).build());
    let queries = register_queries(QueryBus::builder(), &ctx).build();
    Lab {
        _dir: dir,
        p,
        clock,
        switch,
        commands,
        queries,
    }
}

fn container(
    n: u8,
    name: &str,
    state: ContainerState,
    compose: Option<(&str, &str)>,
) -> ContainerObservation {
    ContainerObservation {
        id: ContainerId::new(format!("{n:0>64x}")).unwrap(),
        name: ContainerName::new(name).unwrap(),
        image: ImageRef::new("mysql:8.4").unwrap(),
        project: compose.map(|(p, _)| arka_domain::containers::ComposeProject::new(p).unwrap()),
        service: compose.map(|(_, s)| arka_domain::containers::ComposeService::new(s).unwrap()),
        state,
        health: ContainerHealth::Healthy,
        started_at: Some(arka_time::utc_at(2026, 11, 20, 0, 0, 0).unwrap()),
        restart_count: Some(0),
        ports: vec![],
    }
}

async fn register(
    p: &Persistence,
    name: &str,
    transport: DockerTransport,
    extra: Vec<Access>,
) -> ServerId {
    let mut accesses = extra;
    accesses.push(Access::Docker {
        transport,
        monitoring: MonitoringMode::OnDemand,
    });
    let mut server = Server::register(
        ServerId::new(),
        ServerName::new(name).unwrap(),
        Host::parse("127.0.0.1").unwrap(),
        accesses,
        vec![],
        Timestamp::now(),
    )
    .unwrap();
    p.servers.save(&mut server).await.unwrap();
    server.id()
}

fn sftp() -> Access {
    Access::Sftp {
        port: Port::SSH,
        user: Username::new("deploy").unwrap(),
        auth: SshAuth::PrivateKey {
            path: KeyFilePath::new("~/.ssh/id_ed25519").unwrap(),
            passphrase: None,
        },
        host_key: None,
        jump: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inventories_groups_and_read_models_over_sqlite() {
    let lab = lab(Arc::new(NoInspector)).await;
    let web = register(
        &lab.p,
        "web-01",
        DockerTransport::SftpCredentials {
            socket: SocketPath::standard(),
        },
        vec![sftp()],
    )
    .await;
    let observe = |containers: Vec<ContainerObservation>| ObserveContainers {
        server_id: web,
        snapshot: InventorySnapshot {
            engine_version: "27.3.1".into(),
            containers,
        },
    };
    let running = ContainerState::Running;
    lab.commands
        .dispatch(observe(vec![
            container(1, "shop-db", running, Some(("shop", "db"))),
            container(2, "traefik", running, None),
        ]))
        .await
        .unwrap();
    // A group and a move (exact rule by compose service).
    let group = lab
        .commands
        .dispatch(CreateContainerGroup {
            name: "Tienda online".into(),
            color: None,
            icon: None,
        })
        .await
        .unwrap();
    lab.commands
        .dispatch(MoveContainerToGroup {
            target: ContainerTargetDto::Container {
                server_id: web.to_string(),
                name: "shop-db".into(),
            },
            group_id: Some(group.to_string()),
        })
        .await
        .unwrap();
    // shop-db is OOM-killed, then recreated with another id.
    lab.clock.advance(SignedDuration::from_secs(2));
    lab.commands
        .dispatch(observe(vec![
            container(
                1,
                "shop-db",
                ContainerState::exited(137, true).unwrap(),
                Some(("shop", "db")),
            ),
            container(2, "traefik", running, None),
        ]))
        .await
        .unwrap();
    lab.clock.advance(SignedDuration::from_secs(2));
    lab.commands
        .dispatch(observe(vec![
            container(9, "shop-db", running, Some(("shop", "db"))),
            container(2, "traefik", running, None),
        ]))
        .await
        .unwrap();
    lab.p.projections.catch_up().await.unwrap();

    let map = lab.queries.ask(GetContainerMap).await.unwrap();
    assert_eq!(map.servers.len(), 1);
    assert_eq!(map.servers[0].reachability, ReachabilityDto::Reachable);
    assert_eq!(map.servers[0].engine_version.as_deref(), Some("27.3.1"));
    assert_eq!(map.containers.len(), 2);
    let db = map.containers.iter().find(|c| c.name == "shop-db").unwrap();
    assert_eq!(db.id, format!("{:0>64x}", 9), "the new id");
    assert_eq!(
        db.group_id.as_deref(),
        Some(group.to_string().as_str()),
        "a recreated container keeps its group"
    );
    assert_eq!(db.project.as_deref(), Some("shop"));
    assert_eq!(map.groups[0].container_count, 1);

    // The activity journal and the history of the container (by name).
    let page = lab
        .p
        .activity
        .list_activity(&ActivityFilter::default(), ActivityPageRequest::first(50))
        .await
        .unwrap();
    let messages: Vec<_> = page.items.iter().map(|a| a.message.clone()).collect();
    assert!(
        messages
            .iter()
            .any(|m| m == "`shop-db` (web-01) se ha detenido: código 137, sin memoria (OOM)"),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("se ha recreado")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("Grupo de contenedores Tienda online creado")),
        "{messages:?}"
    );

    // Unreachable, then Off: the inventory stays, without live data.
    lab.clock.advance(SignedDuration::from_secs(2));
    lab.commands
        .dispatch(MarkDockerUnreachable {
            server_id: web,
            reason: UnreachableReason::new(UnreachableKind::SocketPermission, "permission denied"),
        })
        .await
        .unwrap();
    lab.commands
        .dispatch(SetContainerMonitoring {
            server_id: web.to_string(),
            mode: MonitoringModeDto::Off,
        })
        .await
        .unwrap();
    lab.p.projections.catch_up().await.unwrap();
    let map = lab.queries.ask(GetContainerMap).await.unwrap();
    assert_eq!(map.servers[0].reachability, ReachabilityDto::Unreachable);
    assert_eq!(map.servers[0].monitoring, MonitoringModeDto::Off);
    assert!(
        map.containers
            .iter()
            .all(|c| c.status == ContainerStatusDto::NoData)
    );
    assert_eq!(map.containers.len(), 2);

    // The read models rebuild identically from the outbox (the codec of every event).
    let before = map.clone();
    lab.p.projections.rebuild().await.unwrap();
    let after = lab.queries.ask(GetContainerMap).await.unwrap();
    assert_eq!(after.containers, before.containers);
    assert_eq!(after.servers.len(), before.servers.len());

    // The pause is persisted.
    lab.switch.set_paused(true).await.unwrap();
    let reloaded = SqliteMonitoringSwitch::load(lab.p.db.clone())
        .await
        .unwrap();
    assert!(reloaded.paused());
    assert!(lab.queries.ask(GetContainerMap).await.unwrap().paused);

    // Removing the Docker access drops the server from the tab.
    let mut server = lab.p.servers.get(web).await.unwrap().unwrap();
    server
        .remove_access(
            arka_domain::inventory::AccessKind::Docker,
            0,
            Timestamp::now(),
        )
        .unwrap();
    lab.p.servers.save(&mut server).await.unwrap();
    lab.p.projections.catch_up().await.unwrap();
    assert!(
        lab.queries
            .ask(GetContainerMap)
            .await
            .unwrap()
            .servers
            .is_empty()
    );
}

// --- With a real Docker engine ------------------------------------------------------------

use docker_lab::{DockerLab, SOCKET, SSH_PASSWORD, SSH_USER};

fn resolved(lab: &DockerLab, host_key: Option<String>) -> ResolvedAccess {
    let secret = SecretRef::new("arka/docker/password").unwrap();
    ResolvedAccess::new(
        ServerId::new(),
        Host::parse("127.0.0.1").unwrap(),
        Access::Docker {
            transport: DockerTransport::Ssh {
                port: Port::new(lab.ssh_port).unwrap(),
                user: Username::new(SSH_USER).unwrap(),
                auth: SshAuth::Password(secret.clone()),
                host_key: host_key.map(|k| HostKeyFingerprint::new(k).unwrap()),
                socket: SocketPath::new(SOCKET).unwrap(),
            },
            monitoring: MonitoringMode::OnDemand,
        },
        Duration::from_secs(20),
        vec![(secret, SecretString::from(SSH_PASSWORD))],
    )
}

/// The contract of `ContainerProbe`: every implementation (API and CLI) answers the same.
async fn contract(session: &Arc<dyn ContainerSession>) {
    let engine = session.engine().await.unwrap();
    assert!(!engine.version.is_empty() && engine.cpus >= 1);
    assert_eq!(engine.containers, 4);
    let list = session.list().await.unwrap();
    let names: Vec<_> = list.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["broken", "done", "shop-api", "shop-db"]);
    let db = list.iter().find(|c| c.name.as_str() == "shop-db").unwrap();
    assert_eq!(db.state, ContainerState::Running);
    assert_eq!(db.project.as_ref().unwrap().as_str(), "shop");
    assert_eq!(db.service.as_ref().unwrap().as_str(), "db");
    assert!(db.started_at.is_some() && db.restart_count == Some(0));
    assert!(
        db.ports
            .iter()
            .any(|p| p.private == 3306 && p.public == Some(13306))
    );
    let broken = list.iter().find(|c| c.name.as_str() == "broken").unwrap();
    assert_eq!(
        broken.state,
        ContainerState::Exited {
            code: 3,
            oom_killed: false
        }
    );
    let done = list.iter().find(|c| c.name.as_str() == "done").unwrap();
    assert_eq!(
        done.state,
        ContainerState::Exited {
            code: 0,
            oom_killed: false
        }
    );
    let detail = session.inspect(&db.id).await.unwrap();
    assert!(
        !format!("{detail:?}").contains("hunter2"),
        "never the environment"
    );
    assert!(
        detail
            .labels
            .iter()
            .any(|(k, v)| k == "com.docker.compose.project" && v == "shop")
    );
    let stats = session.stats(&db.id).await.unwrap();
    assert!(
        stats.memory_used > 0
            || matches!(
                stats.cpu,
                arka_application::containers::ports::CpuReading::Percent(_)
            )
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn the_probe_passes_the_same_contract_over_the_api_and_the_cli() {
    let docker = DockerLab::start(true).await;
    docker.seed().await;
    let probe = DockerProbe::new();
    // An unconfirmed host key: the monitor never connects; the access test reports it.
    let err = ContainerProbe::open(&probe, &resolved(&docker, None))
        .await
        .err()
        .unwrap();
    assert_eq!(err.kind, ConnectorErrorKind::HostKeyUnknown);
    // The first test never logs in to an unconfirmed key: it only presents it (TOFU).
    let first = AccessTester::test(&probe, &resolved(&docker, None))
        .await
        .err()
        .unwrap();
    assert_eq!(first.kind, ConnectorErrorKind::HostKeyUnknown, "{first:?}");
    let key = first.presented_key.unwrap().to_string();
    let report = AccessTester::test(&probe, &resolved(&docker, Some(key.clone())))
        .await
        .unwrap();
    assert!(report.authenticated, "{report:?}");
    assert!(
        report
            .server_version
            .as_deref()
            .unwrap()
            .contains("4 contenedores"),
        "{report:?}"
    );

    let api = ContainerProbe::open(&probe, &resolved(&docker, Some(key.clone())))
        .await
        .unwrap();
    contract(&api).await;
    api.close().await;
    docker.set_forwarding(false).await;
    let cli = ContainerProbe::open(&probe, &resolved(&docker, Some(key)))
        .await
        .unwrap();
    assert_eq!(
        cli.engine().await.unwrap().transport,
        arka_application::containers::ports::ProbeTransport::Cli
    );
    contract(&cli).await;
    cli.close().await;
    docker.stop().await;
}

#[derive(Default)]
struct Recorder {
    metrics: Mutex<Vec<ContainerMetricsEvent>>,
    connection: Mutex<Vec<ContainerConnectionEvent>>,
    count: AtomicUsize,
}

impl ContainerTelemetry for Recorder {
    fn metrics(&self, event: ContainerMetricsEvent) {
        self.count.fetch_add(1, Ordering::SeqCst);
        self.metrics.lock().unwrap().push(event);
    }

    fn connection(&self, event: ContainerConnectionEvent) {
        self.connection.lock().unwrap().push(event);
    }
}

async fn eventually<F: std::future::Future<Output = bool>>(
    what: &str,
    timeout: Duration,
    mut check: impl FnMut() -> F,
) {
    let deadline = Instant::now() + timeout;
    while !check().await {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn the_monitor_watches_a_real_engine_end_to_end() {
    let docker = DockerLab::start(false).await;
    docker.seed().await;
    let probe = DockerProbe::new();
    // TOFU: the first test presents the key without logging in.
    let key = AccessTester::test(&probe, &resolved(&docker, None))
        .await
        .err()
        .unwrap()
        .presented_key
        .unwrap();

    let lab = lab(Arc::new(NoInspector)).await;
    let secrets = MemorySecretStore::default();
    secrets.insert("arka/docker/password", SSH_PASSWORD);
    let secret = SecretRef::new("arka/docker/password").unwrap();
    let web = register(
        &lab.p,
        "web-01",
        DockerTransport::Ssh {
            port: Port::new(docker.ssh_port).unwrap(),
            user: Username::new(SSH_USER).unwrap(),
            auth: SshAuth::Password(secret),
            host_key: Some(key),
            socket: SocketPath::new(SOCKET).unwrap(),
        },
        vec![],
    )
    .await;
    let telemetry = Arc::new(Recorder::default());
    let monitor = ContainerMonitor::new(
        MonitorDeps {
            servers: lab.p.servers.clone(),
            secrets: Arc::new(secrets),
            probe: Arc::new(DockerProbe::new()),
            observer: lab.commands.clone(),
            telemetry: telemetry.clone(),
            paused: lab.switch.subscribe(),
            history: None,
            clock: Arc::new(arka_application::testing::FixedClock::default()),
        },
        MonitorConfig {
            live: Duration::from_millis(700),
            linger: Duration::from_secs(1),
            tick: Duration::from_millis(100),
            ..MonitorConfig::default()
        },
    );
    let cancel = CancellationToken::new();
    let task = monitor.spawn(cancel.clone());
    // Real time: the observations must not go backwards.
    lab.clock.set(Timestamp::now());

    monitor.set_watch(&[web]);
    let ask = || async {
        lab.clock.set(Timestamp::now());
        lab.p.projections.catch_up().await.unwrap();
        lab.queries.ask(GetContainerMap).await.unwrap()
    };
    eventually("the inventory", Duration::from_secs(60), || async {
        ask().await.containers.len() == 4
    })
    .await;
    eventually("metrics", Duration::from_secs(30), || async {
        telemetry
            .metrics
            .lock()
            .unwrap()
            .iter()
            .any(|m| !m.containers.is_empty())
    })
    .await;
    assert!(
        telemetry
            .connection
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.status == ConnectionStatusDto::Live)
    );
    let map = ask().await;
    assert!(map.servers[0].live);
    let broken = map.containers.iter().find(|c| c.name == "broken").unwrap();
    assert_eq!(broken.status, ContainerStatusDto::Failed);

    // shop-api goes to a group, then `docker compose up` recreates it: it stays there.
    let group = lab
        .commands
        .dispatch(CreateContainerGroup {
            name: "Tienda".into(),
            color: None,
            icon: None,
        })
        .await
        .unwrap();
    lab.commands
        .dispatch(MoveContainerToGroup {
            target: ContainerTargetDto::Container {
                server_id: web.to_string(),
                name: "shop-api".into(),
            },
            group_id: Some(group.to_string()),
        })
        .await
        .unwrap();
    let old = map
        .containers
        .iter()
        .find(|c| c.name == "shop-api")
        .unwrap()
        .id
        .clone();
    docker
        .docker(
            "rm -f shop-api >/dev/null && docker run -d --name shop-api --label com.docker.compose.project=shop \
             --label com.docker.compose.service=api arka/mini:1 sleep 100000",
        )
        .await;
    eventually("recreated", Duration::from_secs(30), || async {
        let map = ask().await;
        map.containers
            .iter()
            .find(|c| c.name == "shop-api")
            .is_some_and(|c| {
                c.id != old && c.group_id.as_deref() == Some(group.to_string().as_str())
            })
    })
    .await;

    // Off: the connection closes and nothing is sampled any more.
    lab.commands
        .dispatch(SetContainerMonitoring {
            server_id: web.to_string(),
            mode: MonitoringModeDto::Off,
        })
        .await
        .unwrap();
    eventually("closed", Duration::from_secs(10), || async {
        monitor.connected().is_empty()
    })
    .await;
    let samples = telemetry.count.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        telemetry.count.load(Ordering::SeqCst),
        samples,
        "no samples with Off"
    );
    let map = ask().await;
    assert!(!map.servers[0].live);
    assert_eq!(map.containers.len(), 4, "the last inventory stays");
    let opened = monitor.connections_opened();

    // On again; then the SSH server goes away: Docker unreachable (network).
    lab.commands
        .dispatch(SetContainerMonitoring {
            server_id: web.to_string(),
            mode: MonitoringModeDto::Always,
        })
        .await
        .unwrap();
    eventually("reconnected", Duration::from_secs(30), || async {
        monitor.connections_opened() > opened && !monitor.connected().is_empty()
    })
    .await;
    let server = lab.p.servers.get(web).await.unwrap().unwrap();
    assert_eq!(server.container_monitoring(), Some(MonitoringMode::Always));
    docker.ssh.stop().await.unwrap();
    eventually("unreachable", Duration::from_secs(60), || async {
        ask().await.servers[0].reachability == ReachabilityDto::Unreachable
    })
    .await;
    cancel.cancel();
    task.await.unwrap();
    assert!(monitor.connected().is_empty());
    docker.stop().await;
}
