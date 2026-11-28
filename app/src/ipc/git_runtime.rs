//! Composition of the SourceControl context (SDD §6.14): SQLite storage, the executors of
//! commands (SSH exec and this computer), the readers of both modes and the operator. The
//! safety backup goes through the command bus (`RunPlanNow`), which is plugged in once it
//! exists. Called by `wiring.rs`.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use arka_application::AppError;
use arka_application::bus::CommandBus;
use arka_application::ports::{BackupLauncher, ConnectorRegistry, ServerSlots};
use arka_application::source_control::{RepoLocks, SourceControlContext};
use arka_domain::shared::{PlanId, RunId};
use arka_infrastructure::persistence::Persistence;
use arka_infrastructure::source_control::{
    SqliteCapabilityStore, SqliteGitRepositoryRepository, default_commands, default_engines,
};
use arka_infrastructure::system::TokioSleeper;
use async_trait::async_trait;

use arka_application::ports::{Clock, SecretStore};

/// `RunPlanNow` through the command bus, once it is built.
#[derive(Default)]
pub struct DeferredLauncher(OnceLock<Arc<CommandBus>>);

#[async_trait]
impl BackupLauncher for DeferredLauncher {
    async fn launch(&self, plan: PlanId) -> Result<RunId, AppError> {
        match self.0.get() {
            Some(bus) => bus.launch(plan).await,
            None => Err(AppError::Unavailable("the command bus is not ready".into())),
        }
    }
}

/// What the buses need, before the command bus exists.
pub struct GitParts {
    pub ctx: SourceControlContext,
    launcher: Arc<DeferredLauncher>,
}

impl GitParts {
    /// Plugs the command bus in (the safety backups).
    pub fn bind(&self, bus: Arc<CommandBus>) {
        let _ = self.launcher.0.set(bus);
    }
}

/// Everything of the SourceControl context over the database of `p`. `cache_root` keeps
/// the mirrors of `.git` of the read-only mode.
pub fn prepare(
    p: &Persistence,
    connectors: Arc<ConnectorRegistry>,
    secrets: Arc<dyn SecretStore>,
    slots: Arc<dyn ServerSlots>,
    clock: Arc<dyn Clock>,
    cache_root: &Path,
) -> GitParts {
    let launcher = Arc::new(DeferredLauncher::default());
    let commands = default_commands();
    let ctx = SourceControlContext {
        servers: p.servers.clone(),
        plans: p.plans.clone(),
        runs: p.runs.clone(),
        versions: p.versions.clone(),
        repositories: Arc::new(SqliteGitRepositoryRepository::new(p.db.clone())),
        capabilities: Arc::new(SqliteCapabilityStore::new(p.db.clone())),
        engines: default_engines(&commands, connectors, cache_root),
        commands,
        secrets,
        slots,
        launcher: launcher.clone(),
        sleeper: Arc::new(TokioSleeper),
        clock,
        locks: Arc::new(RepoLocks::default()),
    };
    GitParts { ctx, launcher }
}

/// After a successful `TestAccess` of an SSH access (or this computer), probes in the
/// background whether it runs `git` (an unconfirmed host key only skips the probe).
pub fn probe_after_test(
    backend: Arc<crate::wiring::Backend>,
    server_id: String,
    access: arka_application::dto::AccessKindDto,
) {
    use arka_application::dto::AccessKindDto;
    use arka_application::source_control::commands::ProbeExecCapability;
    if !matches!(access, AccessKindDto::Sftp | AccessKindDto::Local) {
        return;
    }
    tokio::spawn(async move {
        match backend
            .dispatch(ProbeExecCapability { server_id, access })
            .await
        {
            Ok(_) => backend.git_changed(),
            Err(e) => tracing::debug!(error = %e, "exec capability not probed"),
        }
    });
}
