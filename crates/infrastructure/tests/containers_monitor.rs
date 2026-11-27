//! The container monitor (SDD §10.5) with a fake engine: when it connects (`Off`,
//! `OnDemand`, `Always`, the global pause, who is looking), how it reports a lost
//! connection, and that many servers are watched at once on the multi-thread runtime
//! without slowing anything else down.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use arka_application::AppError;
use arka_application::containers::dto::{
    ConnectionStatusDto, ContainerConnectionEvent, ContainerMetricsEvent,
};
use arka_application::containers::ports::{
    ContainerDetail, ContainerInspector, ContainerObserver, ContainerProbe, ContainerSession,
    CpuReading, EngineInfo, ProbeTransport, RawContainerStats,
};
use arka_application::ports::{
    ConnectorError, ConnectorErrorKind, ResolvedAccess, ServerRepository,
};
use arka_application::testing::{MemoryOutbox, MemorySecretStore, MemoryServerRepository};
use arka_domain::containers::{
    ContainerHealth, ContainerId, ContainerName, ContainerObservation, ContainerState, ImageRef,
    InventorySnapshot, UnreachableKind, UnreachableReason,
};
use arka_domain::inventory::{
    Access, DockerTransport, Host, HostKeyFingerprint, MonitoringMode, Port, SecretRef, Server,
    ServerName, SocketPath, SshAuth, Username,
};
use arka_domain::shared::ServerId;
use arka_infrastructure::containers::{
    ContainerMonitor, ContainerTelemetry, MetricsRecorder, MonitorConfig, MonitorDeps,
};
use async_trait::async_trait;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

const FINGERPRINT: &str = "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s";

fn container(n: u8, name: &str) -> ContainerObservation {
    ContainerObservation {
        id: ContainerId::new(format!("{n:0>64x}")).unwrap(),
        name: ContainerName::new(name).unwrap(),
        image: ImageRef::new("acme/app:1").unwrap(),
        project: None,
        service: None,
        state: ContainerState::Running,
        health: ContainerHealth::None,
        started_at: None,
        restart_count: None,
        ports: vec![],
    }
}

/// A fake engine: counts connections and calls, can fail or be slow.
#[derive(Default)]
struct FakeEngine {
    opened: AtomicUsize,
    open_now: AtomicUsize,
    lists: AtomicUsize,
    stats: AtomicUsize,
    fail_open: AtomicBool,
    fail_list: AtomicBool,
    slow: Mutex<Duration>,
    /// Who opened a session (the server, by its user name).
    servers: Mutex<Vec<String>>,
}

struct FakeSession(Arc<FakeEngine>);

#[async_trait]
impl ContainerSession for FakeSession {
    fn host_key(&self) -> Option<HostKeyFingerprint> {
        HostKeyFingerprint::new(FINGERPRINT).ok()
    }

    async fn engine(&self) -> Result<EngineInfo, ConnectorError> {
        Ok(EngineInfo {
            version: "27.3.1".into(),
            api_version: "1.47".into(),
            cpus: 8,
            memory_bytes: 32 << 30,
            containers: 2,
            transport: ProbeTransport::Api,
        })
    }

    async fn list(&self) -> Result<Vec<ContainerObservation>, ConnectorError> {
        let slow = *self.0.slow.lock().unwrap();
        tokio::time::sleep(slow).await;
        self.0.lists.fetch_add(1, Ordering::SeqCst);
        if self.0.fail_list.load(Ordering::SeqCst) {
            return Err(ConnectorError::new(
                ConnectorErrorKind::Network,
                "connection reset",
            ));
        }
        Ok(vec![container(1, "shop-db"), container(2, "shop-api")])
    }

    async fn stats(&self, _id: &ContainerId) -> Result<RawContainerStats, ConnectorError> {
        let n = self.0.stats.fetch_add(1, Ordering::SeqCst);
        Ok(RawContainerStats {
            read_at: chrono::Utc::now(),
            cpu: CpuReading::Counters {
                total: 1000 * n as u64,
                system: 100_000 * n as u64,
                online_cpus: 8,
            },
            memory_used: 1 << 20,
            memory_limit: Some(1 << 30),
            net_rx: 0,
            net_tx: 0,
            block_read: 0,
            block_write: 0,
        })
    }

    async fn inspect(&self, _id: &ContainerId) -> Result<ContainerDetail, ConnectorError> {
        Ok(ContainerDetail {
            ports: vec![],
            mounts: vec![],
            networks: vec![],
            labels: vec![],
            healthcheck: None,
            restart_count: 0,
            command: None,
            created_at: None,
        })
    }

    async fn close(&self) {
        self.0.open_now.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone, Default)]
struct FakeProbe(Arc<FakeEngine>);

#[async_trait]
impl ContainerProbe for FakeProbe {
    async fn open(
        &self,
        conn: &ResolvedAccess,
    ) -> Result<Arc<dyn ContainerSession>, ConnectorError> {
        self.0.opened.fetch_add(1, Ordering::SeqCst);
        if let Access::Docker {
            transport: DockerTransport::Ssh { user, .. },
            ..
        } = &conn.access
        {
            self.0.servers.lock().unwrap().push(user.to_string());
        }
        if self.0.fail_open.load(Ordering::SeqCst) {
            return Err(ConnectorError::new(ConnectorErrorKind::Auth, "rejected"));
        }
        self.0.open_now.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(FakeSession(self.0.clone())))
    }
}

#[derive(Default)]
struct Observer {
    observed: Mutex<Vec<ServerId>>,
    unreachable: Mutex<Vec<(ServerId, UnreachableKind)>>,
}

#[async_trait]
impl ContainerObserver for Observer {
    async fn observe(
        &self,
        server: ServerId,
        _snapshot: InventorySnapshot,
    ) -> Result<(), AppError> {
        self.observed.lock().unwrap().push(server);
        Ok(())
    }

    async fn unreachable(
        &self,
        server: ServerId,
        reason: UnreachableReason,
    ) -> Result<(), AppError> {
        self.unreachable
            .lock()
            .unwrap()
            .push((server, reason.kind()));
        Ok(())
    }
}

#[derive(Default)]
struct Telemetry {
    metrics: Mutex<Vec<ContainerMetricsEvent>>,
    connection: Mutex<Vec<ContainerConnectionEvent>>,
}

impl ContainerTelemetry for Telemetry {
    fn metrics(&self, event: ContainerMetricsEvent) {
        self.metrics.lock().unwrap().push(event);
    }

    fn connection(&self, event: ContainerConnectionEvent) {
        self.connection.lock().unwrap().push(event);
    }
}

struct Lab {
    servers: Arc<MemoryServerRepository>,
    engine: Arc<FakeEngine>,
    observer: Arc<Observer>,
    telemetry: Arc<Telemetry>,
    paused: watch::Sender<bool>,
    monitor: Arc<ContainerMonitor>,
    cancel: CancellationToken,
}

fn config() -> MonitorConfig {
    MonitorConfig {
        live: Duration::from_millis(100),
        background: Duration::from_millis(400),
        linger: Duration::from_millis(400),
        tick: Duration::from_millis(30),
        backoff_min: Duration::from_millis(50),
        backoff_max: Duration::from_millis(200),
        offline_retry: Duration::from_millis(200),
    }
}

/// Records what the monitor hands to the history (phase 3).
#[derive(Default)]
struct RecordingHistory {
    samples: Mutex<Vec<(ServerId, Vec<String>)>>,
    flushes: AtomicUsize,
}

#[async_trait]
impl MetricsRecorder for RecordingHistory {
    async fn record(
        &self,
        server: ServerId,
        samples: Vec<(
            String,
            arka_application::containers::dto::ContainerMetricsDto,
        )>,
        _at: chrono::DateTime<chrono::Utc>,
    ) {
        self.samples
            .lock()
            .unwrap()
            .push((server, samples.into_iter().map(|(n, _)| n).collect()));
    }

    async fn flush(&self, _server: ServerId, _now: chrono::DateTime<chrono::Utc>) {
        self.flushes.fetch_add(1, Ordering::SeqCst);
    }
}

impl Lab {
    fn start() -> Self {
        Self::start_with(None)
    }

    fn start_with(history: Option<Arc<RecordingHistory>>) -> Self {
        let servers = Arc::new(MemoryServerRepository::new(Arc::new(
            MemoryOutbox::default(),
        )));
        let secrets = MemorySecretStore::default();
        secrets.insert("arka/docker/password", "pw");
        let engine = Arc::new(FakeEngine::default());
        let observer = Arc::new(Observer::default());
        let telemetry = Arc::new(Telemetry::default());
        let (paused, rx) = watch::channel(false);
        let monitor = ContainerMonitor::new(
            MonitorDeps {
                servers: servers.clone(),
                secrets: Arc::new(secrets),
                probe: Arc::new(FakeProbe(engine.clone())),
                observer: observer.clone(),
                telemetry: telemetry.clone(),
                paused: rx,
                history: history.clone().map(|h| h as Arc<dyn MetricsRecorder>),
                clock: Arc::new(arka_application::testing::FixedClock::default()),
            },
            config(),
        );
        let cancel = CancellationToken::new();
        let _task = monitor.spawn(cancel.clone());
        Self {
            servers,
            engine,
            observer,
            telemetry,
            paused,
            monitor,
            cancel,
        }
    }

    async fn server(&self, name: &str, mode: MonitoringMode) -> ServerId {
        let mut server = Server::register(
            ServerId::new(),
            ServerName::new(name).unwrap(),
            Host::parse("10.0.0.12").unwrap(),
            vec![Access::Docker {
                transport: DockerTransport::Ssh {
                    port: Port::SSH,
                    user: Username::new(name).unwrap(),
                    auth: SshAuth::Password(SecretRef::new("arka/docker/password").unwrap()),
                    host_key: Some(HostKeyFingerprint::new(FINGERPRINT).unwrap()),
                    socket: SocketPath::standard(),
                },
                monitoring: mode,
            }],
            vec![],
            chrono::Utc::now(),
        )
        .unwrap();
        self.servers.save(&mut server).await.unwrap();
        server.id()
    }

    async fn set_mode(&self, id: ServerId, mode: MonitoringMode) {
        let mut server = self.servers.get(id).await.unwrap().unwrap();
        server
            .set_container_monitoring(mode, chrono::Utc::now())
            .unwrap();
        self.servers.save(&mut server).await.unwrap();
    }

    fn observations(&self, id: ServerId) -> usize {
        self.observer
            .observed
            .lock()
            .unwrap()
            .iter()
            .filter(|s| **s == id)
            .count()
    }

    fn last_status(&self, id: ServerId) -> Option<ConnectionStatusDto> {
        self.telemetry
            .connection
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|e| e.server_id == id.to_string())
            .map(|e| e.status)
    }
}

async fn eventually(what: &str, timeout: Duration, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn off_never_connects_even_when_watched() {
    let lab = Lab::start();
    let id = lab.server("web-01", MonitoringMode::Off).await;
    lab.monitor.set_watch(&[id]);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(lab.engine.opened.load(Ordering::SeqCst), 0);
    assert_eq!(lab.observations(id), 0);
    // The panel asks for the detail: no connection either.
    let err = lab
        .monitor
        .inspect(id, &ContainerId::new("a".repeat(64)).unwrap())
        .await
        .unwrap_err();
    assert_eq!(err.kind, ConnectorErrorKind::Unsupported);
    assert_eq!(lab.engine.opened.load(Ordering::SeqCst), 0);
    lab.cancel.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn on_demand_connects_while_watched_and_closes_after_the_linger() {
    let lab = Lab::start();
    let id = lab.server("web-01", MonitoringMode::OnDemand).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        lab.engine.opened.load(Ordering::SeqCst),
        0,
        "nobody looking"
    );

    lab.monitor.set_watch(&[id]);
    eventually("live samples", Duration::from_secs(3), || {
        lab.observations(id) >= 3
    })
    .await;
    // While looking, stats too and metrics events (after the second sample).
    eventually("metrics", Duration::from_secs(3), || {
        lab.telemetry
            .metrics
            .lock()
            .unwrap()
            .iter()
            .any(|m| !m.containers.is_empty())
    })
    .await;
    assert_eq!(lab.last_status(id), Some(ConnectionStatusDto::Live));
    assert_eq!(lab.monitor.connected(), vec![id]);
    assert!(!lab.monitor.metrics_history(id).is_empty());

    // Nobody looks: the connection stays for the linger, without samples, then closes.
    lab.monitor.set_watch(&[]);
    eventually("idle", Duration::from_secs(2), || {
        lab.last_status(id) == Some(ConnectionStatusDto::Idle)
    })
    .await;
    let during = lab.observations(id);
    assert_eq!(
        lab.engine.open_now.load(Ordering::SeqCst),
        1,
        "still open while lingering"
    );
    eventually("closed", Duration::from_secs(3), || {
        lab.engine.open_now.load(Ordering::SeqCst) == 0
    })
    .await;
    assert!(lab.monitor.connected().is_empty());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        lab.observations(id) <= during + 1,
        "no samples after leaving"
    );
    assert_eq!(
        lab.engine.opened.load(Ordering::SeqCst),
        1,
        "one connection, reused"
    );
    lab.cancel.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn always_checks_in_the_background_without_stats() {
    let lab = Lab::start();
    let id = lab.server("web-01", MonitoringMode::Always).await;
    eventually("background inventory", Duration::from_secs(3), || {
        lab.observations(id) >= 2
    })
    .await;
    assert_eq!(
        lab.engine.stats.load(Ordering::SeqCst),
        0,
        "no stats in the background"
    );
    let event = lab
        .telemetry
        .connection
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|e| e.status == ConnectionStatusDto::Live)
        .cloned()
        .unwrap();
    assert_eq!(event.interval_ms, Some(400));
    assert_eq!(event.engine.unwrap().cpus, 8);
    // Watching switches to the live cadence at once.
    lab.monitor.set_watch(&[id]);
    eventually("stats once watched", Duration::from_secs(2), || {
        lab.engine.stats.load(Ordering::SeqCst) > 0
    })
    .await;
    // Off closes everything.
    lab.set_mode(id, MonitoringMode::Off).await;
    eventually("closed by off", Duration::from_secs(2), || {
        lab.engine.open_now.load(Ordering::SeqCst) == 0
    })
    .await;
    eventually("status off", Duration::from_secs(2), || {
        lab.last_status(id) == Some(ConnectionStatusDto::Off)
    })
    .await;
    lab.cancel.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_global_pause_closes_every_connection() {
    let lab = Lab::start();
    let a = lab.server("web-01", MonitoringMode::Always).await;
    let b = lab.server("web-02", MonitoringMode::OnDemand).await;
    lab.monitor.set_watch(&[b]);
    eventually("both connected", Duration::from_secs(3), || {
        lab.engine.open_now.load(Ordering::SeqCst) == 2
    })
    .await;
    lab.paused.send_replace(true);
    eventually("all closed", Duration::from_secs(2), || {
        lab.engine.open_now.load(Ordering::SeqCst) == 0
    })
    .await;
    let opened = lab.engine.opened.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        lab.engine.opened.load(Ordering::SeqCst),
        opened,
        "nothing reconnects while paused"
    );
    assert_eq!(lab.last_status(a), Some(ConnectionStatusDto::Off));
    // The configuration of each server is untouched.
    assert_eq!(
        lab.servers
            .get(a)
            .await
            .unwrap()
            .unwrap()
            .container_monitoring(),
        Some(MonitoringMode::Always)
    );
    lab.paused.send_replace(false);
    eventually("back", Duration::from_secs(3), || {
        lab.engine.open_now.load(Ordering::SeqCst) == 2
    })
    .await;
    lab.cancel.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_connection_is_reported_and_retried_with_backoff() {
    let lab = Lab::start();
    let id = lab.server("web-01", MonitoringMode::OnDemand).await;
    lab.engine.fail_open.store(true, Ordering::SeqCst);
    lab.monitor.set_watch(&[id]);
    eventually("unreachable", Duration::from_secs(2), || {
        !lab.observer.unreachable.lock().unwrap().is_empty()
    })
    .await;
    assert_eq!(
        lab.observer.unreachable.lock().unwrap()[0],
        (id, UnreachableKind::Credentials)
    );
    assert_eq!(lab.last_status(id), Some(ConnectionStatusDto::Unreachable));
    // It retries (backoff), and recovers.
    eventually("retries", Duration::from_secs(2), || {
        lab.engine.opened.load(Ordering::SeqCst) >= 3
    })
    .await;
    lab.engine.fail_open.store(false, Ordering::SeqCst);
    eventually("recovered", Duration::from_secs(2), || {
        lab.observations(id) >= 1
    })
    .await;
    // The connection drops in the middle: closed, reported as network, reconnected.
    lab.engine.fail_list.store(true, Ordering::SeqCst);
    eventually("network", Duration::from_secs(2), || {
        lab.observer
            .unreachable
            .lock()
            .unwrap()
            .iter()
            .any(|(_, k)| *k == UnreachableKind::Network)
    })
    .await;
    lab.engine.fail_list.store(false, Ordering::SeqCst);
    let before = lab.engine.opened.load(Ordering::SeqCst);
    eventually("reconnected", Duration::from_secs(2), || {
        lab.engine.opened.load(Ordering::SeqCst) > before
    })
    .await;
    lab.cancel.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_servers_are_watched_in_parallel_without_blocking_other_work() {
    let lab = Lab::start();
    // Each list takes 250 ms: in sequence, 8 servers would need 2 s per round.
    *lab.engine.slow.lock().unwrap() = Duration::from_millis(250);
    let mut ids = Vec::new();
    for i in 0..8 {
        ids.push(
            lab.server(&format!("web-{i:02}"), MonitoringMode::OnDemand)
                .await,
        );
    }
    lab.monitor.set_watch(&ids);
    let started = Instant::now();
    // Meanwhile, other work of the runtime (a copy) keeps its pace.
    let work = tokio::spawn(async {
        let t = Instant::now();
        let mut lag = Duration::ZERO;
        for _ in 0..20 {
            let tick = Instant::now();
            tokio::time::sleep(Duration::from_millis(20)).await;
            lag = lag.max(tick.elapsed().saturating_sub(Duration::from_millis(20)));
        }
        (t.elapsed(), lag)
    });
    eventually("every server sampled twice", Duration::from_secs(3), || {
        ids.iter().all(|id| lab.observations(*id) >= 2)
    })
    .await;
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "in parallel: {:?}",
        started.elapsed()
    );
    assert_eq!(
        lab.monitor.connected().len(),
        8,
        "one connection per server"
    );
    let (elapsed, lag) = work.await.unwrap();
    assert!(
        lag < Duration::from_millis(150),
        "the runtime was blocked: lag {lag:?} in {elapsed:?}"
    );
    let opened: std::collections::HashSet<_> =
        lab.engine.servers.lock().unwrap().iter().cloned().collect();
    assert_eq!(opened.len(), 8);
    lab.cancel.cancel();
}

// --- Phase 3: the aggregated history and the actions ---------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn always_feeds_the_history_in_the_background_and_on_demand_only_while_watched() {
    let history = Arc::new(RecordingHistory::default());
    let lab = Lab::start_with(Some(history.clone()));
    let always = lab.server("always-01", MonitoringMode::Always).await;
    let demand = lab.server("demand-01", MonitoringMode::OnDemand).await;
    let of = |id: ServerId| {
        history
            .samples
            .lock()
            .unwrap()
            .iter()
            .filter(|(s, names)| *s == id && !names.is_empty())
            .count()
    };
    // `Always` samples stats in the background (the second sample has rates).
    eventually("background history", Duration::from_secs(4), || {
        of(always) >= 1
    })
    .await;
    assert_eq!(of(demand), 0, "nobody looks at an OnDemand server");
    assert!(
        lab.telemetry
            .metrics
            .lock()
            .unwrap()
            .iter()
            .all(|m| m.server_id != always.to_string()),
        "no live telemetry without someone looking"
    );
    lab.monitor.set_watch(&[demand]);
    eventually("history while watched", Duration::from_secs(3), || {
        of(demand) >= 1
    })
    .await;
    let names = history.samples.lock().unwrap().last().unwrap().1.clone();
    assert!(names.contains(&"shop-db".to_owned()), "by container name");
    lab.monitor.set_watch(&[]);
    lab.set_mode(always, MonitoringMode::Off).await;
    eventually(
        "flushed when the connection closes",
        Duration::from_secs(3),
        || history.flushes.load(Ordering::SeqCst) >= 1,
    )
    .await;
    lab.cancel.cancel();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sampling_goes_on_while_actions_run_on_the_same_runtime() {
    use arka_application::containers::commands::RunContainerAction;
    use arka_application::containers::dto::ContainerActionDto;
    use arka_application::containers::testing::{ContainersEnv, container_id};

    let history = Arc::new(RecordingHistory::default());
    let lab = Lab::start_with(Some(history.clone()));
    let id = lab.server("web-01", MonitoringMode::OnDemand).await;
    lab.monitor.set_watch(&[id]);
    let env = Arc::new(ContainersEnv::new());
    let target = env.seed_inventory("web-02", &[("shop-db", None)]);
    let before = lab.observations(id);
    // 16 confirmed actions at once while the monitor samples.
    let actions: Vec<_> = (0..16)
        .map(|i| {
            let env = env.clone();
            tokio::spawn(async move {
                env.commands()
                    .dispatch(RunContainerAction {
                        server_id: target.to_string(),
                        container_id: container_id(1).to_string(),
                        action: if i % 2 == 0 {
                            ContainerActionDto::Restart
                        } else {
                            ContainerActionDto::Start
                        },
                        confirmation: Some("shop-db".into()),
                    })
                    .await
            })
        })
        .collect();
    for a in actions {
        a.await.unwrap().unwrap();
    }
    assert_eq!(env.actuator.calls.lock().unwrap().len(), 16);
    assert_eq!(env.slots.acquired().len(), 16, "each action took the slot");
    eventually("the monitor kept sampling", Duration::from_secs(3), || {
        lab.observations(id) >= before + 2 && !history.samples.lock().unwrap().is_empty()
    })
    .await;
    lab.cancel.cancel();
}
