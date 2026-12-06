//! `ContainerMonitor` (SDD §10.5): watches the Docker engines of the servers, apart from the
//! backup engine (its own SSH connection per server, no shared semaphores: closing it never
//! touches a run in progress).
//!
//! **When is there a connection?** [`cadence`] decides it from the mode of each server, the
//! global pause and who is looking (`set_watch`):
//!
//! | Mode | Nobody looking | Someone looking |
//! |---|---|---|
//! | `Off` / paused | none | none |
//! | `OnDemand` | none (closed 30 s after the last look) | samples every 2 s |
//! | `Always` | inventory and stats every 60 s (history) | samples every 2 s |
//!
//! One task per connected server (they run in parallel on the multi-thread runtime). A
//! sample lists the containers (→ `ObserveContainers`: the aggregate decides the events)
//! and takes the stats of the running ones (≤ 8 at once): while someone looks it emits
//! `containers://metrics`; always it feeds the aggregated history ([`MetricsRecorder`],
//! phase 3), so `OnDemand` servers only have history while someone looks. A failure marks Docker unreachable (with its reason) and
//! retries with backoff (2 s → 60 s; once a minute while the server is offline).

use arka_time::Timestamp;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use arka_application::containers::dto::{
    ConnectionStatusDto, ContainerConnectionEvent, ContainerMetricsEvent, EngineSummaryDto,
    MetricsSeriesDto, UnreachableKindDto,
};
use arka_application::containers::ports::{
    ContainerDetail, ContainerInspector, ContainerObserver, ContainerProbe, ContainerSession,
    ProbeTransport,
};
use arka_application::dto::timestamp;
use arka_application::ports::{
    ConnectorError, ConnectorErrorKind, SecretError, SecretStore, ServerRepository,
};
use arka_application::resolve_access;
use arka_domain::containers::{ContainerId, InventorySnapshot, UnreachableKind, UnreachableReason};
use arka_domain::inventory::{AccessKind, MonitoringMode, Server, ServerHealth};
use arka_domain::shared::ServerId;
use async_trait::async_trait;
use futures::StreamExt;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::history::MetricsRecorder;
use super::metrics::MetricsWindow;
use super::probe::unreachable_reason;

/// Where the telemetry goes (the UI).
pub trait ContainerTelemetry: Send + Sync {
    fn metrics(&self, event: ContainerMetricsEvent);
    fn connection(&self, event: ContainerConnectionEvent);
}

/// Discards the telemetry (headless runs).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoTelemetry;

impl ContainerTelemetry for NoTelemetry {
    fn metrics(&self, _event: ContainerMetricsEvent) {}
    fn connection(&self, _event: ContainerConnectionEvent) {}
}

/// Intervals of the monitor (the defaults of SDD §10.5; tests shorten them).
#[derive(Debug, Clone, Copy)]
pub struct MonitorConfig {
    /// Someone looking: 2 s.
    pub live: Duration,
    /// `Always`, nobody looking: 60 s.
    pub background: Duration,
    /// `OnDemand`: the connection closes this long after the last look (30 s).
    pub linger: Duration,
    /// How often the supervisor re-reads the servers (mode changes).
    pub tick: Duration,
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    /// Retry interval while the server is offline (60 s).
    pub offline_retry: Duration,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            live: Duration::from_secs(2),
            background: Duration::from_secs(60),
            linger: Duration::from_secs(30),
            tick: Duration::from_secs(1),
            backoff_min: Duration::from_secs(2),
            backoff_max: Duration::from_secs(60),
            offline_retry: Duration::from_secs(60),
        }
    }
}

/// What a server needs from the monitor right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cadence {
    /// No connection.
    None,
    /// Connected, samples (inventory + stats) every `live`.
    Live,
    /// Connected, inventory every `background` (`Always`).
    Background,
    /// `OnDemand` just left: the connection stays open, without samples, until `linger`.
    Linger,
}

/// The cadence of a server (pure).
#[must_use]
pub fn cadence(
    mode: MonitoringMode,
    paused: bool,
    watched: bool,
    since_last_look: Option<Duration>,
    linger: Duration,
) -> Cadence {
    if paused || mode == MonitoringMode::Off {
        return Cadence::None;
    }
    if watched {
        return Cadence::Live;
    }
    match mode {
        MonitoringMode::Always => Cadence::Background,
        _ if since_last_look.is_some_and(|d| d < linger) => Cadence::Linger,
        _ => Cadence::None,
    }
}

#[derive(Default)]
struct State {
    watched: HashSet<ServerId>,
    last_look: HashMap<ServerId, Instant>,
    desired: HashMap<ServerId, Cadence>,
    workers: HashMap<ServerId, (CancellationToken, JoinHandle<()>)>,
    sessions: HashMap<ServerId, Arc<dyn ContainerSession>>,
    metrics: HashMap<ServerId, MetricsWindow>,
    last_status: HashMap<ServerId, ConnectionStatusDto>,
}

/// The dependencies of the monitor.
pub struct MonitorDeps {
    pub servers: Arc<dyn ServerRepository>,
    pub secrets: Arc<dyn SecretStore>,
    pub probe: Arc<dyn ContainerProbe>,
    pub observer: Arc<dyn ContainerObserver>,
    pub telemetry: Arc<dyn ContainerTelemetry>,
    /// The global pause (`SqliteMonitoringSwitch::subscribe`).
    pub paused: watch::Receiver<bool>,
    /// The aggregated history (phase 3); `None` keeps nothing.
    pub history: Option<Arc<dyn MetricsRecorder>>,
    /// The time of the history points.
    pub clock: Arc<dyn arka_application::ports::Clock>,
}

/// See the module docs.
pub struct ContainerMonitor {
    deps: MonitorDeps,
    config: MonitorConfig,
    state: Mutex<State>,
    /// `set_watch` wakes the supervisor.
    wake: Notify,
    /// Bumped when the cadence of some server changes: its worker reacts at once.
    generation: watch::Sender<u64>,
    opened: AtomicUsize,
}

impl std::fmt::Debug for ContainerMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContainerMonitor")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

fn lock(m: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ContainerMonitor {
    #[must_use]
    pub fn new(deps: MonitorDeps, config: MonitorConfig) -> Arc<Self> {
        Arc::new(Self {
            deps,
            config,
            state: Mutex::default(),
            wake: Notify::new(),
            generation: watch::Sender::new(0),
            opened: AtomicUsize::new(0),
        })
    }

    /// The servers the UI is looking at (the Containers tab visible or a panel open). An
    /// empty list when the tab or the window hides. Not a domain command.
    pub fn set_watch(&self, servers: &[ServerId]) {
        let now = Instant::now();
        {
            let mut state = lock(&self.state);
            let next: HashSet<_> = servers.iter().copied().collect();
            for gone in state.watched.difference(&next).copied().collect::<Vec<_>>() {
                state.last_look.insert(gone, now);
            }
            state.watched = next;
        }
        self.wake.notify_one();
    }

    /// Connections opened so far (tests and diagnostics).
    #[must_use]
    pub fn connections_opened(&self) -> usize {
        self.opened.load(Ordering::SeqCst)
    }

    /// Servers with an open connection right now.
    #[must_use]
    pub fn connected(&self) -> Vec<ServerId> {
        let mut out: Vec<_> = lock(&self.state).sessions.keys().copied().collect();
        out.sort();
        out
    }

    /// The last 10 minutes of the containers of a server (side panel).
    #[must_use]
    pub fn metrics_history(&self, server: ServerId) -> Vec<MetricsSeriesDto> {
        lock(&self.state)
            .metrics
            .get(&server)
            .map(MetricsWindow::series)
            .unwrap_or_default()
    }

    /// Starts the supervisor. It stops (closing every connection) when `cancel` fires.
    pub fn spawn(self: &Arc<Self>, cancel: CancellationToken) -> JoinHandle<()> {
        let me = Arc::clone(self);
        tokio::spawn(async move { me.supervise(cancel).await })
    }

    fn paused(&self) -> bool {
        *self.deps.paused.borrow()
    }

    async fn supervise(self: Arc<Self>, cancel: CancellationToken) {
        let mut paused = self.deps.paused.clone();
        loop {
            if let Err(e) = self.reconcile(&cancel).await {
                tracing::warn!(error = %e, "container monitor: cannot read the servers");
            }
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                () = async {
                    if paused.changed().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                } => {}
                () = self.wake.notified() => {}
                () = tokio::time::sleep(self.config.tick) => {}
            }
        }
        // Stop every worker and close every connection.
        let workers: Vec<_> = lock(&self.state).workers.drain().map(|(_, w)| w).collect();
        for (token, handle) in workers {
            token.cancel();
            let _ = handle.await;
        }
        let sessions: Vec<_> = lock(&self.state).sessions.drain().map(|(_, s)| s).collect();
        for s in sessions {
            s.close().await;
        }
    }

    /// Computes the cadence of every server and starts or stops their workers.
    async fn reconcile(self: &Arc<Self>, cancel: &CancellationToken) -> Result<(), String> {
        let servers = self.deps.servers.list().await.map_err(|e| e.to_string())?;
        let paused = self.paused();
        let now = Instant::now();
        let mut to_start = Vec::new();
        let mut to_stop = Vec::new();
        {
            let mut state = lock(&self.state);
            let mut desired = HashMap::new();
            for server in &servers {
                let Some(mode) = server.container_monitoring() else {
                    continue;
                };
                let since = state.last_look.get(&server.id()).map(|t| now - *t);
                let c = cadence(
                    mode,
                    paused,
                    state.watched.contains(&server.id()),
                    since,
                    self.config.linger,
                );
                if c != Cadence::None {
                    desired.insert(server.id(), c);
                }
            }
            for id in state.workers.keys() {
                if !desired.contains_key(id) {
                    to_stop.push(*id);
                }
            }
            for id in desired.keys() {
                let running = state
                    .workers
                    .get(id)
                    .is_some_and(|(_, handle)| !handle.is_finished());
                if !running {
                    to_start.push(*id);
                }
            }
            if state.desired != desired {
                self.generation.send_modify(|g| *g = g.wrapping_add(1));
            }
            state.desired = desired;
            // Servers that left the monitoring: tell the UI.
            let known: Vec<_> = state.last_status.keys().copied().collect();
            for id in known {
                if !state.desired.contains_key(&id) && !state.workers.contains_key(&id) {
                    let off = servers
                        .iter()
                        .find(|s| s.id() == id)
                        .and_then(Server::container_monitoring)
                        .is_none_or(|m| m == MonitoringMode::Off)
                        || paused;
                    let status = if off {
                        ConnectionStatusDto::Off
                    } else {
                        ConnectionStatusDto::Idle
                    };
                    if state.last_status.get(&id) != Some(&status) {
                        state.last_status.insert(id, status);
                        drop(state);
                        self.deps.telemetry.connection(ContainerConnectionEvent {
                            server_id: id.to_string(),
                            status,
                            reason: None,
                            interval_ms: None,
                            engine: None,
                        });
                        state = lock(&self.state);
                    }
                }
            }
        }
        for id in to_stop {
            let worker = lock(&self.state).workers.remove(&id);
            if let Some((token, handle)) = worker {
                token.cancel();
                let _ = handle.await;
            }
        }
        for id in to_start {
            let token = cancel.child_token();
            let me = Arc::clone(self);
            let t = token.clone();
            let handle = tokio::spawn(async move { me.work(id, t).await });
            lock(&self.state).workers.insert(id, (token, handle));
        }
        Ok(())
    }

    fn desired(&self, server: ServerId) -> Cadence {
        lock(&self.state)
            .desired
            .get(&server)
            .copied()
            .unwrap_or(Cadence::None)
    }

    fn emit_status(
        &self,
        server: ServerId,
        status: ConnectionStatusDto,
        reason: Option<UnreachableKind>,
        cadence: Cadence,
        engine: Option<EngineSummaryDto>,
    ) {
        let interval = match cadence {
            Cadence::Live => Some(self.config.live),
            Cadence::Background => Some(self.config.background),
            _ => None,
        };
        lock(&self.state).last_status.insert(server, status);
        self.deps.telemetry.connection(ContainerConnectionEvent {
            server_id: server.to_string(),
            status,
            reason: reason.map(UnreachableKindDto::from),
            interval_ms: interval.and_then(|d| u32::try_from(d.as_millis()).ok()),
            engine,
        });
    }

    /// Opens the connection of a server (its effective Docker access, with its secrets).
    async fn open(&self, server: &Server) -> Result<Arc<dyn ContainerSession>, ConnectorError> {
        let access = server.effective_access(AccessKind::Docker).ok_or_else(|| {
            ConnectorError::new(
                ConnectorErrorKind::NotFound,
                "the server has no Docker access",
            )
        })?;
        let conn = resolve_access(
            &*self.deps.secrets,
            server.id(),
            server.host(),
            &access,
            arka_engines::docker::CONNECT_TIMEOUT,
        )
        .await
        .map_err(|e| match e {
            SecretError::NotFound(r) => ConnectorError::new(
                ConnectorErrorKind::Auth,
                format!("the secret {r} is not in the keychain"),
            ),
            SecretError::Unavailable(m) => ConnectorError::new(ConnectorErrorKind::Internal, m),
        })?;
        self.opened.fetch_add(1, Ordering::SeqCst);
        self.deps.probe.open(&conn).await
    }

    async fn close_session(&self, server: ServerId) {
        let session = lock(&self.state).sessions.remove(&server);
        if let Some(s) = session {
            s.close().await;
        }
    }

    /// One sample: the inventory, and the stats while someone looks.
    async fn sample(
        &self,
        server: ServerId,
        session: &Arc<dyn ContainerSession>,
        cadence: Cadence,
        engine_version: &str,
    ) -> Result<(), ConnectorError> {
        let containers = session.list().await?;
        let running: Vec<ContainerId> = containers
            .iter()
            .filter(|c| c.state.is_running())
            .map(|c| c.id.clone())
            .collect();
        let names: HashMap<ContainerId, String> = containers
            .iter()
            .map(|c| (c.id.clone(), c.name.to_string()))
            .collect();
        // In the background (`Always`) the stats only feed the history.
        let with_stats = cadence == Cadence::Live
            || (cadence == Cadence::Background && self.deps.history.is_some());
        if let Err(e) = self
            .deps
            .observer
            .observe(
                server,
                InventorySnapshot {
                    engine_version: engine_version.to_owned(),
                    containers,
                },
            )
            .await
        {
            tracing::warn!(server_id = %server, error = %e, "container inventory not saved");
        }
        if !with_stats {
            return Ok(());
        }
        let results: Vec<_> = futures::stream::iter(running.iter().cloned())
            .map(|id| {
                let session = Arc::clone(session);
                async move {
                    let stats = session.stats(&id).await;
                    (id, stats)
                }
            })
            .buffer_unordered(arka_engines::docker::MAX_CHANNELS)
            .collect()
            .await;
        let now = Timestamp::now();
        let mut metrics = Vec::new();
        {
            let mut state = lock(&self.state);
            let window = state.metrics.entry(server).or_default();
            window.retain(&running);
            for (id, stats) in results {
                match stats {
                    Ok(s) => metrics.extend(window.record(&id, s, now)),
                    Err(e) => {
                        tracing::debug!(server_id = %server, container = id.short(), error = %e, "stats failed");
                    }
                }
            }
        }
        metrics.sort_by(|a, b| a.id.cmp(&b.id));
        if let Some(history) = &self.deps.history {
            let samples = metrics
                .iter()
                .filter_map(|m| {
                    let id = ContainerId::new(&m.id).ok()?;
                    Some((names.get(&id)?.clone(), m.clone()))
                })
                .collect();
            history.record(server, samples, self.deps.clock.now()).await;
        }
        if cadence == Cadence::Live {
            self.deps.telemetry.metrics(ContainerMetricsEvent {
                server_id: server.to_string(),
                sampled_at: timestamp(now),
                containers: metrics,
            });
        }
        Ok(())
    }

    /// The task of one server: connects, samples at its cadence and closes when it is no
    /// longer needed.
    async fn work(self: Arc<Self>, server_id: ServerId, cancel: CancellationToken) {
        let mut changes = self.generation.subscribe();
        let mut backoff = self.config.backoff_min;
        let mut engine: Option<EngineSummaryDto> = None;
        loop {
            let cadence = self.desired(server_id);
            if cancel.is_cancelled() || cadence == Cadence::None {
                break;
            }
            let session = lock(&self.state).sessions.get(&server_id).cloned();
            let session = match session {
                Some(s) => s,
                None => {
                    self.emit_status(
                        server_id,
                        ConnectionStatusDto::Connecting,
                        None,
                        cadence,
                        None,
                    );
                    let server = match self.deps.servers.get(server_id).await {
                        Ok(Some(s)) => s,
                        _ => break,
                    };
                    let opened = match self.open(&server).await {
                        Ok(session) => match session.engine().await {
                            Ok(info) => Ok((session, info)),
                            Err(e) => {
                                session.close().await;
                                Err(e)
                            }
                        },
                        Err(e) => Err(e),
                    };
                    match opened {
                        Ok((session, info)) => {
                            backoff = self.config.backoff_min;
                            engine = Some(EngineSummaryDto {
                                version: info.version.clone(),
                                cpus: info.cpus,
                                memory_bytes: info.memory_bytes,
                                via_cli: info.transport == ProbeTransport::Cli,
                            });
                            lock(&self.state)
                                .sessions
                                .insert(server_id, Arc::clone(&session));
                            session
                        }
                        Err(e) => {
                            let reason = unreachable_reason(&e);
                            tracing::info!(server_id = %server_id, error = %e, "docker unreachable");
                            self.report_unreachable(server_id, reason.clone()).await;
                            self.emit_status(
                                server_id,
                                ConnectionStatusDto::Unreachable,
                                Some(reason.kind()),
                                cadence,
                                None,
                            );
                            let wait = if server.health() == ServerHealth::Offline {
                                self.config.offline_retry
                            } else {
                                backoff
                            };
                            backoff = (backoff * 2).min(self.config.backoff_max);
                            if Self::pause(&cancel, &mut changes, wait).await {
                                break;
                            }
                            continue;
                        }
                    }
                }
            };
            let interval = match cadence {
                Cadence::Live => {
                    self.emit_status(
                        server_id,
                        ConnectionStatusDto::Live,
                        None,
                        cadence,
                        engine.clone(),
                    );
                    Some(self.config.live)
                }
                Cadence::Background => {
                    self.emit_status(
                        server_id,
                        ConnectionStatusDto::Live,
                        None,
                        cadence,
                        engine.clone(),
                    );
                    Some(self.config.background)
                }
                Cadence::Linger => {
                    self.emit_status(
                        server_id,
                        ConnectionStatusDto::Idle,
                        None,
                        cadence,
                        engine.clone(),
                    );
                    None
                }
                Cadence::None => break,
            };
            if interval.is_some() {
                let version = engine
                    .as_ref()
                    .map(|e| e.version.clone())
                    .unwrap_or_default();
                let sampled = self.sample(server_id, &session, cadence, &version).await;
                if let Err(e) = sampled {
                    let reason = unreachable_reason(&e);
                    tracing::info!(server_id = %server_id, error = %e, "docker sample failed");
                    self.close_session(server_id).await;
                    self.report_unreachable(server_id, reason.clone()).await;
                    self.emit_status(
                        server_id,
                        ConnectionStatusDto::Unreachable,
                        Some(reason.kind()),
                        cadence,
                        None,
                    );
                    let wait = backoff;
                    backoff = (backoff * 2).min(self.config.backoff_max);
                    if Self::pause(&cancel, &mut changes, wait).await {
                        break;
                    }
                    continue;
                }
            }
            // Wait for the next sample, or for a change of what is looked at.
            let wait = interval.unwrap_or(self.config.tick);
            if Self::pause(&cancel, &mut changes, wait).await {
                break;
            }
        }
        self.close_session(server_id).await;
        lock(&self.state).metrics.remove(&server_id);
        if let Some(history) = &self.deps.history {
            history.flush(server_id, self.deps.clock.now()).await;
        }
        let off = self.paused()
            || match self.deps.servers.get(server_id).await {
                Ok(Some(s)) => s
                    .container_monitoring()
                    .is_none_or(|m| m == MonitoringMode::Off),
                _ => true,
            };
        self.emit_status(
            server_id,
            if off {
                ConnectionStatusDto::Off
            } else {
                ConnectionStatusDto::Idle
            },
            None,
            Cadence::None,
            None,
        );
    }

    /// Waits `wait` (or until something changes). Returns `true` when cancelled.
    async fn pause(
        cancel: &CancellationToken,
        changes: &mut watch::Receiver<u64>,
        wait: Duration,
    ) -> bool {
        tokio::select! {
            biased;
            () = cancel.cancelled() => true,
            changed = changes.changed() => changed.is_err(),
            () = tokio::time::sleep(wait) => false,
        }
    }

    async fn report_unreachable(&self, server: ServerId, reason: UnreachableReason) {
        if let Err(e) = self.deps.observer.unreachable(server, reason).await {
            tracing::warn!(server_id = %server, error = %e, "docker unreachable not recorded");
        }
    }
}

/// The side panel: reuses the open connection, or opens a short one.
#[async_trait]
impl ContainerInspector for ContainerMonitor {
    async fn inspect(
        &self,
        server: ServerId,
        id: &ContainerId,
    ) -> Result<ContainerDetail, ConnectorError> {
        if self.paused() {
            return Err(ConnectorError::new(
                ConnectorErrorKind::Unsupported,
                "container monitoring is paused",
            ));
        }
        let open = lock(&self.state).sessions.get(&server).cloned();
        if let Some(session) = open {
            return session.inspect(id).await;
        }
        let server = self
            .deps
            .servers
            .get(server)
            .await
            .map_err(|e| ConnectorError::new(ConnectorErrorKind::Internal, e.to_string()))?
            .ok_or_else(|| ConnectorError::new(ConnectorErrorKind::NotFound, "server"))?;
        if server
            .container_monitoring()
            .is_none_or(|m| m == MonitoringMode::Off)
        {
            return Err(ConnectorError::new(
                ConnectorErrorKind::Unsupported,
                "container monitoring is off",
            ));
        }
        let session = self.open(&server).await?;
        let detail = session.inspect(id).await;
        session.close().await;
        detail
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cadence_follows_the_table_of_the_sdd() {
        use Cadence as C;
        use MonitoringMode as M;
        let linger = Duration::from_secs(30);
        let recent = Some(Duration::from_secs(5));
        let old = Some(Duration::from_secs(31));
        for watched in [false, true] {
            assert_eq!(cadence(M::Off, false, watched, recent, linger), C::None);
            for mode in M::ALL {
                assert_eq!(
                    cadence(mode, true, watched, recent, linger),
                    C::None,
                    "paused"
                );
            }
        }
        assert_eq!(cadence(M::OnDemand, false, true, None, linger), C::Live);
        assert_eq!(cadence(M::OnDemand, false, false, None, linger), C::None);
        assert_eq!(
            cadence(M::OnDemand, false, false, recent, linger),
            C::Linger
        );
        assert_eq!(cadence(M::OnDemand, false, false, old, linger), C::None);
        assert_eq!(
            cadence(M::Always, false, false, None, linger),
            C::Background
        );
        assert_eq!(cadence(M::Always, false, true, None, linger), C::Live);
    }
}
