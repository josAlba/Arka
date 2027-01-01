//! Write side over a real SQLite file: round trips, optimistic concurrency, atomicity, the
//! outbox and the settings.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use arka_time::civil::Time;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::time::Duration;

use arka_application::AppError;
use arka_application::bus::{ErasedOutput, TransactionScope};
use arka_application::ports::{
    OutboxWriter, PlanRepository, RepoError, RunRepository, ServerRepository, Settings,
    SettingsRepository, VersionRepository,
};
use arka_application::testing::{FINGERPRINT, mysql_access, sftp_access};
use arka_domain::DomainEvent;
use arka_domain::catalog::{
    BackupVersion, ContentsItem, ContentsSummary, DedupStats, DedupStatsParts, DeletionReason,
    NewVersion, RepositoryPath, RetentionRule,
};
use arka_domain::execution::{
    BackupRun, ErrorCode, PlanSnapshot, RunError, RunPhase, RunState, RunTrigger, SkipReason,
};
use arka_domain::inventory::{
    Access, AccessKind, FtpSecurity, Host, HostKeyFingerprint, KeyFilePath, Port, SecretRef,
    Server, ServerBandwidth, ServerGroupName, ServerHealth, ServerName, SshAuth, SshTunnel, Tag,
    TlsMode, Username,
};
use arka_domain::shared::{
    Appearance, BandwidthPolicy, BandwidthWindow, ByteSize, DaySet, DedupKeyId, IconKey, IconRef,
    IdentityColor, ImageId, PaletteColor, PlanId, RateLimit, RunId, ServerGroupId, ServerId,
    Sha256, VersionFormat, VersionId,
};
use arka_domain::tasks::{
    BackupOptions, BackupPlan, CompressionLevel, CompressionMethod, CronExpr, DbName, Gfs, Glob,
    MisfirePolicy, NewPlan, PlanName, RemotePath, RetentionPolicy, Schedule, ScheduleInterval,
    Source, SourceKind, TableFilter, TableName, TableSelection,
};
use arka_infrastructure::persistence::{
    Database, SqliteOutbox, SqlitePlanRepository, SqliteRunRepository, SqliteServerRepository,
    SqliteSettingsRepository, SqliteTransactionScope, SqliteVersionRepository,
};
use arka_time::{SignedDuration, Timestamp};
use futures::future::BoxFuture;
use pretty_assertions::assert_eq;
use tempfile::TempDir;

fn now() -> Timestamp {
    // Sub-second precision on purpose: dates must round-trip exactly.
    arka_time::utc_at(2026, 11, 26, 3, 15, 0).unwrap() + SignedDuration::from_nanos(123_456_789)
}

struct Repos {
    _dir: TempDir,
    db: Database,
    servers: SqliteServerRepository,
    plans: SqlitePlanRepository,
    runs: SqliteRunRepository,
    versions: SqliteVersionRepository,
    outbox: SqliteOutbox,
}

async fn repos() -> Repos {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("nested/arka.db"))
        .await
        .unwrap();
    Repos {
        servers: SqliteServerRepository::new(db.clone()),
        plans: SqlitePlanRepository::new(db.clone()),
        runs: SqliteRunRepository::new(db.clone()),
        versions: SqliteVersionRepository::new(db.clone()),
        outbox: SqliteOutbox::new(db.clone()),
        db,
        _dir: dir,
    }
}

impl Repos {
    async fn events(&self) -> Vec<DomainEvent> {
        self.outbox
            .events_after(0, 10_000)
            .await
            .unwrap()
            .events
            .into_iter()
            .map(|e| e.event)
            .collect()
    }

    async fn event_names(&self) -> Vec<&'static str> {
        self.events().await.iter().map(DomainEvent::name).collect()
    }
}

fn every_access() -> Vec<Access> {
    let key_auth = SshAuth::PrivateKey {
        path: KeyFilePath::new("~/.ssh/id_ed25519").unwrap(),
        passphrase: Some(SecretRef::new("arka/x/tunnel/passphrase").unwrap()),
    };
    vec![
        Access::MySql {
            port: Port::new(3307).unwrap(),
            user: Username::new("backup").unwrap(),
            secret: SecretRef::new("arka/web-01/mysql").unwrap(),
            tls: TlsMode::VerifyIdentity,
            tunnel: Some(SshTunnel::new(
                Host::parse("bastion.example.com").unwrap(),
                Port::SSH,
                Username::new("jump").unwrap(),
                key_auth.clone(),
                Some(HostKeyFingerprint::new(FINGERPRINT).unwrap()),
            )),
            certificate: None,
        },
        Access::Postgres {
            port: Port::POSTGRES,
            user: Username::new("pg").unwrap(),
            secret: SecretRef::new("arka/web-01/postgres").unwrap(),
            tls: TlsMode::Disabled,
            tunnel: None,
            certificate: None,
        },
        Access::Sftp {
            port: Port::SSH,
            user: Username::new("deploy").unwrap(),
            auth: key_auth,
            host_key: Some(HostKeyFingerprint::new(FINGERPRINT).unwrap()),
            jump: None,
        },
        Access::Ftp {
            port: Port::FTP,
            user: Username::new("ftp").unwrap(),
            secret: SecretRef::new("arka/web-01/ftp").unwrap(),
            security: FtpSecurity::ImplicitTls,
            certificate: Some(HostKeyFingerprint::new(FINGERPRINT).unwrap()),
        },
        Access::local(),
    ]
}

fn server(name: &str, accesses: Vec<Access>) -> Server {
    Server::register(
        ServerId::new(),
        ServerName::new(name).unwrap(),
        Host::parse("10.0.0.12").unwrap(),
        accesses,
        vec![Tag::new("prod").unwrap(), Tag::new("eu").unwrap()],
        now(),
    )
    .unwrap()
}

fn options() -> BackupOptions {
    BackupOptions::new(
        CompressionMethod::Zstd,
        CompressionLevel::new(3).unwrap(),
        Duration::from_millis(2_500),
        Some(Duration::from_secs(3_600)),
        3,
    )
    .unwrap()
}

fn db_plan(server: &Server, taken: &[arka_domain::tasks::RepoSubdir]) -> BackupPlan {
    let source = Source::Database {
        access: AccessKind::MySql,
        database: DbName::new("shop").unwrap(),
        selection: TableSelection::new(
            TableFilter::Only(vec![
                TableName::new("orders").unwrap(),
                TableName::new("logs").unwrap(),
            ]),
            vec![TableName::new("logs").unwrap()],
        )
        .unwrap(),
        container: None,
        file: None,
    };
    BackupPlan::create(
        NewPlan {
            id: PlanId::new(),
            name: PlanName::new("Tienda").unwrap(),
            source,
            schedule: Schedule::Cron(CronExpr::new("15 3 * * *").unwrap()),
            misfire: MisfirePolicy::Skip,
            retention: RetentionPolicy::new(
                NonZeroU32::new(7),
                NonZeroU32::new(30),
                Some(Gfs::new(7, 4, 6, 1).unwrap()),
                Some(ByteSize::from_gib(20)),
                NonZeroU32::new(2).unwrap(),
            )
            .unwrap(),
            options: options(),
        },
        server,
        taken,
        now(),
    )
    .unwrap()
}

fn files_plan(server: &Server, name: &str, root: &str) -> BackupPlan {
    BackupPlan::create(
        NewPlan {
            id: PlanId::new(),
            name: PlanName::new(name).unwrap(),
            source: Source::Files {
                access: AccessKind::Sftp,
                root: RemotePath::new(root).unwrap(),
                include: vec![Glob::new("**/*.php").unwrap()],
                exclude: vec![Glob::new("cache/**").unwrap()],
                follow_symlinks: true,
                preserve_metadata: false,
                volume: None,
                selection: arka_domain::tasks::FileSelectionOptions::default(),
                docker_volume: None,
            },
            schedule: Schedule::Interval(
                ScheduleInterval::new(Duration::from_secs(6 * 3600)).unwrap(),
            ),
            misfire: MisfirePolicy::RunOnce,
            retention: RetentionPolicy::basic(),
            options: BackupOptions::default(),
        },
        server,
        &[],
        now(),
    )
    .unwrap()
}

fn version(plan: &BackupPlan, run: RunId, file: &str) -> BackupVersion {
    BackupVersion::record(
        NewVersion {
            id: VersionId::new(),
            plan: plan.id(),
            server: plan.server_id(),
            run,
            kind: SourceKind::Database,
            created_at: now(),
            file: RepositoryPath::in_subdir(plan.repo_subdir(), file).unwrap(),
            original_size: ByteSize::new(1_381_000_000),
            stored_size: ByteSize::new(212_000_000),
            sha256: Sha256::new("9f2c".repeat(16)).unwrap(),
            contents: ContentsSummary::Database {
                tables: 42,
                rows: 1_830_211,
                excluded_data: vec!["logs".into()],
                server_version: Some("8.4.3".into()),
                breakdown: vec![
                    ContentsItem::new("orders", ByteSize::new(1_000_000_000), Some(1_240_000)),
                    ContentsItem::new("40 más", ByteSize::new(381_000_000), None),
                ],
            },
            warnings: 2,
            dedup: None,
        },
        now(),
    )
}

// --- Servers ---------------------------------------------------------------------------------

#[tokio::test]
async fn server_round_trip_with_every_access() {
    let r = repos().await;
    let mut s = server("web-01", every_access());
    s.change_health(ServerHealth::Degraded, now());
    r.servers.save(&mut s).await.unwrap();
    assert_eq!(
        s.version(),
        1,
        "the caller keeps the saved copy at version + 1"
    );
    let loaded = r.servers.get(s.id()).await.unwrap().unwrap();
    assert_eq!(loaded, s);
    assert_eq!(r.servers.list().await.unwrap(), vec![s.clone()]);
    assert_eq!(
        r.event_names().await,
        vec!["ServerRegistered", "ServerHealthChanged"]
    );
    // The caller can keep mutating and saving the same instance.
    s.update_details(
        ServerName::new("web-01b").unwrap(),
        Host::parse("web.example.com").unwrap(),
        vec![],
        now(),
    );
    r.servers.save(&mut s).await.unwrap();
    assert_eq!(s.version(), 2);
    assert_eq!(r.servers.get(s.id()).await.unwrap().unwrap(), s);
}

#[tokio::test]
async fn server_names_are_case_insensitive() {
    let r = repos().await;
    let mut s = server("Ñandú-01", vec![mysql_access()]);
    r.servers.save(&mut s).await.unwrap();
    let found = r
        .servers
        .find_by_name(&ServerName::new("ñANDÚ-01").unwrap())
        .await
        .unwrap();
    assert_eq!(found.map(|f| f.id()), Some(s.id()));
    assert!(
        r.servers
            .find_by_name(&ServerName::new("other").unwrap())
            .await
            .unwrap()
            .is_none()
    );
    // The unique index catches a race that the handler check missed.
    let mut twin = server("ñandú-01", vec![mysql_access()]);
    let err = r.servers.save(&mut twin).await.unwrap_err();
    assert!(matches!(
        err,
        RepoError::Conflict {
            entity: "server",
            ..
        }
    ));
}

#[tokio::test]
async fn optimistic_concurrency_rejects_stale_copies() {
    let r = repos().await;
    let mut s = server("web-01", vec![mysql_access()]);
    r.servers.save(&mut s).await.unwrap();
    let mut a = r.servers.get(s.id()).await.unwrap().unwrap();
    let mut b = r.servers.get(s.id()).await.unwrap().unwrap();
    a.change_health(ServerHealth::Online, now());
    r.servers.save(&mut a).await.unwrap();
    let before = r.events().await.len();
    b.change_health(ServerHealth::Offline, now());
    let err = r.servers.save(&mut b).await.unwrap_err();
    assert_eq!(
        err,
        RepoError::Conflict {
            entity: "server",
            id: s.id().to_string()
        }
    );
    assert_eq!(
        r.events().await.len(),
        before,
        "no events of a rejected save"
    );
    assert_eq!(
        r.servers.get(s.id()).await.unwrap().unwrap().health(),
        ServerHealth::Online
    );
    // A "new" aggregate whose id already exists is also a conflict.
    let mut fresh = Server::restore(arka_domain::inventory::ServerParts {
        id: s.id(),
        name: ServerName::new("dup").unwrap(),
        host: Host::localhost(),
        accesses: vec![Access::local()],
        tags: vec![],
        group: None,
        appearance: Appearance::default(),
        health: ServerHealth::Unknown,
        version: 0,
        bandwidth: None,
    });
    assert!(matches!(
        r.servers.save(&mut fresh).await,
        Err(RepoError::Conflict { .. })
    ));
    // Unknown id at version > 0.
    let mut ghost = r.servers.get(s.id()).await.unwrap().unwrap();
    r.servers.delete(&mut ghost).await.unwrap();
    assert!(matches!(
        r.servers.save(&mut a).await,
        Err(RepoError::Conflict { .. })
    ));
}

#[tokio::test]
async fn delete_removes_the_row_and_stores_the_events() {
    let r = repos().await;
    let mut s = server("web-01", vec![mysql_access()]);
    r.servers.save(&mut s).await.unwrap();
    s.remove(0, now()).unwrap();
    r.servers.delete(&mut s).await.unwrap();
    assert!(r.servers.get(s.id()).await.unwrap().is_none());
    assert_eq!(
        r.event_names().await,
        vec!["ServerRegistered", "ServerRemoved"]
    );
}

// --- Plans -----------------------------------------------------------------------------------

#[tokio::test]
async fn plan_round_trip_soft_delete_and_subdirs() {
    let r = repos().await;
    let mut s = server("web-01", vec![mysql_access(), sftp_access(None)]);
    r.servers.save(&mut s).await.unwrap();
    let mut db = db_plan(&s, &[]);
    let mut files = files_plan(&s, "Web", "/var/www");
    r.plans.save(&mut db).await.unwrap();
    r.plans.save(&mut files).await.unwrap();
    assert_eq!(r.plans.get(db.id()).await.unwrap().unwrap(), db);
    assert_eq!(r.plans.get(files.id()).await.unwrap().unwrap(), files);
    // The scripts and the run conditions are kept too (SDD §10.12, §10.13).
    use arka_domain::tasks::{HookCommand, HookFailurePolicy, HookStage, PlanHooks, RunConditions};
    files
        .change_options(
            options()
                .with_hooks(PlanHooks {
                    before: Some(
                        HookCommand::new(
                            HookStage::Before,
                            "/usr/local/bin/maintenance",
                            vec!["on".into(), "{plan}".into()],
                            Duration::from_secs(90),
                            HookFailurePolicy::AbortRun,
                        )
                        .unwrap(),
                    ),
                    after: Some(
                        HookCommand::new(
                            HookStage::After,
                            "true",
                            vec!["{outcome}".into()],
                            Duration::from_secs(5),
                            HookFailurePolicy::WarnAndContinue,
                        )
                        .unwrap(),
                    ),
                })
                .with_conditions(Some(
                    RunConditions::new(true, true, vec!["Oficina".into()]).unwrap(),
                )),
            now(),
        )
        .unwrap();
    r.plans.save(&mut files).await.unwrap();
    assert_eq!(r.plans.get(files.id()).await.unwrap().unwrap(), files);
    assert_eq!(r.plans.list().await.unwrap().len(), 2);
    assert_eq!(r.plans.list_by_server(s.id()).await.unwrap().len(), 2);
    let found = r
        .plans
        .find_by_name(s.id(), &PlanName::new("tienda").unwrap())
        .await
        .unwrap();
    assert_eq!(found.map(|p| p.id()), Some(db.id()));

    db.delete(now()).unwrap();
    r.plans.save(&mut db).await.unwrap();
    let deleted = r.plans.get(db.id()).await.unwrap().unwrap();
    assert!(deleted.is_deleted(), "get also returns deleted plans");
    assert_eq!(r.plans.list().await.unwrap(), vec![files.clone()]);
    assert!(
        r.plans
            .find_by_name(s.id(), &PlanName::new("Tienda").unwrap())
            .await
            .unwrap()
            .is_none()
    );
    let mut taken: Vec<String> = r
        .plans
        .taken_subdirs()
        .await
        .unwrap()
        .iter()
        .map(|d| d.as_str().to_owned())
        .collect();
    taken.sort();
    assert_eq!(taken, vec!["web-01/db-shop", "web-01/files-var-www"]);

    // The name of a deleted plan can be reused.
    let mut again = db_plan(&s, &r.plans.taken_subdirs().await.unwrap());
    r.plans.save(&mut again).await.unwrap();
    assert_eq!(again.repo_subdir().as_str(), "web-01/db-shop-2");

    // Stale copy.
    let mut stale = r.plans.get(files.id()).await.unwrap().unwrap();
    files.disable(now()).unwrap();
    r.plans.save(&mut files).await.unwrap();
    stale.disable(now()).unwrap();
    assert!(matches!(
        r.plans.save(&mut stale).await,
        Err(RepoError::Conflict { entity: "plan", .. })
    ));
}

// --- Runs ------------------------------------------------------------------------------------

#[tokio::test]
async fn run_round_trip_with_phases_errors_and_triggers() {
    let r = repos().await;
    let s = server("web-01", vec![mysql_access()]);
    let plan = db_plan(&s, &[]);
    let snapshot = PlanSnapshot::capture(&plan, &s).unwrap();
    let mut run = BackupRun::queue(
        RunId::new(),
        snapshot.clone(),
        RunTrigger::Scheduled { fire_time: now() },
        now(),
    );
    r.runs.save(&mut run).await.unwrap();
    assert_eq!(r.runs.get(run.id()).await.unwrap().unwrap(), run);
    assert_eq!(
        r.runs.find_active_by_plan(plan.id()).await.unwrap(),
        Some(run.clone())
    );

    run.start(now()).unwrap();
    run.begin_phase(RunPhase::Preparing, now()).unwrap();
    run.complete_phase(RunPhase::Preparing, ByteSize::new(10), 0, now())
        .unwrap();
    run.begin_phase(RunPhase::Extracting, now()).unwrap();
    run.fail_transient(
        RunError::transient(ErrorCode::new("Network").unwrap(), "Conexión perdida"),
        now(),
    )
    .unwrap();
    r.runs.save(&mut run).await.unwrap();
    let loaded = r.runs.get(run.id()).await.unwrap().unwrap();
    assert_eq!(loaded, run);
    assert_eq!(loaded.state(), RunState::Retrying);
    assert_eq!(loaded.phases().len(), 2);

    run.retry(now()).unwrap();
    run.begin_phase(RunPhase::Preparing, now()).unwrap();
    run.fail(
        RunError::permanent(ErrorCode::new("AuthFailed").unwrap(), "Credenciales"),
        now(),
    )
    .unwrap();
    r.runs.save(&mut run).await.unwrap();
    assert_eq!(r.runs.get(run.id()).await.unwrap().unwrap(), run);
    assert!(
        r.runs
            .find_active_by_plan(plan.id())
            .await
            .unwrap()
            .is_none()
    );

    let mut retry = BackupRun::queue(
        RunId::new(),
        snapshot.clone(),
        RunTrigger::Retry { of: run.id() },
        now(),
    );
    r.runs.save(&mut retry).await.unwrap();
    let mut skipped = BackupRun::queue(RunId::new(), snapshot, RunTrigger::Manual, now());
    skipped.skip(SkipReason::AlreadyRunning, now()).unwrap();
    r.runs.save(&mut skipped).await.unwrap();
    assert_eq!(r.runs.get(skipped.id()).await.unwrap().unwrap(), skipped);
    assert_eq!(r.runs.list_active().await.unwrap(), vec![retry]);
    assert_eq!(
        r.event_names().await,
        vec![
            "RunQueued",
            "RunStarted",
            "RunPhaseStarted",
            "RunPhaseCompleted",
            "RunPhaseStarted",
            "RunRetrying",
            "RunStarted",
            "RunPhaseStarted",
            "RunFailed",
            "RunQueued",
            "RunQueued",
            "RunSkipped",
        ]
    );
}

// --- Versions --------------------------------------------------------------------------------

#[tokio::test]
async fn dedup_versions_bandwidth_and_backup_mode_round_trip() {
    let r = repos().await;
    let mut s = server("web-01", vec![mysql_access(), sftp_access(None)]);
    s.set_bandwidth(Some(ServerBandwidth::new(office_hours(), true)), now());
    r.servers.save(&mut s).await.unwrap();
    assert_eq!(r.servers.get(s.id()).await.unwrap().unwrap(), s);

    let mut plan = files_plan(&s, "www", "/var/www");
    let dedup = BackupOptions::default()
        .with_format(
            VersionFormat::Dedup,
            Some(arka_domain::tasks::FullReadInterval::new(14).unwrap()),
        )
        .unwrap();
    plan.change_options(dedup, now()).unwrap();
    r.plans.save(&mut plan).await.unwrap();
    let loaded = r.plans.get(plan.id()).await.unwrap().unwrap();
    assert_eq!(loaded.options().format(), VersionFormat::Dedup);
    assert_eq!(loaded, plan);

    let mut v = BackupVersion::record(
        NewVersion {
            id: VersionId::new(),
            plan: plan.id(),
            server: s.id(),
            run: RunId::new(),
            kind: SourceKind::Files,
            created_at: now(),
            file: RepositoryPath::in_subdir(plan.repo_subdir(), "2026-11-26_031500.tree.zst")
                .unwrap(),
            original_size: ByteSize::ZERO,
            stored_size: ByteSize::ZERO,
            sha256: Sha256::new("9f2c".repeat(16)).unwrap(),
            contents: ContentsSummary::Files {
                files: 100,
                directories: 3,
                breakdown: vec![],
            },
            warnings: 0,
            dedup: Some(dedup_stats(VersionId::new())),
        },
        now(),
    );
    r.versions.save(&mut v).await.unwrap();
    let loaded = r.versions.get(v.id()).await.unwrap().unwrap();
    assert_eq!(loaded.format(), VersionFormat::Dedup);
    assert_eq!(loaded, v);
    let names = r.event_names().await;
    for name in [
        "ServerBandwidthChanged",
        "PlanFormatChanged",
        "VersionRecorded",
    ] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }
}

#[tokio::test]
async fn version_round_trip_and_history() {
    let r = repos().await;
    let s = server("web-01", vec![mysql_access()]);
    let plan = db_plan(&s, &[]);
    let mut pinned = version(&plan, RunId::new(), "2026-11-26_031500.zip");
    pinned.pin(now()).unwrap();
    r.versions.save(&mut pinned).await.unwrap();
    let mut deleted = version(&plan, RunId::new(), "2026-11-19_031500.zip");
    r.versions.save(&mut deleted).await.unwrap();
    deleted
        .delete(
            DeletionReason::Retention {
                rule: RetentionRule::KeepRules,
            },
            now(),
        )
        .unwrap();
    r.versions.save(&mut deleted).await.unwrap();
    assert_eq!(r.versions.get(pinned.id()).await.unwrap().unwrap(), pinned);
    assert_eq!(
        r.versions.get(deleted.id()).await.unwrap().unwrap(),
        deleted
    );
    assert_eq!(r.versions.list_by_plan(plan.id()).await.unwrap().len(), 2);
    assert!(
        r.versions
            .list_by_plan(PlanId::new())
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        r.event_names().await,
        vec![
            "VersionRecorded",
            "VersionPinned",
            "VersionRecorded",
            // Deleting a version deletes its copy in Este Mac first (SDD §6.11).
            "VersionCopyDeleted",
            "VersionDeleted"
        ]
    );
}

#[tokio::test]
async fn versions_filtered_by_destination_and_format() {
    use arka_domain::shared::{DestinationId, VersionFormat};
    use arka_domain::storage::THIS_MAC_DESTINATION;
    use arka_domain::tasks::TargetRole;

    let r = repos().await;
    let s = server("web-01", vec![mysql_access()]);
    let plan = db_plan(&s, &[]);
    let usb = DestinationId::new();
    let sha = Sha256::new("ab".repeat(32)).unwrap();

    // One version in Este Mac with a copy in the USB stick.
    let mut copied = version(&plan, RunId::new(), "2026-11-26_031500.zip");
    copied
        .copy_stored(
            usb,
            TargetRole::Copy,
            (ByteSize::new(10), sha.clone()),
            now(),
        )
        .unwrap();
    r.versions.save(&mut copied).await.unwrap();

    // One only in Este Mac and one deleted (its copy stays, its version does not count).
    let mut here = version(&plan, RunId::new(), "2026-11-25_031500.zip");
    r.versions.save(&mut here).await.unwrap();
    let mut deleted = version(&plan, RunId::new(), "2026-11-24_031500.zip");
    r.versions.save(&mut deleted).await.unwrap();
    deleted
        .delete(
            DeletionReason::Retention {
                rule: RetentionRule::KeepRules,
            },
            now(),
        )
        .unwrap();
    r.versions.save(&mut deleted).await.unwrap();

    let mut usb_ids: Vec<_> = r
        .versions
        .list_by_destination(usb)
        .await
        .unwrap()
        .into_iter()
        .map(|v| v.id())
        .collect();
    usb_ids.sort();
    assert_eq!(
        usb_ids,
        vec![copied.id()],
        "only its copy, never deleted ones"
    );
    assert_eq!(
        r.versions
            .list_by_destination(THIS_MAC_DESTINATION)
            .await
            .unwrap()
            .len(),
        2
    );
    assert!(!r.versions.has_dedup_versions(usb).await.unwrap());

    // A deduplicated version with a copy there: the cheap check says yes.
    let stats = DedupStats::new(DedupStatsParts {
        logical_bytes: ByteSize::new(4000),
        new_raw_bytes: ByteSize::new(1000),
        new_stored_bytes: ByteSize::new(1000),
        reused_bytes: ByteSize::new(3000),
        files_read: 1,
        files_reused: 0,
        chunks_total: 4,
        chunks_new: 1,
        key: DedupKeyId::from_bytes([4; 8]),
        parent: None,
    })
    .unwrap();
    let mut dedup = BackupVersion::record_delivered(
        NewVersion {
            id: VersionId::new(),
            plan: plan.id(),
            server: plan.server_id(),
            run: RunId::new(),
            kind: SourceKind::Database,
            created_at: now(),
            file: RepositoryPath::in_subdir(plan.repo_subdir(), "v.tree.zst").unwrap(),
            original_size: ByteSize::new(4000),
            stored_size: ByteSize::new(1000),
            sha256: sha.clone(),
            contents: ContentsSummary::Files {
                files: 1,
                directories: 0,
                breakdown: vec![],
            },
            warnings: 0,
            dedup: Some(stats),
        },
        usb,
        (ByteSize::new(500), sha),
        now(),
    );
    r.versions.save(&mut dedup).await.unwrap();
    assert_eq!(dedup.format(), VersionFormat::Dedup);
    assert!(r.versions.has_dedup_versions(usb).await.unwrap());
    assert!(
        !r.versions
            .has_dedup_versions(THIS_MAC_DESTINATION)
            .await
            .unwrap()
    );
}

// --- Atomicity -------------------------------------------------------------------------------

fn boxed<'a>(
    f: impl std::future::Future<Output = Result<ErasedOutput, AppError>> + Send + 'a,
) -> BoxFuture<'a, Result<ErasedOutput, AppError>> {
    Box::pin(f)
}

#[tokio::test]
async fn a_failed_command_leaves_neither_aggregates_nor_events() {
    let r = repos().await;
    let scope = SqliteTransactionScope::new(r.db.clone());
    let mut s = server("web-01", vec![mysql_access()]);
    let id = s.id();
    let err = scope
        .run(boxed(async {
            r.servers.save(&mut s).await?;
            // Read-your-writes inside the transaction.
            assert!(r.servers.get(id).await?.is_some());
            let mut plan = db_plan(&s, &[]);
            r.plans.save(&mut plan).await?;
            Err(AppError::Internal("boom".into()))
        }))
        .await
        .err()
        .unwrap();
    assert_eq!(err, AppError::Internal("boom".into()));
    assert!(r.servers.get(id).await.unwrap().is_none());
    assert!(r.plans.list().await.unwrap().is_empty());
    assert!(r.events().await.is_empty(), "no events either");
    assert_eq!(r.outbox.last_id().await.unwrap(), 0);

    // The same work committed.
    let mut s = server("web-01", vec![mysql_access()]);
    scope
        .run(boxed(async {
            r.servers.save(&mut s).await?;
            Ok(Box::new(()) as ErasedOutput)
        }))
        .await
        .unwrap();
    assert!(r.servers.get(s.id()).await.unwrap().is_some());
    assert_eq!(r.event_names().await, vec!["ServerRegistered"]);
}

#[tokio::test]
async fn a_failed_save_inside_a_transaction_only_undoes_itself() {
    let r = repos().await;
    let mut taken = server("taken", vec![mysql_access()]);
    r.servers.save(&mut taken).await.unwrap();
    let scope = SqliteTransactionScope::new(r.db.clone());
    let mut ok = server("web-01", vec![mysql_access()]);
    let mut clash = server("TAKEN", vec![mysql_access()]);
    scope
        .run(boxed(async {
            r.servers.save(&mut ok).await?;
            // The handler swallows the error: the savepoint is rolled back, the rest commits.
            assert!(r.servers.save(&mut clash).await.is_err());
            Ok(Box::new(()) as ErasedOutput)
        }))
        .await
        .unwrap();
    assert!(r.servers.get(ok.id()).await.unwrap().is_some());
    assert!(r.servers.get(clash.id()).await.unwrap().is_none());
    assert_eq!(
        r.event_names().await,
        vec!["ServerRegistered", "ServerRegistered"],
        "only the events of the successful saves"
    );
}

// --- Outbox ----------------------------------------------------------------------------------

fn dedup_stats(parent: VersionId) -> DedupStats {
    DedupStats::new(DedupStatsParts {
        logical_bytes: ByteSize::new(1000),
        new_raw_bytes: ByteSize::new(10),
        new_stored_bytes: ByteSize::new(5),
        reused_bytes: ByteSize::new(990),
        files_read: 1,
        files_reused: 99,
        chunks_total: 12,
        chunks_new: 1,
        key: DedupKeyId::from_bytes([0x32; 8]),
        parent: Some(parent),
    })
    .unwrap()
}

/// 2 MB/s of upload on weekdays from 9 to 18 h.
fn office_hours() -> BandwidthPolicy {
    let window = BandwidthWindow::new(
        DaySet::WEEKDAYS,
        Time::new(9, 0, 0, 0).unwrap(),
        Time::new(18, 0, 0, 0).unwrap(),
        Some(RateLimit::new(2_000_000).unwrap()),
        None,
    )
    .unwrap();
    BandwidthPolicy::new(None, None, vec![window]).unwrap()
}

fn all_events() -> Vec<DomainEvent> {
    let (s, p, run, v) = (
        ServerId::new(),
        PlanId::new(),
        RunId::new(),
        VersionId::new(),
    );
    let at = now();
    let g = ServerGroupId::new();
    let error = RunError::transient(ErrorCode::new("Timeout").unwrap(), "Tiempo agotado");
    vec![
        DomainEvent::ServerRegistered {
            server_id: s,
            name: ServerName::new("web-01").unwrap(),
            host: Host::parse("::1").unwrap(),
            accesses: vec![AccessKind::MySql, AccessKind::Local],
            occurred_at: at,
        },
        DomainEvent::ServerUpdated {
            server_id: s,
            name: ServerName::new("web-02").unwrap(),
            host: Host::parse("web.example.com").unwrap(),
            occurred_at: at,
        },
        DomainEvent::AccessAdded {
            server_id: s,
            access: AccessKind::Sftp,
            occurred_at: at,
        },
        DomainEvent::AccessRemoved {
            server_id: s,
            access: AccessKind::Ftp,
            occurred_at: at,
        },
        DomainEvent::ServerHealthChanged {
            server_id: s,
            previous: ServerHealth::Unknown,
            current: ServerHealth::Offline,
            occurred_at: at,
        },
        DomainEvent::ServerRemoved {
            server_id: s,
            occurred_at: at,
        },
        DomainEvent::ServerGroupCreated {
            group_id: g,
            name: ServerGroupName::new("Producción").unwrap(),
            color: Some(IdentityColor::Palette(PaletteColor::Identity3)),
            occurred_at: at,
        },
        DomainEvent::ServerGroupRenamed {
            group_id: g,
            previous: ServerGroupName::new("Producción").unwrap(),
            name: ServerGroupName::new("Prod").unwrap(),
            occurred_at: at,
        },
        DomainEvent::ServerGroupAppearanceChanged {
            group_id: g,
            previous: Appearance::colored(IdentityColor::Palette(PaletteColor::Identity3)),
            appearance: Appearance::new(
                IdentityColor::custom(222).ok(),
                Some(IconRef::Library(IconKey::new("store").unwrap())),
            ),
            occurred_at: at,
        },
        DomainEvent::ServerAppearanceChanged {
            server_id: s,
            previous: Appearance::default(),
            appearance: Appearance::new(None, Some(IconRef::Image(ImageId::new()))),
            occurred_at: at,
        },
        DomainEvent::ServerGroupsReordered {
            order: vec![g, ServerGroupId::new()],
            occurred_at: at,
        },
        DomainEvent::ServerMovedToGroup {
            server_id: s,
            from: None,
            to: Some(g),
            occurred_at: at,
        },
        DomainEvent::ServerMovedToGroup {
            server_id: s,
            from: Some(g),
            to: None,
            occurred_at: at,
        },
        DomainEvent::ServerGroupDeleted {
            group_id: g,
            name: ServerGroupName::new("Prod").unwrap(),
            occurred_at: at,
        },
        DomainEvent::PlanCreated {
            plan_id: p,
            server_id: s,
            name: PlanName::new("shop").unwrap(),
            kind: SourceKind::Files,
            occurred_at: at,
        },
        DomainEvent::PlanUpdated {
            plan_id: p,
            server_id: s,
            occurred_at: at,
        },
        DomainEvent::PlanEnabled {
            plan_id: p,
            server_id: s,
            occurred_at: at,
        },
        DomainEvent::PlanDisabled {
            plan_id: p,
            server_id: s,
            occurred_at: at,
        },
        DomainEvent::PlanDeleted {
            plan_id: p,
            server_id: s,
            occurred_at: at,
        },
        DomainEvent::RetentionChanged {
            plan_id: p,
            server_id: s,
            previous: RetentionPolicy::basic(),
            current: RetentionPolicy::limited_space(),
            occurred_at: at,
        },
        DomainEvent::RetentionQuotaExceeded {
            plan_id: p,
            server_id: s,
            kept_size: ByteSize::new(30),
            limit: ByteSize::new(20),
            occurred_at: at,
        },
        DomainEvent::RunQueued {
            run_id: run,
            plan_id: p,
            server_id: s,
            trigger: RunTrigger::Retry { of: RunId::new() },
            occurred_at: at,
        },
        DomainEvent::RunStarted {
            run_id: run,
            plan_id: p,
            server_id: s,
            attempt: 2,
            occurred_at: at,
        },
        DomainEvent::RunPhaseStarted {
            run_id: run,
            plan_id: p,
            server_id: s,
            phase: RunPhase::Verifying,
            attempt: 2,
            occurred_at: at,
        },
        DomainEvent::RunPhaseCompleted {
            run_id: run,
            plan_id: p,
            server_id: s,
            phase: RunPhase::Verifying,
            attempt: 2,
            bytes: ByteSize::new(99),
            items: 3,
            occurred_at: at,
        },
        DomainEvent::RunRetrying {
            run_id: run,
            plan_id: p,
            server_id: s,
            attempt: 1,
            error: error.clone(),
            occurred_at: at,
        },
        DomainEvent::RunCancellationRequested {
            run_id: run,
            plan_id: p,
            server_id: s,
            occurred_at: at,
        },
        DomainEvent::RunSucceeded {
            run_id: run,
            plan_id: p,
            server_id: s,
            version_id: v,
            occurred_at: at,
        },
        DomainEvent::RunFailed {
            run_id: run,
            plan_id: p,
            server_id: s,
            error,
            occurred_at: at,
        },
        DomainEvent::RunCancelled {
            run_id: run,
            plan_id: p,
            server_id: s,
            occurred_at: at,
        },
        DomainEvent::RunSkipped {
            run_id: run,
            plan_id: p,
            server_id: s,
            reason: SkipReason::AlreadyRunning,
            occurred_at: at,
        },
        DomainEvent::VersionRecorded {
            version_id: v,
            plan_id: p,
            server_id: s,
            run_id: run,
            file: RepositoryPath::new("web-01/db-shop/a.zip").unwrap(),
            stored_size: ByteSize::new(5),
            format: VersionFormat::Zip,
            dedup: None,
            occurred_at: at,
        },
        DomainEvent::VersionRecorded {
            version_id: v,
            plan_id: p,
            server_id: s,
            run_id: run,
            file: RepositoryPath::new("web-01/files-www/a.tree.zst").unwrap(),
            stored_size: ByteSize::new(5),
            format: VersionFormat::Dedup,
            dedup: Some(dedup_stats(v)),
            occurred_at: at,
        },
        DomainEvent::PlanFormatChanged {
            plan_id: p,
            server_id: s,
            from: VersionFormat::Zip,
            to: VersionFormat::Dedup,
            occurred_at: at,
        },
        DomainEvent::ServerBandwidthChanged {
            server_id: s,
            from: None,
            to: Some(ServerBandwidth::new(office_hours(), true)),
            occurred_at: at,
        },
        DomainEvent::VersionPinned {
            version_id: v,
            plan_id: p,
            occurred_at: at,
        },
        DomainEvent::VersionUnpinned {
            version_id: v,
            plan_id: p,
            occurred_at: at,
        },
        DomainEvent::VersionDeleted {
            version_id: v,
            plan_id: p,
            reason: DeletionReason::Retention {
                rule: RetentionRule::MaxTotalSize,
            },
            occurred_at: at,
        },
        DomainEvent::VersionVerified {
            version_id: v,
            plan_id: p,
            occurred_at: at,
        },
        DomainEvent::VersionCorruptDetected {
            version_id: v,
            plan_id: p,
            occurred_at: at,
        },
        DomainEvent::VersionMissingDetected {
            version_id: v,
            plan_id: p,
            occurred_at: at,
        },
    ]
}

#[tokio::test]
async fn every_event_round_trips_through_the_outbox_in_order() {
    let r = repos().await;
    let events = all_events();
    // One of each variant, plus both directions of `ServerMovedToGroup` and a zip and a
    // deduplicated `VersionRecorded`.
    assert_eq!(events.len(), 41, "one of each variant");
    r.outbox.append(events[..10].to_vec()).await.unwrap();
    r.outbox.append(events[10..].to_vec()).await.unwrap();
    r.outbox.append(vec![]).await.unwrap();
    let stored = r.outbox.events_after(0, 1_000).await.unwrap();
    assert_eq!(stored.events.len(), 41);
    let ids: Vec<u64> = stored.events.iter().map(|e| e.id).collect();
    assert!(ids.windows(2).all(|w| w[0] < w[1]), "monotonic ids");
    assert_eq!(r.events().await, events);
    let tail = r.outbox.events_after(ids[38], 10).await.unwrap();
    assert_eq!(tail.events.len(), 2);
    assert_eq!(tail.last_id, Some(ids[40]));
    assert_eq!(r.outbox.pending(5).await.unwrap().events.len(), 5);
    r.outbox.mark_dispatched(ids[4]).await.unwrap();
    assert_eq!(r.outbox.pending(100).await.unwrap().events.len(), 36);
}

// --- Settings --------------------------------------------------------------------------------

#[tokio::test]
async fn settings_default_and_round_trip() {
    let r = repos().await;
    let repo = SqliteSettingsRepository::new(r.db.clone(), PathBuf::from("/Users/x/ArkaBackups"));
    let defaults = repo.get().await.unwrap();
    assert_eq!(
        defaults,
        Settings::with_root(PathBuf::from("/Users/x/ArkaBackups"))
    );
    let custom = Settings {
        repository_root: PathBuf::from("/Volumes/Backup SSD/Arka"),
        staging_dir: Some(PathBuf::from("/tmp/arka-staging")),
        max_concurrent_runs: 8,
        max_runs_per_server: 2,
        default_min_keep: NonZeroU32::new(3).unwrap(),
        // Operations (SDD §10.8).
        server_concurrency: std::collections::BTreeMap::from([(
            arka_domain::shared::ServerId::new(),
            4,
        )]),
        run_log_retention_days: 30,
        notifications: arka_application::ops::ports::NotificationPrefs {
            run_succeeded: true,
            low_space: false,
            ..Default::default()
        },
        webhook: Some(arka_domain::inventory::SecretRef::new("arka/settings/webhook-url").unwrap()),
        webhook_display: Some("https://hooks.example.com/…".into()),
        verification: arka_application::ops::ports::VerificationSchedule {
            enabled: false,
            every_days: 14,
            window_start_hour: 22,
            window_end_hour: 4,
        },
        // Space watch (SDD §10.9).
        space: arka_domain::ops::LowSpacePolicy::new(
            arka_domain::ops::SpaceThreshold::new(15, arka_domain::shared::ByteSize::new(10))
                .unwrap(),
            arka_domain::ops::SpaceThreshold::new(3, arka_domain::shared::ByteSize::ZERO).unwrap(),
        )
        .unwrap(),
        // Background (SDD §14.15).
        dock_icon: arka_application::background::ports::DockIcon::Always,
        open_window_at_login: true,
    };
    repo.save(&custom).await.unwrap();
    assert_eq!(repo.get().await.unwrap(), custom);
    let back = Settings {
        staging_dir: None,
        webhook: None,
        webhook_display: None,
        ..custom
    };
    repo.save(&back).await.unwrap();
    assert_eq!(repo.get().await.unwrap(), back);
    // The last verification pass is kept apart from the settings of the user.
    assert_eq!(repo.verification_last_pass().await.unwrap(), None);
    let at = arka_time::parse("2026-11-27T03:00:00Z").unwrap();
    repo.record_verification_pass(at).await.unwrap();
    assert_eq!(repo.verification_last_pass().await.unwrap(), Some(at));
    assert_eq!(repo.get().await.unwrap(), back);
}

/// Background (SDD §14.15): the pause of the scheduled copies survives a restart, expires once
/// and is not a setting of the user.
#[tokio::test]
async fn schedule_pause_survives_reopening_and_expires_once() {
    use arka_application::background::ports::{SchedulePause, SchedulePauseStore};
    use arka_infrastructure::persistence::SqliteBackgroundStore;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("arka.db");
    let at = |h| arka_time::utc_at(2026, 11, 27, h, 0, 0).unwrap();
    let pause = SchedulePause {
        since: at(12),
        until: Some(at(18)),
    };
    {
        let db = Database::open(&path).await.unwrap();
        let store = SqliteBackgroundStore::new(db.clone());
        assert_eq!(store.get().await.unwrap(), None);
        store.set(Some(pause)).await.unwrap();
        assert!(store.take_close_hint().await.unwrap(), "the first close");
        assert!(!store.take_close_hint().await.unwrap(), "only once");
        db.close().await;
    }
    let db = Database::open(&path).await.unwrap();
    let store = SqliteBackgroundStore::new(db.clone());
    assert_eq!(store.get().await.unwrap(), Some(pause), "after a restart");
    assert!(
        !store.take_close_hint().await.unwrap(),
        "after a restart too"
    );
    let settings = SqliteSettingsRepository::new(db.clone(), PathBuf::from("/x"));
    assert_eq!(
        settings.get().await.unwrap(),
        Settings::with_root(PathBuf::from("/x")),
        "neither is a setting"
    );
    assert_eq!(store.expire(at(17)).await.unwrap(), None);
    assert_eq!(store.expire(at(18)).await.unwrap(), Some(pause));
    assert_eq!(store.expire(at(19)).await.unwrap(), None, "once");
    assert_eq!(
        SqliteBackgroundStore::new(db.clone()).get().await.unwrap(),
        None,
        "cleared on disk"
    );
    let open = SchedulePause {
        since: at(12),
        until: None,
    };
    store.set(Some(open)).await.unwrap();
    assert_eq!(store.expire(at(23)).await.unwrap(), None);
    store.set(None).await.unwrap();
    assert_eq!(SqliteBackgroundStore::new(db).get().await.unwrap(), None);
}

#[tokio::test]
async fn data_survives_reopening_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("arka.db");
    let mut s = server("web-01", every_access());
    {
        let db = Database::open(&path).await.unwrap();
        SqliteServerRepository::new(db.clone())
            .save(&mut s)
            .await
            .unwrap();
        db.close().await;
    }
    let db = Database::open(&path).await.unwrap();
    let loaded = SqliteServerRepository::new(db).get(s.id()).await.unwrap();
    assert_eq!(loaded, Some(s));
}

#[tokio::test]
async fn the_update_preferences_survive_a_restart() {
    use arka_application::background::ports::{UpdatePreferences, UpdatePreferencesStore};
    use arka_infrastructure::persistence::SqliteBackgroundStore;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("arka.db");
    let prefs = UpdatePreferences {
        automatic: true,
        last_checked_at: Some(arka_time::utc_at(2026, 12, 31, 10, 0, 0).unwrap()),
        notified: Some("0.7.0".into()),
        installing: None,
        skipped: Some("0.6.5".into()),
    };
    {
        let db = Database::open(&path).await.unwrap();
        let store = SqliteBackgroundStore::new(db.clone());
        assert_eq!(
            store.update_preferences().await.unwrap(),
            UpdatePreferences::default()
        );
        store.set_update_preferences(&prefs).await.unwrap();
        db.close().await;
    }
    let store = SqliteBackgroundStore::new(Database::open(&path).await.unwrap());
    assert_eq!(store.update_preferences().await.unwrap(), prefs);
}
