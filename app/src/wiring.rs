//! Composition root (AGENTS.md §4.1): the only place where concrete adapters are created and
//! connected. [`Backend`] is independent of Tauri, so it runs headless in the tests.
//!
//! Start-up order:
//! 1. `arka.db` → [`Persistence`] (repositories, readers, projectors, transaction scope).
//! 2. Settings → [`LocalStorage`] (staging + *Este Mac* destination); OS secret store, clock, sleeper, power guard, system
//!    info.
//! 3. Connector registry, zip archiver and progress registry.
//! 4. Executor (limits from the settings).
//! 5. [`AppContext`] → command and query buses.
//! 6. [`BackupPipeline`] → `executor.bind` → `executor.recover_interrupted`.
//! 7. UI bridge subscribed to the [`EventBus`], then the [`OutboxRelay`].
//! 8. [`Scheduler`] with a [`FileFireLog`] (same calendar as the read models).
//! 9. [`HealthMonitor`] (latency → read model + `server://health`).
//! 10. Progress sampler (100 ms → `run://progress`).
//! 11. Repository monitor (`repository://status`, the space of *Este Mac*) and the space
//!     monitor of the servers.
//! 12. Run log rotation (older than 90 days: at start-up and daily).
//! 13. System entries in the activity log.
//!
//! Shutdown ([`Backend::shutdown`]): cancel the shared token (scheduler, health, sampler,
//! monitors) → `executor.shutdown(grace)` → last relay pass and stop it → `db.close()`.

use arka_time::Timestamp;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_application::bus::{Command, CommandBus, Query, QueryBus, TransactionScope};
use arka_application::commands::{self, RunPlanNow, UpdateSettings};
use arka_application::dto::{
    ActivityCategory, ActivityLevel, LineState, MacModel, ReadModelInvalidatedEvent,
};
use arka_application::execution::{
    BackoffPolicy, BackupPipeline, MemoryProgressRegistry, PipelineDeps, RestoreContext,
    RestoreDeps, RestorePipeline, RestoreProgress,
};
use arka_application::ports::{
    Clock, DestinationStore, ProgressRegistry, RepoError, RestoreExecutor, SecretError,
    SecretStore, Settings, SettingsRepository, SystemInfo, VersionRepository,
};
use arka_application::queries::{self, ListPlans};
use arka_application::{AppContext, AppError, ConflictKind};
use arka_domain::inventory::SecretRef;
use arka_domain::shared::VersionId;
use arka_infrastructure::compression::ZipArchiver;
use arka_infrastructure::connectors::{
    CompositeHealthProbe, ZipArchiveReader, limited_registry, limited_restore_registry,
};
use arka_infrastructure::events::{EventBus, OutboxRelay};
use arka_infrastructure::execution::{
    ExecutorDeps, FileRunLog, PROGRESS_INTERVAL, RUN_LOG_ROTATION_EVERY, TokioRunExecutor,
    ZipVersionAdopter, spawn_progress_sampler,
};
use arka_infrastructure::persistence::{Database, Persistence, SqliteActivityLog};
use arka_infrastructure::repository::{
    LocalStaging, LocalStorage, StoreConfig, VolumeDestination, default_repository_root,
    default_staging_root, home_dir,
};
use arka_infrastructure::scheduling::{
    FileFireLog, HealthMonitor, RunDispatcher, Scheduler, SystemCalendar,
};
use arka_infrastructure::secrets::{CachingSecretStore, MemorySecretStore, OsSecretStore};
#[cfg(target_os = "macos")]
use arka_infrastructure::secrets::{KEYCHAIN_SERVICE, KeyringVault, VaultSecretStore};
use arka_infrastructure::system::{HostPowerGuard, HostSystemInfo, SystemClock, TokioSleeper};
use arka_infrastructure::version_index::{SqliteIndexReader, SqliteIndexWriter, index_host};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::events::{
    BridgeTargets, UiEmitter, UiEvent, health_observer, spawn_domain_bridge,
    spawn_repository_monitor, spawn_restore_progress_sampler,
};

/// Environment variable that moves every file of the app into one folder (development and
/// tests): `arka.db`, the fire log, `logs/` (run logs included), `ArkaBackups/` and `staging/`.
pub const DATA_DIR_ENV: &str = "ARKA_DATA_DIR";

/// Environment variable that chooses the secret store: `memory` (development and tests: nothing
/// reaches the OS store and secrets are lost on exit) or `keychain` (the default: the macOS
/// keychain or the Windows Credential Manager).
pub const SECRETS_ENV: &str = "ARKA_SECRETS";

/// Where the app keeps its own files and where the repository and the staging live until the
/// settings choose others (SDD §13, §17):
///
/// | | macOS | Windows |
/// |---|---|---|
/// | data (`arka.db`, scheduler) | `~/Library/Application Support/Arka` | `%APPDATA%\Arka` |
/// | logs | `~/Library/Logs/Arka` | `%LOCALAPPDATA%\Arka\logs` |
/// | staging | `~/Library/Caches/Arka/staging` | `%LOCALAPPDATA%\Arka\staging` |
/// | repository | `~/ArkaBackups` | `%USERPROFILE%\ArkaBackups` |
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub logs_dir: PathBuf,
    /// Default repository root (`~/ArkaBackups`).
    pub repository_root: PathBuf,
    /// Default parent of `staging/<run>` (`~/Library/Caches/Arka/staging`).
    pub staging_root: PathBuf,
    /// Secrets in memory instead of the OS store ([`SECRETS_ENV`]` = memory`).
    pub memory_secrets: bool,
}

impl AppPaths {
    /// The locations of SDD §13/§17 for this platform, or everything under [`DATA_DIR_ENV`]
    /// when set.
    #[must_use]
    pub fn standard() -> Self {
        let data_dir = std::env::var_os(DATA_DIR_ENV)
            .filter(|d| !d.is_empty())
            .map(PathBuf::from);
        let memory_secrets =
            std::env::var(SECRETS_ENV).is_ok_and(|v| v.eq_ignore_ascii_case("memory"));
        let paths = data_dir.map_or_else(Self::home, |dir| Self::in_dir(&dir));
        Self {
            memory_secrets,
            ..paths
        }
    }

    /// The per-user folders of this platform (see the table above).
    #[must_use]
    pub fn home() -> Self {
        let home = home_dir();
        // `dirs`: `~/Library/Application Support` / `%APPDATA%` (roaming) / `~/.local/share`.
        let data = dirs::data_dir().unwrap_or_else(|| home.join(".local").join("share"));
        Self {
            data_dir: data.join("Arka"),
            logs_dir: standard_logs_dir(&home),
            repository_root: default_repository_root(),
            staging_root: default_staging_root(),
            memory_secrets: false,
        }
    }

    /// Everything inside `dir` ([`DATA_DIR_ENV`]).
    #[must_use]
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            data_dir: dir.to_path_buf(),
            logs_dir: dir.join("logs"),
            repository_root: dir.join("ArkaBackups"),
            staging_root: dir.join("staging"),
            memory_secrets: false,
        }
    }
}

/// `~/Library/Logs/Arka` on macOS (Console.app shows it), `%LOCALAPPDATA%\Arka\logs` on
/// Windows (logs must not roam), `~/.cache/Arka/logs` elsewhere.
fn standard_logs_dir(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library").join("Logs").join("Arka")
    } else {
        dirs::data_local_dir()
            .or_else(dirs::cache_dir)
            .unwrap_or_else(|| home.join(".cache"))
            .join("Arka")
            .join("logs")
    }
}

/// Everything [`Backend::start`] needs from the outside world.
#[derive(Clone)]
pub struct BackendConfig {
    /// `arka.db` (created with its folder if missing).
    pub database: PathBuf,
    /// Repository root until the user chooses one in the settings.
    pub repository_root: PathBuf,
    /// Parent of `staging/<run>` while the settings keep the default staging.
    pub staging_root: PathBuf,
    /// Last fire of every plan (misfires across restarts).
    pub fire_log: PathBuf,
    /// Folder of the run logs (`<run_id>.log`).
    pub run_logs_dir: PathBuf,
    /// The OS secret store in the app; `MemorySecretStore` in the tests.
    pub secrets: Arc<dyn SecretStore>,
    /// Facts about this computer (`None`: detected at start-up).
    pub system: Option<Arc<dyn SystemInfo>>,
    /// `None`: the system clock. Tests inject one to drive the scheduler.
    pub clock: Option<Arc<dyn Clock>>,
    /// Receives the UI events.
    pub emitter: Arc<dyn UiEmitter>,
    pub health_interval: Duration,
    pub repository_status_interval: Duration,
    /// How long `shutdown` waits for runs to clean up.
    pub shutdown_grace: Duration,
    /// Intervals of the container monitor (SDD §10.5; tests shorten them).
    pub container_monitor: arka_infrastructure::containers::MonitorConfig,
    /// System notifications (the Tauri plugin in the app; `None` headless: only
    /// `app://notification` reaches the UI).
    pub notifications: Option<Arc<dyn crate::ops_runtime::SystemNotifications>>,
    /// When the space of the servers is measured (SDD §10.9; tests shorten it).
    pub space_monitor: arka_infrastructure::space::SpaceMonitorConfig,
    /// The volumes of this computer (`None`: polled from the OS; tests inject a
    /// `StaticVolumeWatcher` to plug and unplug pen drives).
    pub volumes: Option<Arc<dyn arka_application::storage::ports::VolumeWatcher>>,
    /// When the snapshots of the destinations are written (SDD §16.2; tests shorten it).
    pub snapshots: crate::snapshot_runtime::SnapshotTiming,
    /// `arka-restore` of this system, copied next to `RECOVERY.md` in the deduplicated
    /// repositories of the volume destinations (SDD §16.4; `None`: not bundled).
    pub restore_tool: Option<PathBuf>,
}

/// Overrides where `arka-restore` is (development, tests).
pub const RESTORE_TOOL_ENV: &str = "ARKA_RESTORE_BIN";

/// `arka-restore` bundled with the app: next to the executable (where Tauri puts its
/// `externalBin` sidecars: `Contents/MacOS/` in macOS, the install folder in Windows and
/// Linux), or [`RESTORE_TOOL_ENV`].
#[must_use]
pub fn locate_restore_tool() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(RESTORE_TOOL_ENV) {
        return Some(PathBuf::from(path)).filter(|p| p.is_file());
    }
    let exe = std::env::current_exe().ok()?;
    let tool = exe
        .parent()?
        .join(format!("arka-restore{}", std::env::consts::EXE_SUFFIX));
    tool.is_file().then_some(tool)
}

/// The OS secret store of this platform.
///
/// macOS: every secret in one keychain item (one permission sheet). The rest of the
/// platforms keep one item per secret: they do not ask per item.
fn os_secret_store() -> Arc<dyn SecretStore> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(VaultSecretStore::new(
            Arc::new(KeyringVault::new(KEYCHAIN_SERVICE)),
            Arc::new(OsSecretStore::new()),
        ))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(OsSecretStore::new())
    }
}

impl BackendConfig {
    /// The app on this computer: the folders of [`AppPaths`] and the OS secret store (or the
    /// memory store with [`SECRETS_ENV`]` = memory`).
    #[must_use]
    pub fn standard(paths: &AppPaths, emitter: Arc<dyn UiEmitter>) -> Self {
        let secrets: Arc<dyn SecretStore> = if paths.memory_secrets {
            tracing::warn!("secrets are kept in memory ({SECRETS_ENV}=memory)");
            Arc::new(MemorySecretStore::new())
        } else {
            // Each secret is read from the OS at most once per session, and on macOS all of
            // them live in one keychain item: the system asks for permission once.
            Arc::new(CachingSecretStore::new(os_secret_store()))
        };
        Self {
            database: paths.data_dir.join("arka.db"),
            repository_root: paths.repository_root.clone(),
            staging_root: paths.staging_root.clone(),
            fire_log: paths.data_dir.join("scheduler.state"),
            run_logs_dir: paths.logs_dir.join("runs"),
            secrets,
            system: None,
            clock: None,
            emitter,
            health_interval: HealthMonitor::DEFAULT_INTERVAL,
            repository_status_interval: Duration::from_secs(60),
            shutdown_grace: Duration::from_secs(10),
            container_monitor: arka_infrastructure::containers::MonitorConfig::default(),
            notifications: None,
            space_monitor: arka_infrastructure::space::SpaceMonitorConfig::default(),
            volumes: None,
            snapshots: crate::snapshot_runtime::SnapshotTiming::default(),
            restore_tool: locate_restore_tool(),
        }
    }

    /// Everything inside `dir` (tests, previews).
    #[must_use]
    pub fn in_dir(dir: &Path, secrets: Arc<dyn SecretStore>, emitter: Arc<dyn UiEmitter>) -> Self {
        Self {
            database: dir.join("arka.db"),
            repository_root: dir.join("ArkaBackups"),
            staging_root: dir.join("staging"),
            fire_log: dir.join("scheduler.state"),
            run_logs_dir: dir.join("runs"),
            secrets,
            system: Some(Arc::new(HostSystemInfo::new(
                "Mac de pruebas",
                MacModel::Other,
            ))),
            clock: None,
            emitter,
            health_interval: HealthMonitor::DEFAULT_INTERVAL,
            repository_status_interval: Duration::from_secs(60),
            shutdown_grace: Duration::from_secs(5),
            container_monitor: arka_infrastructure::containers::MonitorConfig::default(),
            notifications: None,
            space_monitor: arka_infrastructure::space::SpaceMonitorConfig::default(),
            volumes: Some(Arc::new(
                arka_infrastructure::destinations::StaticVolumeWatcher::new(),
            )),
            snapshots: crate::snapshot_runtime::SnapshotTiming::default(),
            restore_tool: None,
        }
    }
}

/// Why the backend could not start.
#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("database: {0}")]
    Database(#[from] RepoError),
    #[error(transparent)]
    App(#[from] AppError),
}

/// Store configuration from the settings: the chosen staging, or the configured default.
fn store_config(settings: &Settings, default_staging: &Path) -> StoreConfig {
    let config = StoreConfig::from_settings(settings);
    if settings.staging_dir.is_some() {
        config
    } else {
        config.with_staging(default_staging)
    }
}

/// System entries of the activity log (not domain events).
struct ActivityLog(Arc<SqliteActivityLog>);

impl ActivityLog {
    async fn record(&self, level: ActivityLevel, key: &'static str, message: String) {
        if let Err(e) = self
            .0
            .record(
                Timestamp::now(),
                ActivityCategory::System,
                level,
                key,
                message,
            )
            .await
        {
            tracing::warn!(key, error = %e, "activity entry not recorded");
        }
    }
}

/// Counts of the plans for the menu bar (`ListPlans`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlansSummary {
    pub total: usize,
    pub copying: usize,
    pub errors: usize,
    pub warnings: usize,
}

/// Runtime facts for Ajustes → Diagnóstico.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendDiagnostics {
    pub database_path: PathBuf,
    pub run_logs_dir: PathBuf,
    pub scheduler_running: bool,
    pub repository_mounted: bool,
    pub keychain_available: bool,
    /// Domain events not relayed yet (at most 1000 are counted).
    pub pending_outbox: u64,
    pub active_runs: u64,
    pub uptime_s: u64,
}

/// The running backend: buses, runtime components and their tasks.
pub struct Backend {
    commands: Arc<CommandBus>,
    queries: Arc<QueryBus>,
    persistence: Persistence,
    events: EventBus,
    executor: TokioRunExecutor,
    storage: Arc<LocalStorage>,
    destination: Arc<VolumeDestination>,
    scheduler: Arc<Scheduler>,
    health: Arc<HealthMonitor>,
    progress: Arc<MemoryProgressRegistry>,
    restore_progress: Arc<RestoreProgress>,
    /// The data explorer (SDD §14.13): its temporary databases go at shutdown.
    explorer: crate::ipc::explorer_runtime::ExplorerParts,
    /// The file explorer (SDD §14.12): its transfers are cancelled at shutdown.
    files: crate::ipc::files_runtime::FilesParts,
    relay: OutboxRelay,
    staging_root: PathBuf,
    run_logs_dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
    emitter: Arc<dyn UiEmitter>,
    started: std::time::Instant,
    shutdown_grace: Duration,
    /// Scheduler, health monitor, sampler and monitors.
    cancel: CancellationToken,
    /// The outbox relay and the UI bridge: they stop last.
    relay_cancel: CancellationToken,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    relay_tasks: Mutex<Vec<JoinHandle<()>>>,
    stopped: AtomicBool,
    /// The Containers context (ADR-010): the monitor and its telemetry.
    containers: crate::ipc::containers_runtime::ContainersRuntime,
    /// The open terminals (SDD §14.11): closed at shutdown.
    terminals: Arc<arka_application::terminal::TerminalSessions>,
    /// The operations context (SDD §10.8).
    ops: crate::ops_runtime::OpsRuntime,
    /// Arka in the background (SDD §14.15): the pause and the first-close hint.
    background: Arc<arka_infrastructure::persistence::SqliteBackgroundStore>,
    /// Restore drills (SDD §10.11): cancelled and cleaned at shutdown.
    drill: crate::drill_runtime::DrillParts,
}

impl std::fmt::Debug for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Backend")
            .field("database", &self.persistence.db.path())
            .finish_non_exhaustive()
    }
}

impl Backend {
    /// Starts every component in the documented order. Must run inside a tokio runtime.
    #[allow(clippy::too_many_lines)]
    pub async fn start(config: BackendConfig) -> Result<Self, BackendError> {
        // Scheduler, health monitor, sampler, monitors and the volume watcher stop with it.
        let cancel = CancellationToken::new();
        // 1. Persistence. The read models and the scheduler share the calendar.
        let db = Database::open(&config.database).await?;
        let clock: Arc<dyn Clock> = config
            .clock
            .clone()
            .unwrap_or_else(|| Arc::new(SystemClock));
        // The current system zone on every call (a laptop that changes zone follows it).
        let calendar = Arc::new(SystemCalendar);
        let p = Persistence::new(
            db.clone(),
            config.repository_root.clone(),
            calendar.clone(),
            clock.clone(),
        );

        // 2. Repository, secrets and system adapters.
        let settings = p.settings.get().await?;
        let storage = Arc::new(LocalStorage::new(store_config(
            &settings,
            &config.staging_root,
        )));
        let staging = Arc::new(LocalStaging::new(storage.clone()));
        let destination = Arc::new(VolumeDestination::new(storage.clone()));
        if let Err(e) = storage.ensure_root().await {
            tracing::warn!(error = %e, "repository root not ready");
        }
        let secrets = config.secrets.clone();
        let system: Arc<dyn SystemInfo> = match config.system.clone() {
            Some(system) => system,
            None => Arc::new(HostSystemInfo::detect_async().await),
        };
        let power = Arc::new(HostPowerGuard::new());

        // 3. Bandwidth limits (SDD §10.17), connectors, archiver and live progress.
        let governor: Arc<dyn arka_application::ports::BandwidthGovernor> =
            Arc::new(arka_infrastructure::bandwidth::TokenBucketGovernor::new(
                clock.clone(),
                Arc::new(arka_infrastructure::bandwidth::TokioMonotonic::new()),
                arka_infrastructure::bandwidth::system_local_time(),
            ));
        let bandwidth_settings: Arc<
            dyn arka_application::bandwidth::ports::BandwidthSettingsStore,
        > = Arc::new(arka_infrastructure::bandwidth::SqliteBandwidthSettings::new(db.clone()));
        let connectors = Arc::new(limited_registry(Some(governor.clone())));
        let archiver = Arc::new(ZipArchiver::new());
        // The live sampler sleeps on these until there is work (no idle 10 Hz timer).
        let progress_wake = Arc::new(Notify::new());
        let progress = Arc::new(
            MemoryProgressRegistry::new(clock.clone()).with_activity_notifier({
                let wake = progress_wake.clone();
                move || wake.notify_one()
            }),
        );

        // 4. Executor (bound to the pipeline below: the handlers need it first).
        let executor = TokioRunExecutor::from_settings(
            ExecutorDeps {
                runs: p.runs.clone(),
                staging: staging.clone(),
                destination: destination.clone(),
                clock: clock.clone(),
            },
            &*p.settings,
        )
        .await?;

        // The destinations (ADR-011): volumes, the store of each one and the synchronizer.
        let storage_parts = crate::storage_runtime::prepare(
            &p,
            crate::storage_runtime::StorageInputs {
                this_mac: destination.clone(),
                staging: staging.clone(),
                secrets: secrets.clone(),
                clock: clock.clone(),
                calendar: calendar.clone(),
                connectors: connectors.clone(),
                emitter: config.emitter.clone(),
                volumes: config.volumes.clone(),
                dedup_owner: arka_application::storage::objects::LockOwner {
                    install_id: install_id(&config.database).await,
                    host: system.host_name(),
                },
                dedup_cache_root: config.staging_root.with_file_name("dedup"),
                governor: governor.clone(),
                restore_tool: config.restore_tool.clone(),
            },
            &cancel,
        )
        .await;
        // Reads a version from whichever destination holds it.
        let read_store: Arc<dyn arka_application::ports::DestinationStore> =
            storage_parts.read_store.clone();
        // The deduplicated repositories (ADR-013), built with the destinations.
        let dedup: Arc<dyn arka_application::storage::dedup::DedupRepositories> =
            storage_parts.dedup.clone();

        // 5. Context and buses.
        let ctx = AppContext {
            servers: p.servers.clone(),
            destinations: p.destinations.clone(),
            server_groups: p.server_groups.clone(),
            plans: p.plans.clone(),
            runs: p.runs.clone(),
            versions: p.versions.clone(),
            settings: p.settings.clone(),
            outbox: p.outbox.clone(),
            images: p.images.clone(),
            restores: p.restores.clone(),
            schematic: p.schematic.clone(),
            catalog: p.catalog.clone(),
            activity: p.activity.clone(),
            connectors: connectors.clone(),
            staging: staging.clone(),
            destination: read_store.clone(),
            secrets: secrets.clone(),
            clock: clock.clone(),
            system,
            executor: Arc::new(executor.clone()),
            run_logs: Arc::new(FileRunLog::new(&config.run_logs_dir)),
            calendar: calendar.clone(),
            image_normalizer: Arc::new(arka_infrastructure::images::PngImageNormalizer),
        };
        // The space watch (SDD §10.9): its measures take the slots of the executor.
        let mut space = crate::space_runtime::prepare(
            &p,
            secrets.clone(),
            destination.clone(),
            Arc::new(executor.clone()),
            clock.clone(),
        );
        space.ctx.storage = Some(arka_application::space::SpaceDestinations {
            destinations: p.destinations.clone(),
            stores: storage_parts.registry.clone(),
            versions: p.versions.clone(),
            repositories: dedup.clone(),
        });
        space.measurer = Arc::new(arka_application::space::SpaceMeasurer::new(
            space.ctx.clone(),
        ));
        let restore_ctx = RestoreContext {
            space: Some(space.measurer.clone()),
            executor: Arc::new(executor.clone()),
            registry: Arc::new(limited_restore_registry(Some(governor.clone()))),
            archives: Arc::new(ZipArchiveReader::new()),
            reader: p.restore_history.clone(),
            // The index of each version (SDD §12.3), extracted to a private cache of the app
            // when the destination cannot keep the sidecar (`#150`).
            index: Arc::new(
                SqliteIndexReader::new(read_store.clone())
                    .with_fallback_dir(config.staging_root.with_file_name("index")),
            ),
        };
        // One reader for both formats of a version (ADR-013 §7).
        let version_reader: Arc<dyn arka_application::ports::VersionReader> =
            Arc::new(arka_infrastructure::dedup::FormatVersionReader::new(
                restore_ctx.archives.clone(),
                dedup.clone(),
                storage_parts.ctx.destinations.clone(),
                storage_parts.registry.clone(),
            ));
        let scope: Arc<dyn TransactionScope> = p.scope.clone();
        // The daily operations (SDD §10.12–§10.14): their store and e-mail first (an alert channel).
        let daily_early = crate::daily_runtime::early(&p, secrets.clone(), ctx.system.clone());
        // The operations context (SDD §10.8): notifications, verification, rebuild, config XML.
        let ops = crate::ops_runtime::prepare(
            &p,
            crate::ops_runtime::OpsInputs {
                destination: destination.clone(),
                stores: storage_parts.registry.clone(),
                secrets: secrets.clone(),
                system: ctx.system.clone(),
                clock: clock.clone(),
                emitter: config.emitter.clone(),
                notifications: config.notifications.clone(),
                scope: scope.clone(),
                email: Some(daily_early.channel.clone()),
                daily: daily_early.store.clone(),
                dedup: dedup.clone(),
                keys: storage_parts.ctx.keys.clone(),
            },
        );
        // The data explorer of a dump (SDD §14.13): sandbox, workspace and conversions.
        let explorer =
            crate::ipc::explorer_runtime::prepare(crate::ipc::explorer_runtime::ExplorerInputs {
                storage: storage.clone(),
                versions: p.versions.clone(),
                destination: read_store.clone(),
                staging: staging.clone(),
                archives: restore_ctx.archives.clone(),
            })
            .await;
        // The Containers context (ADR-010): its repositories, read models and the pause.
        let containers = crate::ipc::containers_runtime::prepare(
            &p,
            crate::ipc::containers_runtime::ContainersInputs {
                clock: clock.clone(),
                secrets: secrets.clone(),
                slots: Arc::new(executor.clone()),
                connectors: connectors.clone(),
            },
        )
        .await?;
        // The terminal (SDD §14.11): PTYs over SSH and on this computer.
        let terminal = crate::ipc::terminal::context(&p, secrets.clone(), clock.clone());
        // Git on the servers (SDD §6.14): its operations take the slots of the executor.
        let git = crate::ipc::git_runtime::prepare(
            &p,
            connectors.clone(),
            secrets.clone(),
            Arc::new(executor.clone()),
            clock.clone(),
            &config.staging_root.with_file_name("git"),
        );
        // The server file explorer (SDD §14.12): RemoteFs and the transfer queue.
        let files = crate::ipc::files_runtime::prepare(
            &p,
            crate::ipc::files_runtime::FilesInputs {
                secrets: secrets.clone(),
                clock: clock.clone(),
                power: power.clone(),
                destination: read_store.clone(),
                archives: restore_ctx.archives.clone(),
                index: restore_ctx.index.clone(),
                governor: governor.clone(),
            },
        );
        // Bandwidth limits (SDD §10.17): the stored ones go to the governor now.
        let bandwidth = arka_application::bandwidth::BandwidthContext {
            governor: governor.clone(),
            settings: bandwidth_settings.clone(),
            destinations: storage_parts.ctx.destinations.clone(),
            activity: p.activity_log.clone(),
        };
        if let Err(e) = arka_application::bandwidth::load_limits(
            &*governor,
            &*bandwidth_settings,
            &*p.servers,
            &*storage_parts.ctx.destinations,
        )
        .await
        {
            tracing::warn!(error = %e, "bandwidth limits not loaded");
        }
        // Arka in the background (SDD §14.15): the pause of the scheduled copies.
        let background_store =
            Arc::new(arka_infrastructure::persistence::SqliteBackgroundStore::new(db.clone()));
        // Interface preferences (SDD §14.3 "Disposición personal"): the schematic layout.
        let ui_prefs = arka_application::ui_prefs::UiPrefsContext {
            store: Arc::new(
                arka_infrastructure::persistence::SqliteUiPreferencesStore::new(db.clone()),
            ),
        };
        let background = arka_application::background::BackgroundContext {
            pause: background_store.clone(),
            alerts: ops.ctx.alert_reader.clone(),
            activity: p.activity_log.clone(),
        };
        // The daily operations (SDD §10.12–§10.14): scripts, conditions, report, calendar, SSH import.
        let daily = crate::daily_runtime::context(
            &p,
            &daily_early,
            secrets.clone(),
            crate::daily_runtime::DailyInputs {
                notifier: ops.notifier.clone(),
                webhook: ops.ctx.webhook.clone(),
                pause: background_store.clone(),
            },
        );
        // Restore drills (SDD §10.11): one at a time, in the quiet hours.
        let drill = crate::drill_runtime::prepare(
            &p,
            crate::drill_runtime::DrillInputs {
                destination: read_store.clone(),
                staging: staging.clone(),
                archives: restore_ctx.archives.clone(),
                index: restore_ctx.index.clone(),
                converters: explorer.ctx.converters.clone(),
                restorers: restore_ctx.registry.clone(),
                secrets: secrets.clone(),
                slots: Arc::new(executor.clone()),
                clock: clock.clone(),
                storage: Some(storage_parts.ctx.clone()),
                emitter: config.emitter.clone(),
                reader: Some(version_reader.clone()),
            },
        );
        let command_bus = Arc::new(arka_application::drill::register_commands(
            arka_application::storage::register_locked_overrides(
                arka_application::storage::register_catalog_overrides(
                    arka_application::storage::register_commands(
                        arka_application::daily::register_commands(
                            arka_application::background::register_commands(
                                arka_application::space::register_commands(
                                    arka_application::files::register_commands(
                                        arka_application::source_control::register_commands(
                                            arka_application::terminal::register_commands(
                                                arka_application::ops::register_commands(
                                                    arka_application::containers::register_commands(
                                                        commands::register_explorer(
                                                            commands::register_restore(
                                                                commands::register_all(
                                                                    arka_application::ui_prefs::register_commands(
                                                                        arka_application::bandwidth::register_commands(
                                                                            CommandBus::builder(scope),
                                                                            &ctx,
                                                                            &bandwidth,
                                                                        ),
                                                                        &ctx,
                                                                        &ui_prefs,
                                                                    ),
                                                                    &ctx,
                                                                ),
                                                                &ctx,
                                                                &restore_ctx,
                                                            ),
                                                            &ctx,
                                                            &restore_ctx,
                                                            &explorer.ctx,
                                                        ),
                                                        &containers.ctx,
                                                    ),
                                                    &ctx,
                                                    &ops.ctx,
                                                ),
                                                &terminal,
                                            ),
                                            &git.ctx,
                                        ),
                                        &files.ctx,
                                    ),
                                    &space.ctx,
                                ),
                                &ctx,
                                &background,
                            ),
                            &ctx,
                            &daily,
                        ),
                        &storage_parts.ctx,
                        p.settings.clone(),
                    ),
                    &ctx,
                    &ops.ctx,
                    &storage_parts.ctx,
                ),
                &ctx,
                &restore_ctx,
                &explorer.ctx,
                &storage_parts.ctx,
            ),
            &ctx,
            &drill.ctx,
        )
        .build());
        // Charts (SDD §9.3): `GetPlanStats` and `GetStorageGrowth`.
        let stats = arka_application::stats::StatsContext {
            reader: Arc::new(arka_infrastructure::stats::SqliteStatsReader::new(
                db.clone(),
            )),
            space: space.ctx.reader.clone(),
            clock: clock.clone(),
        };
        let query_bus = Arc::new(arka_application::drill::register_queries(
            arka_application::stats::register_queries(
            arka_application::storage::register_recovery_queries(
                arka_application::storage::register_query_overrides(
                    arka_application::storage::register_queries(
                        arka_application::daily::register_queries(
                            arka_application::background::register_queries(
                                arka_application::space::register_queries(
                                    arka_application::files::register_queries(
                                        arka_application::source_control::register_queries(
                                            arka_application::terminal::register_queries(
                                                arka_application::ops::register_queries(
                                                    arka_application::containers::register_queries(
                                                        queries::register_explorer(
                                                            queries::register_restore(
                                                                queries::register_all(
                                                                    arka_application::ui_prefs::register_queries(
                                                                        arka_application::bandwidth::register_queries(
                                                                            QueryBus::builder(),
                                                                            &ctx,
                                                                            &bandwidth,
                                                                        ),
                                                                        &ui_prefs,
                                                                    ),
                                                                    &ctx,
                                                                ),
                                                                &ctx,
                                                                &restore_ctx,
                                                            ),
                                                            &ctx,
                                                            &restore_ctx,
                                                            &explorer.ctx,
                                                        ),
                                                        &containers.ctx,
                                                    ),
                                                    &ctx,
                                                    &ops.ctx,
                                                ),
                                                &terminal,
                                            ),
                                            &git.ctx,
                                        ),
                                        &files.ctx,
                                    ),
                                    &space.ctx,
                                ),
                                &ctx,
                                &background,
                            ),
                            &ctx,
                            &daily,
                        ),
                        &storage_parts.ctx,
                    ),
                    &ctx,
                    &storage_parts.ctx,
                ),
                &storage_parts.ctx,
                Arc::new(arka_infrastructure::destinations::FsRepositoryFinder),
                Arc::new(arka_infrastructure::storage::JsonCatalogSnapshot),
            ),
                &stats,
            ),
            &ctx,
            &drill.ctx,
        )
        .build());

        git.bind(command_bus.clone());

        // 6. Pipelines, then the runs and restores a previous process left unfinished.
        let restore_wake = Arc::new(Notify::new());
        let restore_progress =
            Arc::new(RestoreProgress::new(clock.clone()).with_activity_notifier({
                let wake = restore_wake.clone();
                move || wake.notify_one()
            }));
        let restore_pipeline = Arc::new(RestorePipeline::new(RestoreDeps {
            space: Some(space.measurer.clone()),
            restores: p.restores.clone(),
            versions: p.versions.clone(),
            servers: p.servers.clone(),
            runs: p.runs.clone(),
            secrets: secrets.clone(),
            registry: restore_ctx.registry.clone(),
            archives: restore_ctx.archives.clone(),
            archiver: archiver.clone(),
            destination: read_store.clone(),
            staging: staging.clone(),
            clock: clock.clone(),
            sleeper: Arc::new(TokioSleeper),
            slots: Arc::new(executor.clone()),
            launcher: command_bus.clone(),
            run_executor: Arc::new(executor.clone()),
            progress: restore_progress.clone(),
            power: power.clone(),
            reader: Some(version_reader.clone()),
        }));
        let pipeline = BackupPipeline::new(PipelineDeps {
            runs: p.runs.clone(),
            versions: p.versions.clone(),
            outbox: p.outbox.clone(),
            secrets: secrets.clone(),
            connectors,
            archiver,
            staging,
            destination: destination.clone(),
            clock: clock.clone(),
            sleeper: Arc::new(TokioSleeper),
            calendar: calendar.clone(),
            progress: progress.clone(),
            power: power.clone(),
            backoff: BackoffPolicy::default(),
        })
        .with_index(Arc::new(SqliteIndexWriter::new()), index_host(&*ctx.system))
        .with_storage(storage_parts.ctx.clone())
        // Files plans in incremental mode (ADR-013).
        .with_dedup(dedup.clone())
        // Scripts before and after the copy (SDD §10.12) and VSS on Windows (SDD §11.7).
        .with_hooks(daily.hooks.clone())
        .with_snapshots(daily_early.snapshots.clone())
        // Pausing the containers of a copied Docker volume stays in the activity (RF-58).
        .with_container_audit(Arc::new(
            arka_infrastructure::containers::SqliteContainerInventoryRepository::new(p.db.clone()),
        ));
        executor.bind(Arc::new(pipeline))?;
        executor.set_adopter(Arc::new(
            ZipVersionAdopter::new(destination.clone(), p.versions.clone(), clock.clone())
                .with_dedup(dedup.clone(), storage_parts.ctx.destinations.clone()),
        ));
        let recovery = executor.recover_interrupted().await?;
        executor.bind_restore(restore_pipeline.clone())?;
        for restore in restore_pipeline.recover_interrupted().await? {
            RestoreExecutor::submit(&executor, restore)?;
        }

        // 7. Events: the bridge subscribes before the relay publishes anything.
        let relay_cancel = CancellationToken::new();
        let events = EventBus::default();
        let bridge_rx = events.subscribe();
        let ops_rx = events.subscribe();
        let daily_rx = events.subscribe();
        let snapshot_rx = events.subscribe();
        let bandwidth_rx = events.subscribe();
        let relay =
            OutboxRelay::new(db.clone(), events.clone()).with_projections(p.projections.clone());
        let relay_task = relay.clone().spawn(relay_cancel.clone());

        // 8. Scheduler.
        let dispatcher: Arc<dyn RunDispatcher> = command_bus.clone();
        let scheduler = Arc::new(
            Scheduler::new(
                p.plans.clone(),
                dispatcher,
                clock.clone(),
                Arc::new(FileFireLog::new(&config.fire_log)),
            )
            .with_pause(
                background_store.clone(),
                Some(p.activity_log.clone()),
                Some({
                    // The pause ended by itself: the panel, the band and the activity refetch.
                    let emitter = config.emitter.clone();
                    Arc::new(move || {
                        emitter.emit(UiEvent::ReadModelInvalidated(ReadModelInvalidatedEvent {
                            keys: arka_application::background::pause_invalidated_keys(),
                        }));
                    })
                }),
            )
            // Run conditions (SDD §10.13): unmet ones defer the scheduled copy.
            .with_conditions(
                crate::daily_runtime::gate(&p, &daily),
                daily.deferred.clone(),
                Some({
                    let emitter = config.emitter.clone();
                    Arc::new(move || {
                        emitter.emit(UiEvent::ReadModelInvalidated(ReadModelInvalidatedEvent {
                            keys: arka_application::daily::deferred_invalidated_keys(),
                        }));
                    })
                }),
            ),
        );

        // 9. Health monitor.
        let health = Arc::new(
            HealthMonitor::new(
                p.servers.clone(),
                Arc::new(CompositeHealthProbe::standard()),
                clock.clone(),
            )
            .with_interval(config.health_interval)
            .with_observer(health_observer(
                config.emitter.clone(),
                p.schematic_projector.clone(),
                p.schematic.clone(),
            )),
        );

        let repository_signal = Arc::new(Notify::new());
        let bridge = spawn_domain_bridge(
            bridge_rx,
            BridgeTargets {
                emitter: config.emitter.clone(),
                scheduler: scheduler.clone(),
                health: health.clone(),
                repository: repository_signal.clone(),
            },
            relay_cancel.clone(),
        );

        // 10. Live progress.
        let emitter = config.emitter.clone();
        let registry: Arc<dyn ProgressRegistry> = progress.clone();
        let sampler = spawn_progress_sampler(
            registry,
            PROGRESS_INTERVAL,
            Some(progress_wake),
            cancel.clone(),
            move |sample| emitter.emit(UiEvent::RunProgress(sample)),
        );
        let restore_sampler = spawn_restore_progress_sampler(
            restore_progress.clone(),
            config.emitter.clone(),
            PROGRESS_INTERVAL,
            Some(restore_wake),
            cancel.clone(),
        );

        // 11. Repository status.
        let log = Arc::new(ActivityLog(p.activity_log.clone()));
        let monitor = spawn_repository_monitor(
            destination.clone(),
            p.schematic.clone(),
            config.emitter.clone(),
            command_bus.clone(),
            repository_signal,
            config.repository_status_interval,
            cancel.clone(),
        );

        // Run logs older than the days of the settings (90 by default): purged now, once a
        // day and when the days change.
        let rotation = arka_infrastructure::execution::spawn_run_log_rotation_with_settings(
            FileRunLog::new(&config.run_logs_dir),
            clock.clone(),
            p.settings.clone(),
            RUN_LOG_ROTATION_EVERY,
            ops.rotation.clone(),
            cancel.clone(),
        );

        // Container monitor: its own SSH connections, never the semaphores of the runs.
        let (containers, containers_task) = containers.start(
            command_bus.clone(),
            p.servers.clone(),
            secrets.clone(),
            config.emitter.clone(),
            config.container_monitor,
            cancel.clone(),
        );
        let mut tasks = vec![
            containers_task,
            scheduler.clone().spawn(cancel.clone()),
            health.clone().spawn(cancel.clone()),
            sampler,
            restore_sampler,
            monitor,
            rotation,
            explorer.spawn_sampler(config.emitter.clone(), cancel.clone()),
            files.spawn_sampler(config.emitter.clone(), cancel.clone()),
            // The space of the servers every 30 minutes (SDD §10.9).
            crate::space_runtime::start(
                &p,
                command_bus.clone(),
                config.space_monitor,
                cancel.clone(),
            ),
        ];
        tasks.extend(ops.start(command_bus.clone(), ops_rx, &cancel));
        // The copy synchronizer and the monitor of the destinations (SDD §10.6).
        tasks.extend(storage_parts.start(
            &p,
            command_bus.clone(),
            power,
            Some(ops.notifier.clone()),
            &cancel,
        ));
        // The limits changed by anything but their commands (an import, a removal).
        tasks.push(crate::bandwidth_runtime::start(
            governor.clone(),
            bandwidth_rx,
            &cancel,
        ));
        // The snapshots of the configuration and the catalog in every destination (§16.2).
        tasks.push(crate::snapshot_runtime::start(
            Arc::new(arka_application::storage::snapshot::ConfigSnapshots::new(
                ctx.clone(),
                ops.ctx.clone(),
                storage_parts.ctx.clone(),
                Arc::new(arka_infrastructure::storage::JsonCatalogSnapshot),
            )),
            snapshot_rx,
            config.snapshots,
            &cancel,
        ));
        // The periodic report, the wake-up before the next copy and manual copies.
        tasks.extend(crate::daily_runtime::start(
            &ctx,
            &daily,
            scheduler.clone(),
            calendar.clone(),
            clock.clone(),
            daily_rx,
            &cancel,
        ));
        // The start-up purge of interrupted drills and the scheduled drills (SDD §10.11).
        tasks.push(drill.start(&cancel));

        // 12. System entries.
        let version = env!("CARGO_PKG_VERSION");
        log.record(
            ActivityLevel::Info,
            "system.started",
            format!("Arka {version} iniciada"),
        )
        .await;
        if !recovery.resubmitted.is_empty() {
            log.record(
                ActivityLevel::Info,
                "system.recovered",
                format!(
                    "{} copias pendientes se reanudaron tras el reinicio",
                    recovery.resubmitted.len()
                ),
            )
            .await;
        }
        if !recovery.adopted.is_empty() {
            log.record(
                ActivityLevel::Info,
                "system.version_recovered",
                format!(
                    "{} copias terminadas justo antes del cierre se verificaron y se añadieron al registro",
                    recovery.adopted.len()
                ),
            )
            .await;
        }
        for discarded in &recovery.discarded {
            log.record(
                ActivityLevel::Warn,
                "system.version_discarded",
                format!(
                    "Se borró {}: la copia quedó a medias al cerrarse la app ({})",
                    discarded.file, discarded.reason
                ),
            )
            .await;
        }
        tracing::info!(database = %db.path().display(), "backend started");

        Ok(Self {
            commands: command_bus,
            queries: query_bus,
            persistence: p,
            events,
            executor,
            storage,
            destination,
            scheduler,
            health,
            progress,
            restore_progress,
            explorer,
            files,
            relay,
            staging_root: config.staging_root,
            run_logs_dir: config.run_logs_dir,
            secrets,
            emitter: config.emitter.clone(),
            started: std::time::Instant::now(),
            shutdown_grace: config.shutdown_grace,
            cancel,
            relay_cancel,
            tasks: Mutex::new(tasks),
            relay_tasks: Mutex::new(vec![relay_task, bridge]),
            stopped: AtomicBool::new(false),
            containers,
            terminals: terminal.sessions.clone(),
            ops,
            background: background_store,
            drill,
        })
    }

    /// Dispatches a command through the bus.
    pub async fn dispatch<C: Command>(&self, command: C) -> Result<C::Output, AppError> {
        self.commands.dispatch(command).await
    }

    /// Asks a query through the bus.
    pub async fn ask<Q: Query>(&self, query: Q) -> Result<Q::Output, AppError> {
        self.queries.ask(query).await
    }

    /// `UpdateSettings`, then the runtime follows: executor limits, repository and staging.
    pub async fn update_settings(&self, command: UpdateSettings) -> Result<(), AppError> {
        self.dispatch(command).await?;
        self.executor
            .reload_settings(&*self.persistence.settings)
            .await?;
        let settings = self.persistence.settings.get().await?;
        self.storage
            .reconfigure(store_config(&settings, &self.staging_root));
        if let Err(e) = self.storage.ensure_root().await {
            tracing::warn!(error = %e, "repository root not ready");
        }
        self.ops.settings_changed(&settings);
        self.settings_changed();
        Ok(())
    }

    /// `ImportConfig`; the runtime then follows the imported settings (executor limits,
    /// verification schedule, run log days).
    pub async fn import_config(
        &self,
        command: arka_application::ops::commands::ImportConfig,
    ) -> Result<arka_application::ops::dto::ImportResultDto, AppError> {
        let result = self.dispatch(command).await?;
        if result.settings {
            self.executor
                .reload_settings(&*self.persistence.settings)
                .await?;
            let settings = self.persistence.settings.get().await?;
            self.ops.settings_changed(&settings);
        }
        self.settings_changed();
        Ok(result)
    }

    /// "Exportar…" wrote a file: an entry of the activity log (category `config`).
    pub async fn config_exported(
        &self,
        path: &str,
        counts: &arka_application::ops::dto::ConfigCountsDto,
    ) {
        let message = format!(
            "Configuración exportada a {path}: {} grupos, {} servidores y {} tareas{}",
            counts.groups,
            counts.servers,
            counts.tasks,
            if counts.secrets > 0 {
                format!(", con {} contraseñas cifradas", counts.secrets)
            } else {
                ", sin contraseñas".to_owned()
            }
        );
        if let Err(e) = self
            .persistence
            .activity_log
            .record(
                Timestamp::now(),
                ActivityCategory::Config,
                ActivityLevel::Info,
                "config.exported",
                message,
            )
            .await
        {
            tracing::warn!(error = %e, "activity entry not recorded");
        }
    }

    /// Arka runs a new version after updating itself: an entry of the activity log.
    pub async fn app_updated(&self, version: &str) {
        ActivityLog(self.persistence.activity_log.clone())
            .record(
                ActivityLevel::Info,
                "app.updated",
                format!("Arka se ha actualizado a la versión {version}"),
            )
            .await;
    }

    /// The operations context (notifications, verification, configuration).
    #[must_use]
    pub const fn ops(&self) -> &crate::ops_runtime::OpsRuntime {
        &self.ops
    }

    /// The settings are not domain events: tells the UI to refetch them (and the
    /// diagnostics) after `UpdateSettings` or a change of the login item.
    pub fn settings_changed(&self) {
        self.emitter
            .emit(UiEvent::ReadModelInvalidated(ReadModelInvalidatedEvent {
                keys: vec![vec!["settings".to_owned()], vec!["diagnostics".to_owned()]],
            }));
    }

    /// Absolute path of the file of a version (`reveal_in_finder`).
    pub async fn version_file(&self, version_id: &str) -> Result<PathBuf, AppError> {
        let id: VersionId = version_id
            .parse()
            .map_err(|_| AppError::not_found("version", version_id))?;
        let version = self
            .persistence
            .versions
            .get(id)
            .await?
            .ok_or_else(|| AppError::not_found("version", version_id))?;
        Ok(self.storage.absolute(version.file()))
    }

    /// `RunPlanNow` for every enabled plan that is not running ("Copiar todo ahora").
    /// Returns how many runs were queued.
    pub async fn run_all_now(&self) -> Result<usize, AppError> {
        let plans = self.ask(ListPlans::default()).await?;
        let mut queued = 0;
        for plan in plans
            .iter()
            .filter(|p| p.enabled && p.active_run_id.is_none())
        {
            let command = RunPlanNow {
                plan_id: plan.id.clone(),
                trigger: None,
            };
            match self.dispatch(command).await {
                Ok(_) => queued += 1,
                Err(AppError::Conflict(
                    ConflictKind::AlreadyRunning
                    | ConflictKind::PlanDisabled
                    | ConflictKind::ServerOffline,
                )) => {}
                Err(e) => tracing::warn!(plan_id = %plan.id, error = %e, "run not queued"),
            }
        }
        Ok(queued)
    }

    /// Facts for Ajustes → Diagnóstico.
    pub async fn diagnostics(&self) -> BackendDiagnostics {
        let probe = SecretRef::new("arka/diagnostics/probe").ok();
        let keychain_available = match &probe {
            // `exists` reads attributes only: opening Diagnóstico must not prompt for the
            // keychain (and a denied prompt is cached for minutes).
            Some(r) => !matches!(
                self.secrets.exists(r).await,
                Err(SecretError::Unavailable(_))
            ),
            None => false,
        };
        let pending_outbox = self
            .persistence
            .outbox
            .pending(1000)
            .await
            .map_or(0, |b| b.events.len() as u64);
        let repository_mounted = self.destination.status().await.is_ok_and(|s| s.mounted);
        BackendDiagnostics {
            database_path: self.persistence.db.path().to_path_buf(),
            run_logs_dir: self.run_logs_dir.clone(),
            scheduler_running: !self.cancel.is_cancelled(),
            repository_mounted,
            keychain_available,
            pending_outbox,
            active_runs: self.executor.active_runs().len() as u64,
            uptime_s: self.started.elapsed().as_secs(),
        }
    }

    /// [`Self::shutdown`] has run: the database is closed.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Counts for the menu bar.
    pub async fn plans_summary(&self) -> Result<PlansSummary, AppError> {
        let plans = self.ask(ListPlans::default()).await?;
        let count = |state: LineState| plans.iter().filter(|p| p.line_state == state).count();
        Ok(PlansSummary {
            total: plans.len(),
            copying: count(LineState::Copying),
            errors: count(LineState::Error),
            warnings: count(LineState::Warning),
        })
    }

    /// Arka in the background: the pause store and the first-close hint (SDD §14.15).
    #[must_use]
    pub const fn background(
        &self,
    ) -> &Arc<arka_infrastructure::persistence::SqliteBackgroundStore> {
        &self.background
    }

    /// `PauseSchedule` / `ResumeSchedule` are not domain events: tells the UI (and the tray)
    /// to refetch the panel, the band of the schematic and the activity.
    pub fn pause_changed(&self) {
        self.emitter
            .emit(UiEvent::ReadModelInvalidated(ReadModelInvalidatedEvent {
                keys: arka_application::background::pause_invalidated_keys(),
            }));
    }

    /// Copies and restores in progress ("Salir de Arka" asks while there are any).
    pub async fn active_work(&self) -> (usize, usize) {
        let runs = self.executor.active_runs().len();
        let restores = match arka_application::ports::RestoreRepository::list_active(
            &*self.persistence.restores,
        )
        .await
        {
            Ok(list) => list.len(),
            Err(e) => {
                tracing::warn!(error = %e, "restores in progress unknown");
                0
            }
        };
        (runs, restores)
    }

    /// The ids of the copies and restores in progress.
    pub async fn active_work_ids(&self) -> HashSet<String> {
        let mut ids: HashSet<String> = self
            .executor
            .active_runs()
            .iter()
            .map(ToString::to_string)
            .collect();
        match arka_application::ports::RestoreRepository::list_active(&*self.persistence.restores)
            .await
        {
            Ok(list) => ids.extend(list.iter().map(|job| job.id().to_string())),
            Err(e) => tracing::warn!(error = %e, "restores in progress unknown"),
        }
        ids
    }

    /// The open terminals: their input and size (SDD §14.11).
    #[must_use]
    pub const fn terminals(&self) -> &Arc<arka_application::terminal::TerminalSessions> {
        &self.terminals
    }

    /// The Containers context (the monitor).
    #[must_use]
    pub const fn containers(&self) -> &crate::ipc::containers_runtime::ContainersRuntime {
        &self.containers
    }

    /// The global pause is a setting: tells the UI to refetch the tab.
    pub fn containers_changed(&self) {
        self.emitter
            .emit(UiEvent::ReadModelInvalidated(ReadModelInvalidatedEvent {
                keys: vec![vec!["containers".to_owned()]],
            }));
    }

    /// The settings of the daily operations are not domain events: tells the UI to refetch
    /// them (and the activity, where their audit goes).
    pub fn daily_changed(&self) {
        self.emitter
            .emit(UiEvent::ReadModelInvalidated(ReadModelInvalidatedEvent {
                keys: arka_application::daily::settings_invalidated_keys(),
            }));
    }

    /// The settings of the drills are not domain events: tells the UI to refetch them.
    pub fn drill_settings_changed(&self) {
        self.emitter
            .emit(UiEvent::ReadModelInvalidated(ReadModelInvalidatedEvent {
                keys: arka_application::drill::settings_invalidated_keys(),
            }));
    }

    /// A capability probe is not a domain event: tells the UI to refetch the Git view.
    pub fn git_changed(&self) {
        self.emitter
            .emit(UiEvent::ReadModelInvalidated(ReadModelInvalidatedEvent {
                keys: vec![vec!["git".to_owned()]],
            }));
    }

    #[must_use]
    pub fn commands(&self) -> &Arc<CommandBus> {
        &self.commands
    }

    #[must_use]
    pub fn queries(&self) -> &Arc<QueryBus> {
        &self.queries
    }

    /// The SQLite adapters (diagnostics and tests).
    #[must_use]
    pub const fn persistence(&self) -> &Persistence {
        &self.persistence
    }

    /// The domain events after projection.
    #[must_use]
    pub const fn events(&self) -> &EventBus {
        &self.events
    }

    #[must_use]
    pub const fn executor(&self) -> &TokioRunExecutor {
        &self.executor
    }

    #[must_use]
    pub const fn storage(&self) -> &Arc<LocalStorage> {
        &self.storage
    }

    #[must_use]
    pub const fn scheduler(&self) -> &Arc<Scheduler> {
        &self.scheduler
    }

    #[must_use]
    pub const fn health(&self) -> &Arc<HealthMonitor> {
        &self.health
    }

    #[must_use]
    pub const fn progress(&self) -> &Arc<MemoryProgressRegistry> {
        &self.progress
    }

    /// Live progress of the restore items in flight (`restore://progress`).
    #[must_use]
    pub const fn restore_progress(&self) -> &Arc<RestoreProgress> {
        &self.restore_progress
    }

    /// Best-effort stop without waiting. `RunEvent::Exit` runs on the main thread, which the
    /// background tasks may need to answer (a webview `eval`): blocking it in `shutdown`
    /// could take tens of seconds. The process is going away anyway; this cancels what it
    /// can and lets the OS close the rest.
    pub fn cancel_all(&self) {
        self.cancel.cancel();
        self.relay_cancel.cancel();
        self.files.shutdown();
    }

    /// Cancels the runs and restores and waits for their cleanup, `limit` at most: a paused
    /// container is resumed and a half-made database dropped even when the system closes the
    /// session. They never need the main thread, unlike the rest of [`Self::shutdown`].
    /// Nothing to do after an ordered shutdown.
    pub async fn stop_runs(&self, limit: Duration) {
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        let grace = limit.saturating_sub(Duration::from_secs(2));
        if tokio::time::timeout(limit, self.executor.shutdown(grace))
            .await
            .is_err()
        {
            tracing::warn!("the runs did not stop in time");
        }
    }

    /// Ordered shutdown (idempotent): background tasks → runs (cleanup included) → last
    /// relay pass → database. Returns `false` if some run had to be aborted.
    pub async fn shutdown(&self) -> bool {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return true;
        }
        tracing::info!("backend stopping");
        self.cancel.cancel();
        self.explorer.shutdown().await;
        self.drill.shutdown(self.shutdown_grace).await;
        self.files.shutdown();
        self.terminals.close_all().await;
        join_all(take(&self.tasks)).await;
        let drained = self.executor.shutdown(self.shutdown_grace).await;
        // The background relay stops first: the last pass is the only one reading the
        // outbox (two passes would publish the same events twice).
        self.relay_cancel.cancel();
        join_all(take(&self.relay_tasks)).await;
        match tokio::time::timeout(Duration::from_secs(5), self.relay.run_once()).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => tracing::warn!(error = %e, "last outbox pass failed"),
            Err(_) => tracing::warn!("last outbox pass did not end in time"),
        }
        self.persistence.db.close().await;
        tracing::info!(drained, "backend stopped");
        drained
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        // Without `shutdown` (tests, panics) the background tasks must not outlive us.
        self.cancel.cancel();
        self.relay_cancel.cancel();
    }
}

fn take(tasks: &Mutex<Vec<JoinHandle<()>>>) -> Vec<JoinHandle<()>> {
    std::mem::take(&mut *tasks.lock().unwrap_or_else(PoisonError::into_inner))
}

async fn join_all(tasks: Vec<JoinHandle<()>>) {
    // One deadline for all of them: waiting 5 s per task would add up to minutes when a
    // task that talks to the webview cannot get an answer. What is left is aborted.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    for task in tasks {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        // Dropping the handle on a timeout would only detach the task.
        let abort = task.abort_handle();
        if left.is_zero() {
            abort.abort();
            continue;
        }
        match tokio::time::timeout(left, task).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!(error = %e, "background task failed"),
            Err(_) => {
                abort.abort();
                tracing::warn!("a background task did not stop in time");
            }
        }
    }
}

/// The id of this installation (ADR-013 §3: the lock of a deduplicated repository says who
/// writes): a UUID kept next to `arka.db`, created the first time.
async fn install_id(database: &Path) -> String {
    let file = database.with_file_name("install-id");
    if let Ok(text) = tokio::fs::read_to_string(&file).await {
        let id = text.trim();
        if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return id.to_owned();
        }
    }
    let id = uuid_v7();
    if let Err(e) = tokio::fs::write(&file, &id).await {
        tracing::warn!(error = %e, "the id of this installation was not saved");
    }
    id
}

/// A fresh UUID v7 (through the domain ids: the app has no `uuid` dependency of its own).
fn uuid_v7() -> String {
    arka_domain::shared::RunId::new().to_string()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use arka_application::queries::{GetSchematic, GetSettings};

    use super::*;
    use crate::events::{REPOSITORY_STATUS, RecordingEmitter};

    /// SDD §13/§17: the folders of each platform, or everything in `ARKA_DATA_DIR`.
    #[test]
    fn app_paths_follow_the_platform() {
        let paths = AppPaths::home();
        #[cfg(target_os = "macos")]
        {
            let home = home_dir();
            assert_eq!(
                paths.data_dir,
                home.join("Library/Application Support/Arka")
            );
            assert_eq!(paths.logs_dir, home.join("Library/Logs/Arka"));
            assert!(paths.staging_root.ends_with("Library/Caches/Arka/staging"));
        }
        #[cfg(windows)]
        {
            let env = |name: &str| PathBuf::from(std::env::var_os(name).unwrap());
            assert_eq!(paths.data_dir, env("APPDATA").join("Arka"));
            assert_eq!(
                paths.logs_dir,
                env("LOCALAPPDATA").join("Arka").join("logs")
            );
            assert_eq!(
                paths.staging_root,
                env("LOCALAPPDATA").join("Arka").join("staging")
            );
            assert_eq!(
                paths.repository_root,
                env("USERPROFILE").join("ArkaBackups")
            );
        }
        assert_eq!(paths.repository_root, home_dir().join("ArkaBackups"));
        let dir = PathBuf::from("data");
        let inside = AppPaths::in_dir(&dir);
        assert_eq!(inside.logs_dir, dir.join("logs"));
        assert_eq!(inside.staging_root, dir.join("staging"));
    }

    #[tokio::test]
    async fn starts_answers_and_stops_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let emitter = Arc::new(RecordingEmitter::new());
        let backend = Backend::start(BackendConfig::in_dir(
            dir.path(),
            Arc::new(MemorySecretStore::new()),
            emitter.clone(),
        ))
        .await
        .unwrap();
        let schematic = backend.ask(GetSchematic).await.unwrap();
        assert!(schematic.servers.is_empty());
        assert_eq!(schematic.local_node.host_name, "Mac de pruebas");
        let settings = backend.ask(GetSettings).await.unwrap();
        assert_eq!(
            settings.repository_root,
            dir.path().join("ArkaBackups").to_string_lossy()
        );
        assert_eq!(
            backend.plans_summary().await.unwrap(),
            PlansSummary::default()
        );
        assert_eq!(backend.run_all_now().await.unwrap(), 0);
        // The repository monitor reports right away.
        for _ in 0..100 {
            if emitter.count(REPOSITORY_STATUS) > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(emitter.count(REPOSITORY_STATUS), 1);
        assert!(backend.version_file("nope").await.is_err());
        assert!(backend.shutdown().await);
        assert!(backend.shutdown().await, "idempotent");
    }

    #[tokio::test]
    async fn settings_reconfigure_the_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let backend = Backend::start(BackendConfig::in_dir(
            dir.path(),
            Arc::new(MemorySecretStore::new()),
            Arc::new(crate::events::NoopEmitter),
        ))
        .await
        .unwrap();
        let root = dir.path().join("Other");
        backend
            .update_settings(UpdateSettings {
                repository_root: Some(root.to_string_lossy().into_owned()),
                staging_dir: None,
                max_concurrent_runs: Some(2),
                max_runs_per_server: None,
                default_min_keep: None,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(backend.storage().config().root, root);
        assert_eq!(
            backend.storage().config().staging_root,
            dir.path().join("staging")
        );
        assert_eq!(backend.executor().limits().max_concurrent_runs, 2);
        assert!(
            root.join(arka_infrastructure::repository::MARKER_FILE)
                .exists()
        );
        backend.shutdown().await;
    }

    /// The restore commands and queries are registered and the history starts empty.
    #[tokio::test]
    async fn restores_are_wired() {
        use arka_application::commands::CancelRestore;
        use arka_application::queries::ListRestores;
        let dir = tempfile::tempdir().unwrap();
        let backend = Backend::start(BackendConfig::in_dir(
            dir.path(),
            Arc::new(MemorySecretStore::new()),
            Arc::new(crate::events::NoopEmitter),
        ))
        .await
        .unwrap();
        let page = backend.ask(ListRestores::default()).await.unwrap();
        assert_eq!(page.total, 0);
        let err = backend
            .dispatch(CancelRestore {
                restore_id: arka_domain::shared::RestoreId::new().to_string(),
            })
            .await
            .unwrap_err();
        assert_eq!(err.code(), "not_found");
        assert_eq!(backend.restore_progress().active(), 0);
        backend.shutdown().await;
    }

    /// Run logs older than 90 days are purged at start-up (and daily); recent ones stay.
    #[tokio::test]
    async fn old_run_logs_are_purged_at_start_up() {
        let dir = tempfile::tempdir().unwrap();
        let runs = dir.path().join("runs");
        std::fs::create_dir_all(&runs).unwrap();
        let old = runs.join("old.log");
        let recent = runs.join("recent.log");
        let other = runs.join("notes.txt");
        for f in [&old, &recent, &other] {
            std::fs::write(f, "x").unwrap();
        }
        let long_ago = std::time::SystemTime::now() - Duration::from_secs(91 * 24 * 3600);
        for f in [&old, &other] {
            std::fs::File::options()
                .write(true)
                .open(f)
                .unwrap()
                .set_modified(long_ago)
                .unwrap();
        }
        let backend = Backend::start(BackendConfig::in_dir(
            dir.path(),
            Arc::new(MemorySecretStore::new()),
            Arc::new(crate::events::NoopEmitter),
        ))
        .await
        .unwrap();
        for _ in 0..100 {
            if !old.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!old.exists(), "old run log purged");
        assert!(recent.exists(), "recent run log kept");
        assert!(other.exists(), "only run logs are touched");
        backend.shutdown().await;
    }

    /// Settings are not domain events: `UpdateSettings` must still invalidate the settings
    /// and diagnostics queries of the UI.
    #[tokio::test]
    async fn settings_changes_invalidate_the_settings_queries() {
        let dir = tempfile::tempdir().unwrap();
        let emitter = Arc::new(RecordingEmitter::new());
        let backend = Backend::start(BackendConfig::in_dir(
            dir.path(),
            Arc::new(MemorySecretStore::new()),
            emitter.clone(),
        ))
        .await
        .unwrap();
        let invalidated = |emitter: &RecordingEmitter| {
            emitter
                .events()
                .into_iter()
                .filter_map(|e| match e {
                    UiEvent::ReadModelInvalidated(p) => Some(p.keys),
                    _ => None,
                })
                .flatten()
                .collect::<Vec<_>>()
        };
        backend
            .update_settings(UpdateSettings {
                repository_root: None,
                staging_dir: None,
                max_concurrent_runs: Some(3),
                max_runs_per_server: None,
                default_min_keep: None,
                ..Default::default()
            })
            .await
            .unwrap();
        let keys = invalidated(&emitter);
        assert!(keys.contains(&vec!["settings".to_owned()]), "{keys:?}");
        assert!(keys.contains(&vec!["diagnostics".to_owned()]), "{keys:?}");
        backend.shutdown().await;
    }
}
