//! [`HealthMonitor`]: probes every server periodically and records health changes through
//! `Server::change_health`, so `ServerHealthChanged` reaches the outbox.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_application::ports::{Clock, HealthProbe, HealthReport, RepoError, ServerRepository};
use arka_domain::inventory::Server;
use arka_domain::shared::ServerId;
use futures::StreamExt;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

/// Called with every report (e.g. to emit `server://health` with the latency).
pub type ReportObserver = Arc<dyn Fn(ServerId, HealthReport) + Send + Sync>;

/// Periodic health probing of the inventory.
pub struct HealthMonitor {
    servers: Arc<dyn ServerRepository>,
    probe: Arc<dyn HealthProbe>,
    clock: Arc<dyn Clock>,
    interval: Duration,
    concurrency: usize,
    last: Mutex<HashMap<ServerId, HealthReport>>,
    observer: Option<ReportObserver>,
}

impl std::fmt::Debug for HealthMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HealthMonitor")
            .field("interval", &self.interval)
            .finish_non_exhaustive()
    }
}

impl HealthMonitor {
    pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(60);

    #[must_use]
    pub fn new(
        servers: Arc<dyn ServerRepository>,
        probe: Arc<dyn HealthProbe>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            servers,
            probe,
            clock,
            interval: Self::DEFAULT_INTERVAL,
            concurrency: 8,
            last: Mutex::new(HashMap::new()),
            observer: None,
        }
    }

    #[must_use]
    pub const fn with_interval(mut self, interval: Duration) -> Self {
        self.interval = interval;
        self
    }

    /// Calls `observer` after every probe (changed or not).
    #[must_use]
    pub fn with_observer(mut self, observer: ReportObserver) -> Self {
        self.observer = Some(observer);
        self
    }

    /// Latest report of every probed server (latency for the schematic).
    #[must_use]
    pub fn last_reports(&self) -> HashMap<ServerId, HealthReport> {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Probes every server once and records the changes. Returns the reports.
    pub async fn check_all(&self) -> Result<Vec<(ServerId, HealthReport)>, RepoError> {
        let servers = self.servers.list().await?;
        let reports: Vec<(ServerId, HealthReport)> = futures::stream::iter(servers)
            .map(|server| async move {
                let id = server.id();
                let report = self.probe.probe(&server).await;
                self.record(server, report).await;
                (id, report)
            })
            .buffer_unordered(self.concurrency)
            .collect()
            .await;
        Ok(reports)
    }

    /// Probes one server now (e.g. after editing it).
    pub async fn check(&self, id: ServerId) -> Result<Option<HealthReport>, RepoError> {
        let Some(server) = self.servers.get(id).await? else {
            return Ok(None);
        };
        let report = self.probe.probe(&server).await;
        self.record(server, report).await;
        Ok(Some(report))
    }

    async fn record(&self, server: Server, report: HealthReport) {
        let id = server.id();
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, report);
        if let Some(observer) = &self.observer {
            observer(id, report);
        }
        if server.health() == report.health {
            return;
        }
        // Re-read on a concurrent edit (optimistic concurrency) and retry once.
        let mut current = server;
        for attempt in 0..2 {
            current.change_health(report.health, self.clock.now());
            match self.servers.save(&mut current).await {
                Ok(()) => {
                    tracing::info!(server_id = %id, health = report.health.as_str(), "server health changed");
                    return;
                }
                Err(RepoError::Conflict { .. }) if attempt == 0 => {
                    match self.servers.get(id).await {
                        Ok(Some(fresh)) if fresh.health() != report.health => current = fresh,
                        Ok(_) => return,
                        Err(e) => {
                            tracing::warn!(server_id = %id, error = %e, "health not recorded");
                            return;
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(server_id = %id, error = %e, "health not recorded");
                    return;
                }
            }
        }
    }

    /// Probes every `interval` (first round right away) until `shutdown`.
    pub async fn run(self: Arc<Self>, shutdown: CancellationToken) {
        let mut ticker = tokio::time::interval(self.interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                _ = ticker.tick() => {}
            }
            let round = self.check_all();
            tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                res = round => {
                    if let Err(e) = res {
                        tracing::warn!(error = %e, "health round failed");
                    }
                }
            }
        }
        tracing::info!("health monitor stopped");
    }

    /// Spawns [`Self::run`].
    pub fn spawn(self: Arc<Self>, shutdown: CancellationToken) -> JoinHandle<()> {
        tokio::spawn(self.run(shutdown))
    }
}
