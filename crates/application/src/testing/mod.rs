//! In-memory fakes of every port plus [`TestEnv`], a ready-wired application for tests.
//! Enabled with the `testing` feature so infrastructure and app tests can reuse them.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc
)]

mod connectors;
mod images;
mod index;
mod readers;
mod repos;
mod restore;
mod storage;
mod system;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use arka_domain::catalog::{BackupVersion, ContentsSummary, NewVersion, RepositoryPath};
use arka_domain::execution::{BackupRun, PlanSnapshot, RunTrigger};
use arka_domain::inventory::{
    Access, AccessKind, Host, HostKeyFingerprint, Port, SecretRef, Server, ServerGroup,
    ServerGroupName, ServerHealth, ServerName, SshAuth, TlsMode, Username,
};
use arka_domain::services::{NextFireCalculator, VersionNamer};
use arka_domain::shared::{
    Appearance, ByteSize, IdentityColor, ImageId, PaletteColor, PlanId, RunId, ServerGroupId,
    ServerId, VersionId,
};
use arka_domain::tasks::{
    BackupOptions, BackupPlan, CronExpr, DbName, MisfirePolicy, NewPlan, PlanName, RemotePath,
    RetentionPolicy, Schedule, Source, SourceKind, TableSelection,
};
use arka_domain::{DomainEvent, catalog::DeletionReason};
use arka_time::Timestamp;
use futures::executor::block_on;

pub use connectors::{FakeAccessTester, FakeDumper, FakeFileSource};
pub use images::{FakeImageNormalizer, MemoryImageRepository};
pub use index::{IndexData, MemoryVersionIndex, pattern_matches};
pub use readers::{StaticActivityReader, StaticCatalogReader, StaticSchematicReader};
pub use repos::{
    MemoryOutbox, MemoryPlanRepository, MemoryRunRepository, MemoryServerGroupRepository,
    MemoryServerRepository, MemorySettingsRepository, MemoryVersionRepository,
};
pub use restore::{
    FakeArchiveReader, FakeBackup, FakeBackupLauncher, FakeDatabaseRestorer, FakeEntry,
    FakeServerSlots, MemoryFileWriter, MemoryRestoreRepository, RecordingRestoreExecutor,
    RestoreFakes, StaticRestoreReader, fake_archive,
};
pub use storage::{FakeArchiver, MemoryStorage, fake_sha256, index_path};
pub use system::{
    FakePowerGuard, FakeSystemInfo, FixedClock, InstantSleeper, MemoryRunLogs, MemorySecretStore,
    RecordingExecutor,
};

use crate::bus::{CommandBus, QueryBus};
use crate::context::AppContext;
use crate::dto::{
    ActivityCategory, ActivityDto, ActivityLevel, DbEngine, SourceKindDto, TriggerDto, VersionDto,
    VersionStatusDto,
};
use crate::execution::{BackoffPolicy, BackupPipeline, MemoryProgressRegistry, PipelineDeps};
use crate::ports::{
    ConnectorRegistry, PlanRepository, ResourceRow, RunRepository, ServerGroupRepository,
    ServerRepository, ServerRow, Settings, VersionRepository,
};

/// Locks a mutex, ignoring poisoning (a panicking test must not hide the original panic).
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A valid SSH fingerprint.
pub const FINGERPRINT: &str = "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s";

/// MySQL access whose password is `arka/web-01/mysql`.
#[must_use]
pub fn mysql_access() -> Access {
    Access::MySql {
        port: Port::MYSQL,
        user: Username::new("backup").unwrap(),
        secret: SecretRef::new("arka/web-01/mysql").unwrap(),
        tls: TlsMode::Preferred,
        tunnel: None,
        certificate: None,
    }
}

/// SFTP access with password `arka/web-01/sftp` and an optional trusted host key.
#[must_use]
pub fn sftp_access(host_key: Option<&str>) -> Access {
    Access::Sftp {
        port: Port::SSH,
        user: Username::new("deploy").unwrap(),
        auth: SshAuth::Password(SecretRef::new("arka/web-01/sftp").unwrap()),
        host_key: host_key.map(|k| HostKeyFingerprint::new(k).unwrap()),
        jump: None,
    }
}

/// A read-model server row.
#[must_use]
pub fn server_row(name: &str, health: ServerHealth) -> ServerRow {
    ServerRow {
        id: ServerId::new(),
        name: name.to_owned(),
        host: "10.0.0.12".to_owned(),
        tags: vec![],
        health,
        latency_ms: (health == ServerHealth::Online).then_some(4),
        offline_since: None,
        accesses: vec![AccessKind::MySql, AccessKind::Sftp],
        plan_count: 0,
        group_id: None,
        appearance: Appearance::default(),
        group_color: None,
    }
}

/// A read-model resource row: files over SFTP when `title` starts with `/`, else a MySQL
/// database. Daily at 03:15, "last 7" retention, enabled, never run.
#[must_use]
pub fn resource_row(server: &ServerRow, title: &str) -> ResourceRow {
    let files = title.starts_with('/');
    ResourceRow {
        plan_id: PlanId::new(),
        plan_name: title.to_owned(),
        server_id: server.id,
        kind: if files {
            SourceKind::Files
        } else {
            SourceKind::Database
        },
        access: if files {
            AccessKind::Sftp
        } else {
            AccessKind::MySql
        },
        title: title.to_owned(),
        engine: (!files).then_some(DbEngine::Mysql),
        engine_version: None,
        size_bytes: None,
        item_count: None,
        schedule: Schedule::Cron(CronExpr::new("15 3 * * *").unwrap()),
        retention: RetentionPolicy::basic(),
        enabled: true,
        next_run_at: None,
        last_run: None,
        last_success_at: None,
        active_run: None,
        versions_kept: 0,
        stored_bytes: ByteSize::ZERO,
        quota_exceeded: false,
        damaged_versions: 0,
        format: arka_domain::shared::VersionFormat::Zip,
        transit: if files {
            Some(crate::dto::TransitDto {
                encrypted: true,
                security: crate::dto::TransitSecurityDto::Verified,
                channel: crate::dto::TransitChannelDto::Ssh,
            })
        } else {
            Some(crate::dto::TransitDto {
                encrypted: false,
                security: crate::dto::TransitSecurityDto::Open,
                channel: crate::dto::TransitChannelDto::PlainDatabase,
            })
        },
        targets: Vec::new(),
        source_volume: None,
    }
}

/// A registry row.
#[must_use]
pub fn version_dto(plan: PlanId, file: &str) -> VersionDto {
    VersionDto {
        id: VersionId::new().to_string(),
        plan_id: plan.to_string(),
        run_id: RunId::new().to_string(),
        plan_name: "shop".into(),
        server_id: ServerId::new().to_string(),
        server_name: "web-01".into(),
        kind: SourceKindDto::Database,
        created_at: "2026-11-26T03:15:00Z".into(),
        file: file.into(),
        absolute_path: String::new(),
        original_size: 1000,
        stored_size: 200,
        sha256: "0".repeat(64),
        duration_ms: 1500,
        contents: "2 tablas · 100 filas".into(),
        pinned: false,
        status: VersionStatusDto::Available,
        deleted_reason: None,
        trigger: TriggerDto::Scheduled,
        warnings: 0,
        copies: Vec::new(),
        drill: None,
        format: crate::dto::VersionFormatDto::Zip,
        dedup: None,
    }
}

/// An activity entry.
#[must_use]
pub fn activity_dto(id: u64, category: ActivityCategory, level: ActivityLevel) -> ActivityDto {
    ActivityDto {
        id,
        ts: "2026-11-26T03:15:00Z".into(),
        category,
        level,
        server_id: None,
        plan_id: None,
        run_id: None,
        version_id: None,
        message: format!("entrada {id}"),
    }
}

/// Every fake wired into an [`AppContext`].
pub struct TestEnv {
    pub outbox: Arc<MemoryOutbox>,
    pub servers: Arc<MemoryServerRepository>,
    pub server_groups: Arc<MemoryServerGroupRepository>,
    pub plans: Arc<MemoryPlanRepository>,
    /// The destinations of the fake computer (a volume source must not be one of them).
    pub destinations: Arc<crate::storage::testing::MemoryDestinations>,
    pub runs: Arc<MemoryRunRepository>,
    pub versions: Arc<MemoryVersionRepository>,
    pub settings: Arc<MemorySettingsRepository>,
    pub reader: Arc<StaticSchematicReader>,
    pub catalog: Arc<StaticCatalogReader>,
    pub activity: Arc<StaticActivityReader>,
    pub secrets: Arc<MemorySecretStore>,
    pub clock: Arc<FixedClock>,
    pub executor: Arc<RecordingExecutor>,
    pub store: Arc<MemoryStorage>,
    pub archiver: Arc<FakeArchiver>,
    pub dumper: Arc<FakeDumper>,
    pub files: Arc<FakeFileSource>,
    pub tester: Arc<FakeAccessTester>,
    pub sleeper: Arc<InstantSleeper>,
    pub power: Arc<FakePowerGuard>,
    pub progress: Arc<MemoryProgressRegistry>,
    pub run_logs: Arc<MemoryRunLogs>,
    pub images: Arc<MemoryImageRepository>,
    pub image_normalizer: Arc<FakeImageNormalizer>,
    pub restores: Arc<MemoryRestoreRepository>,
    /// Restore fakes and their `RestoreContext`.
    pub restore: RestoreFakes,
    pub ctx: AppContext,
}

impl Default for TestEnv {
    fn default() -> Self {
        Self::new()
    }
}

impl TestEnv {
    #[must_use]
    pub fn new() -> Self {
        let outbox = Arc::new(MemoryOutbox::default());
        let servers = Arc::new(MemoryServerRepository::new(outbox.clone()));
        let server_groups = Arc::new(MemoryServerGroupRepository::new(outbox.clone()));
        let plans = Arc::new(MemoryPlanRepository::new(outbox.clone()));
        let runs = Arc::new(MemoryRunRepository::new(outbox.clone()));
        let versions = Arc::new(MemoryVersionRepository::new(outbox.clone()));
        let settings = Arc::new(MemorySettingsRepository::new(Settings::with_root(
            PathBuf::from("/Users/test/ArkaBackups"),
        )));
        let reader = Arc::new(StaticSchematicReader::default());
        let catalog = Arc::new(StaticCatalogReader::default());
        let activity = Arc::new(StaticActivityReader::default());
        let secrets = Arc::new(MemorySecretStore::default());
        let clock = Arc::new(FixedClock::default());
        let executor = Arc::new(RecordingExecutor::default());
        let store = Arc::new(MemoryStorage::default());
        let archiver = Arc::new(FakeArchiver::new(store.clone()));
        let dumper = Arc::new(FakeDumper::default());
        let files = Arc::new(FakeFileSource::default());
        let tester = Arc::new(FakeAccessTester::default());
        let connectors = Arc::new(
            ConnectorRegistry::new()
                .with_dumper(dumper.clone())
                .with_file_source(files.clone())
                .with_tester(tester.clone()),
        );
        let progress = Arc::new(MemoryProgressRegistry::new(clock.clone()));
        let run_logs = Arc::new(MemoryRunLogs::default());
        let images = Arc::new(MemoryImageRepository::new(
            servers.clone(),
            server_groups.clone(),
        ));
        let image_normalizer = Arc::new(FakeImageNormalizer::default());
        let restores = Arc::new(MemoryRestoreRepository::new(outbox.clone()));
        let restore = RestoreFakes::new(
            servers.clone(),
            plans.clone(),
            runs.clone(),
            versions.clone(),
            store.clone(),
            clock.clone(),
        );
        let destinations = Arc::new(crate::storage::testing::MemoryDestinations::new(
            outbox.clone(),
        ));
        let ctx = AppContext {
            servers: servers.clone(),
            server_groups: server_groups.clone(),
            plans: plans.clone(),
            destinations: destinations.clone(),
            runs: runs.clone(),
            versions: versions.clone(),
            settings: settings.clone(),
            outbox: outbox.clone(),
            images: images.clone(),
            restores: restores.clone(),
            schematic: reader.clone(),
            catalog: catalog.clone(),
            activity: activity.clone(),
            connectors,
            staging: store.clone(),
            destination: store.clone(),
            secrets: secrets.clone(),
            clock: clock.clone(),
            system: Arc::new(FakeSystemInfo),
            executor: executor.clone(),
            run_logs: run_logs.clone(),
            calendar: Arc::new(NextFireCalculator::utc()),
            image_normalizer: image_normalizer.clone(),
        };
        Self {
            outbox,
            servers,
            server_groups,
            plans,
            destinations,
            runs,
            versions,
            settings,
            reader,
            catalog,
            activity,
            secrets,
            clock,
            executor,
            store,
            archiver,
            dumper,
            files,
            tester,
            sleeper: Arc::new(InstantSleeper::default()),
            power: Arc::new(FakePowerGuard::default()),
            progress,
            run_logs,
            images,
            image_normalizer,
            restores,
            restore,
            ctx,
        }
    }

    /// A command bus with every MVP handler (no transactions).
    #[must_use]
    pub fn commands(&self) -> CommandBus {
        crate::commands::register_all(CommandBus::builder_without_transactions(), &self.ctx).build()
    }

    /// A query bus with every MVP handler.
    #[must_use]
    pub fn queries(&self) -> QueryBus {
        crate::queries::register_all(QueryBus::builder(), &self.ctx).build()
    }

    /// The backup pipeline over the fakes.
    #[must_use]
    pub fn pipeline(&self) -> BackupPipeline {
        BackupPipeline::new(PipelineDeps {
            runs: self.runs.clone(),
            versions: self.versions.clone(),
            outbox: self.outbox.clone(),
            secrets: self.secrets.clone(),
            connectors: self.ctx.connectors.clone(),
            archiver: self.archiver.clone(),
            staging: self.store.clone(),
            destination: self.store.clone(),
            clock: self.clock.clone(),
            sleeper: self.sleeper.clone(),
            calendar: self.ctx.calendar.clone(),
            progress: self.progress.clone(),
            power: self.power.clone(),
            backoff: BackoffPolicy::default(),
        })
        .with_index(
            self.restore.index.clone(),
            crate::ports::IndexHost {
                name: "Mac mini de prueba".into(),
                os: "macos".into(),
                os_version: Some("15.1".into()),
                model: Some("mac_mini".into()),
            },
        )
    }

    // --- Inspection ------------------------------------------------------------------------

    #[must_use]
    pub fn server(&self, id: ServerId) -> Server {
        self.servers.get_sync(id).expect("server")
    }

    #[must_use]
    pub fn plan(&self, id: PlanId) -> BackupPlan {
        self.plans.get_sync(id).expect("plan")
    }

    #[must_use]
    pub fn run(&self, id: RunId) -> BackupRun {
        self.runs.get_sync(id).expect("run")
    }

    #[must_use]
    pub fn version(&self, id: VersionId) -> BackupVersion {
        self.versions.get_sync(id).expect("version")
    }

    /// Events of that type stored in the outbox.
    #[must_use]
    pub fn events_named(&self, name: &str) -> usize {
        self.outbox.count(name)
    }

    #[must_use]
    pub fn events(&self) -> Vec<DomainEvent> {
        self.outbox.events()
    }

    // --- Seeding (no events reach the outbox) ---------------------------------------------

    pub fn set_default_min_keep(&self, n: u32) {
        self.settings.update(|s| {
            s.default_min_keep = std::num::NonZeroU32::new(n).expect("n > 0");
        });
    }

    pub fn set_server_health(&self, id: ServerId, health: ServerHealth) {
        let mut server = self.server(id);
        server.change_health(health, self.clock.now());
        server.pull_events();
        block_on(self.servers.save(&mut server)).unwrap();
    }

    pub fn seed_server(&self, name: &str, accesses: Vec<Access>) -> Server {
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
        server
    }

    /// A server group at the end of the list (no events in the outbox).
    pub fn seed_group(&self, name: &str) -> ServerGroup {
        let position = u32::try_from(self.server_groups.all().len()).unwrap();
        let mut group = ServerGroup::create(
            ServerGroupId::new(),
            ServerGroupName::new(name).unwrap(),
            Some(IdentityColor::Palette(PaletteColor::cycle(
                position as usize,
            ))),
            position,
            self.clock.now(),
        );
        group.pull_events();
        block_on(self.server_groups.save(&mut group)).unwrap();
        group
    }

    /// An uploaded image (already normalised) nobody uses yet.
    pub fn seed_image(&self, bytes: &[u8]) -> ImageId {
        use crate::ports::{ImageRepository, NormalizedImage};
        let image = NormalizedImage {
            png: bytes.to_vec(),
            size: 256,
            sha256: fake_sha256(bytes),
        };
        block_on(self.images.store(ImageId::new(), &image, self.clock.now())).unwrap()
    }

    /// Puts a seeded server in a group (no events in the outbox).
    pub fn seed_membership(&self, server: &mut Server, group: Option<ServerGroupId>) {
        server.move_to_group(group, self.clock.now());
        server.pull_events();
        block_on(self.servers.save(server)).unwrap();
    }

    #[must_use]
    pub fn group(&self, id: ServerGroupId) -> Option<ServerGroup> {
        self.server_groups.get_sync(id)
    }

    fn seed_plan(
        &self,
        server: &Server,
        name: &str,
        source: Source,
        retention: RetentionPolicy,
    ) -> BackupPlan {
        let taken = block_on(self.plans.taken_subdirs()).unwrap();
        let mut plan = BackupPlan::create(
            NewPlan {
                id: PlanId::new(),
                name: PlanName::new(name).unwrap(),
                source,
                schedule: Schedule::Cron(CronExpr::new("15 3 * * *").unwrap()),
                misfire: MisfirePolicy::RunOnce,
                retention,
                options: BackupOptions::default(),
            },
            server,
            &taken,
            self.clock.now(),
        )
        .unwrap();
        plan.pull_events();
        block_on(self.plans.save(&mut plan)).unwrap();
        plan
    }

    /// A plan of any source (PostgreSQL, FTP…), "last 7" retention.
    pub fn seed_source_plan(&self, server: &Server, name: &str, source: Source) -> BackupPlan {
        self.seed_plan(server, name, source, RetentionPolicy::basic())
    }

    /// A MySQL plan over database `database` (also its name), "last 7" retention.
    pub fn seed_db_plan(&self, server: &Server, database: &str) -> BackupPlan {
        self.seed_db_plan_with(
            server,
            database,
            RetentionPolicy::basic(),
            BackupOptions::default(),
        )
    }

    pub fn seed_db_plan_with(
        &self,
        server: &Server,
        database: &str,
        retention: RetentionPolicy,
        options: BackupOptions,
    ) -> BackupPlan {
        let source = Source::Database {
            access: AccessKind::MySql,
            database: DbName::new(database).unwrap(),
            selection: TableSelection::all(),
            container: None,
            file: None,
        };
        let mut plan = self.seed_plan(server, database, source, retention);
        if options != BackupOptions::default() {
            plan.change_options(options, self.clock.now()).unwrap();
            plan.pull_events();
            block_on(self.plans.save(&mut plan)).unwrap();
        }
        plan
    }

    /// An SFTP files plan over `root` (needs an SFTP access on the server).
    /// A Docker volume source (RF-58) through the Docker access of `server`.
    pub fn seed_volume_plan(&self, server: &Server, volume: &str, pause: bool) -> BackupPlan {
        let docker_volume = arka_domain::tasks::DockerVolumeSource::new(
            arka_domain::containers::DockerVolumeName::new(volume).unwrap(),
            pause,
        );
        let source = Source::Files {
            access: AccessKind::Docker,
            root: docker_volume.default_mountpoint().unwrap(),
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            preserve_metadata: true,
            volume: None,
            selection: arka_domain::tasks::FileSelectionOptions::default(),
            docker_volume: Some(docker_volume),
        };
        self.seed_plan(server, volume, source, RetentionPolicy::basic())
    }

    pub fn seed_files_plan(&self, server: &Server, root: &str) -> BackupPlan {
        let source = Source::Files {
            access: AccessKind::Sftp,
            root: RemotePath::new(root).unwrap(),
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            preserve_metadata: true,
            volume: None,
            selection: arka_domain::tasks::FileSelectionOptions::default(),
            docker_volume: None,
        };
        self.seed_plan(server, root, source, RetentionPolicy::basic())
    }

    /// An available version of `plan` created at `created_at`, with its file in the store.
    pub fn seed_version(
        &self,
        plan: &BackupPlan,
        created_at: Timestamp,
        size: u64,
    ) -> BackupVersion {
        let existing: Vec<String> = self
            .versions
            .all()
            .iter()
            .filter(|v| v.plan_id() == plan.id())
            .map(|v| v.file().file_name().to_owned())
            .collect();
        let file = RepositoryPath::in_subdir(
            plan.repo_subdir(),
            &VersionNamer::name(created_at, &existing),
        )
        .unwrap();
        self.store.put_file(file.as_str(), b"zip");
        let mut version = BackupVersion::record(
            NewVersion {
                id: VersionId::new(),
                plan: plan.id(),
                server: plan.server_id(),
                run: RunId::new(),
                kind: plan.source().kind(),
                created_at,
                file,
                original_size: ByteSize::new(size * 4),
                stored_size: ByteSize::new(size),
                sha256: fake_sha256(b"zip"),
                contents: ContentsSummary::Files {
                    files: 1,
                    directories: 0,
                    breakdown: vec![],
                },
                warnings: 0,
                dedup: None,
            },
            created_at,
        );
        version.pull_events();
        block_on(self.versions.save(&mut version)).unwrap();
        version
    }

    /// Marks a seeded version deleted (history row).
    pub fn seed_deleted(&self, version: &BackupVersion) {
        let mut v = self.version(version.id());
        v.delete(DeletionReason::Manual, self.clock.now()).unwrap();
        v.pull_events();
        block_on(self.versions.save(&mut v)).unwrap();
    }

    /// Queues a manual run of `plan` (without the executor).
    pub fn queue_run(&self, plan: &BackupPlan) -> RunId {
        let server = self.server(plan.server_id());
        let snapshot = PlanSnapshot::capture(&self.plan(plan.id()), &server).unwrap();
        let mut run =
            BackupRun::queue(RunId::new(), snapshot, RunTrigger::Manual, self.clock.now());
        block_on(self.runs.save(&mut run)).unwrap();
        run.id()
    }
}
