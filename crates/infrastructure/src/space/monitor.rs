//! `SpaceMonitor`: measures every server that is not `Offline` every 30 minutes (SDD §10.9)
//! through `CheckSpaceNow`, which takes the slot of the server (never competes with a
//! backup), skips the servers whose watch is off and never connects to an offline one. This
//! computer is measured by the repository monitor of the app (every 60 s, it costs nothing).

use std::sync::Arc;
use std::time::Duration;

use arka_application::AppError;
use arka_application::ports::ServerRepository;
use arka_application::space::ports::SpaceChecker;
use arka_domain::inventory::ServerHealth;
use arka_domain::ops::SpaceSubject;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

/// When the monitor measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpaceMonitorConfig {
    pub every: Duration,
    /// The first pass waits a little after start-up (the health monitor speaks first).
    pub first_after: Duration,
}

impl Default for SpaceMonitorConfig {
    fn default() -> Self {
        Self {
            every: Duration::from_secs(30 * 60),
            first_after: Duration::from_secs(90),
        }
    }
}

/// See the module docs.
pub struct SpaceMonitor {
    servers: Arc<dyn ServerRepository>,
    checker: Arc<dyn SpaceChecker>,
    config: SpaceMonitorConfig,
}

impl SpaceMonitor {
    #[must_use]
    pub fn new(
        servers: Arc<dyn ServerRepository>,
        checker: Arc<dyn SpaceChecker>,
        config: SpaceMonitorConfig,
    ) -> Self {
        Self {
            servers,
            checker,
            config,
        }
    }

    /// One pass: every server that is not `Offline`, one after the other.
    pub async fn check_all(&self, cancel: &CancellationToken) {
        let servers = match self.servers.list().await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, "space: servers not read");
                return;
            }
        };
        for server in servers {
            if cancel.is_cancelled() {
                return;
            }
            if server.health() == ServerHealth::Offline {
                continue;
            }
            let subject = SpaceSubject::Server(server.id());
            match self.checker.check(subject).await {
                Ok(()) => {}
                // Watch off, a backup holds the server, it went offline: next pass.
                Err(
                    e @ (AppError::Validation(_)
                    | AppError::Conflict(_)
                    | AppError::NotFound { .. }),
                ) => {
                    tracing::debug!(server_id = %server.id(), error = %e, "space not measured");
                }
                Err(e) => {
                    tracing::warn!(server_id = %server.id(), error = %e, "space not measured");
                }
            }
        }
    }

    /// Runs until `cancel`.
    pub fn spawn(self: Arc<Self>, cancel: CancellationToken) -> JoinHandle<()> {
        tokio::spawn(async move {
            tokio::select! {
                () = cancel.cancelled() => return,
                () = tokio::time::sleep(self.config.first_after) => {}
            }
            let mut ticker = tokio::time::interval(self.config.every);
            ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    _ = ticker.tick() => self.check_all(&cancel).await,
                }
            }
            tracing::debug!("space monitor stopped");
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Mutex;

    use arka_application::testing::{TestEnv, mysql_access};
    use async_trait::async_trait;

    use super::*;

    #[derive(Default)]
    struct Recorder(Mutex<Vec<SpaceSubject>>);

    #[async_trait]
    impl SpaceChecker for Recorder {
        async fn check(&self, subject: SpaceSubject) -> Result<(), AppError> {
            self.0.lock().unwrap().push(subject);
            Ok(())
        }
    }

    #[tokio::test]
    async fn offline_servers_are_skipped() {
        let env = TestEnv::new();
        let online = env.seed_server("web-01", vec![mysql_access()]);
        let offline = env.seed_server("crm-db", vec![mysql_access()]);
        env.set_server_health(offline.id(), ServerHealth::Offline);
        let recorder = Arc::new(Recorder::default());
        let monitor = SpaceMonitor::new(
            env.servers.clone(),
            recorder.clone(),
            SpaceMonitorConfig::default(),
        );
        monitor.check_all(&CancellationToken::new()).await;
        assert_eq!(
            *recorder.0.lock().unwrap(),
            vec![SpaceSubject::Server(online.id())]
        );
    }
}
