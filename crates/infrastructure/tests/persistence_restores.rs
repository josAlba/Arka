//! Restores in SQLite (migration 0005): the job round-trips through `restores` with its
//! events in the outbox, the codec keeps every `Restore*` event, the history (`rm_restores`)
//! is projected and filtered by server, the activity log has the category `restore`, and a
//! rebuild gives the same history.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use arka_application::dto::{ActivityCategory, ActivityLevel, RestoreStateDto};
use arka_application::ports::{
    ActivityFilter, ActivityPageRequest, ActivityReader, PageRequest, RestoreReader,
    RestoreRepository, ServerRepository, VersionRepository,
};
use arka_application::testing::{mysql_access, sftp_access};
use arka_domain::catalog::{BackupVersion, ContentsSummary, NewVersion, RepositoryPath};
use arka_domain::execution::{ErrorCode, RunError};
use arka_domain::inventory::{AccessKind, Host, Server, ServerName};
use arka_domain::restore::{
    ConflictPolicy, DbRestoreMode, ItemOutcome, ItemState, NewRestoreItem, RestoreJob,
    RestorePhase, RestoreState, RestoreTarget,
};
use arka_domain::shared::{
    ByteSize, PlanId, RestoreId, RestoreItemId, RunId, ServerId, Sha256, VersionId,
};
use arka_domain::tasks::{DbName, Glob, RemotePath, SourceKind, TableFilter, TableName};
use arka_infrastructure::persistence::{
    Database, ProjectionRunner, SqliteActivityReader, SqliteOutbox, SqliteRestoreReader,
    SqliteRestoreRepository, SqliteServerRepository, SqliteVersionRepository,
};
use chrono::{DateTime, TimeZone, Utc};
use pretty_assertions::assert_eq;

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 26, 10, 0, 0).unwrap()
}

struct World {
    _dir: tempfile::TempDir,
    db: Database,
    restores: SqliteRestoreRepository,
    history: SqliteRestoreReader,
    runner: ProjectionRunner,
    activity: SqliteActivityReader,
}

async fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    World {
        restores: SqliteRestoreRepository::new(db.clone()),
        history: SqliteRestoreReader::new(db.clone()),
        runner: ProjectionRunner::standard(db.clone()),
        activity: SqliteActivityReader::new(db.clone()),
        db,
        _dir: dir,
    }
}

async fn server(db: &Database, name: &str) -> Server {
    let mut s = Server::register(
        ServerId::new(),
        ServerName::new(name).unwrap(),
        Host::parse("10.0.0.12").unwrap(),
        vec![mysql_access(), sftp_access(None)],
        vec![],
        t0(),
    )
    .unwrap();
    SqliteServerRepository::new(db.clone())
        .save(&mut s)
        .await
        .unwrap();
    s
}

async fn version(db: &Database, kind: SourceKind) -> BackupVersion {
    let mut v = BackupVersion::record(
        NewVersion {
            id: VersionId::new(),
            plan: PlanId::new(),
            server: ServerId::new(),
            run: RunId::new(),
            kind,
            created_at: t0(),
            file: RepositoryPath::new(format!(
                "web-01/x-{}/2026-11-26_031500.zip",
                VersionId::new()
            ))
            .unwrap(),
            original_size: ByteSize::new(100),
            stored_size: ByteSize::new(10),
            sha256: Sha256::new("a".repeat(64)).unwrap(),
            contents: ContentsSummary::Files {
                files: 1,
                directories: 0,
                breakdown: vec![],
            },
            warnings: 0,
            dedup: None,
        },
        t0(),
    );
    SqliteVersionRepository::new(db.clone())
        .save(&mut v)
        .await
        .unwrap();
    v
}

/// A database item (replace, only `orders`) and a files item (overwrite, a subset).
async fn job(w: &World, web: &Server) -> RestoreJob {
    let db_v = version(&w.db, SourceKind::Database).await;
    let files_v = version(&w.db, SourceKind::Files).await;
    let (db_plan, files_plan) = (PlanId::new(), PlanId::new());
    RestoreJob::queue(
        RestoreId::new(),
        vec![
            NewRestoreItem {
                id: RestoreItemId::new(),
                version: &db_v,
                target: RestoreTarget::Database {
                    server: web.id(),
                    access: AccessKind::MySql,
                    database: DbName::new("shop").unwrap(),
                    mode: DbRestoreMode::ReplaceExisting {
                        confirmed_name: DbName::new("shop").unwrap(),
                    },
                    tables: TableFilter::Only(vec![TableName::new("orders").unwrap()]),
                    file: None,
                },
                target_server: Some(web),
                resource_plan: Some(db_plan),
            },
            NewRestoreItem {
                id: RestoreItemId::new(),
                version: &files_v,
                target: RestoreTarget::ServerFiles {
                    server: web.id(),
                    access: AccessKind::Sftp,
                    root: RemotePath::new("/var/www").unwrap(),
                    conflict: ConflictPolicy::Overwrite,
                    subset: vec![Glob::new("src/**").unwrap()],
                },
                target_server: Some(web),
                resource_plan: Some(files_plan),
            },
        ],
        Some(t0()),
        true,
        t0(),
    )
    .unwrap()
}

#[tokio::test]
async fn jobs_round_trip_with_their_events() {
    let w = world().await;
    let web = server(&w.db, "web-01").await;
    let mut job = job(&w, &web).await;
    let id = job.id();
    w.restores.save(&mut job).await.unwrap();
    assert_eq!(w.restores.get(id).await.unwrap().unwrap(), job);
    assert_eq!(w.restores.list_active().await.unwrap().len(), 1);

    // Running, with phases, a safety backup, a failure and a success.
    let (a, b) = (job.items()[0].id(), job.items()[1].id());
    job.start(t0()).unwrap();
    job.record_safety_backup(vec![RunId::new()], vec![VersionId::new()], t0())
        .unwrap();
    for phase in [
        RestorePhase::Preparing,
        RestorePhase::Verifying,
        RestorePhase::Restoring,
        RestorePhase::Validating,
        RestorePhase::Cleanup,
    ] {
        job.begin_item_phase(a, phase, t0()).unwrap();
        job.complete_item_phase(a, phase, ByteSize::new(5), 2, t0())
            .unwrap();
    }
    job.add_item_warnings(a, 1).unwrap();
    job.succeed_item(
        a,
        ItemOutcome {
            items: 7,
            bytes: ByteSize::new(70),
            skipped: 0,
        },
        t0(),
    )
    .unwrap();
    job.begin_item_phase(b, RestorePhase::Preparing, t0())
        .unwrap();
    w.restores.save(&mut job).await.unwrap();
    let running = w.restores.get(id).await.unwrap().unwrap();
    assert_eq!(running, job);
    assert_eq!(
        running.items()[1].state(),
        &ItemState::Running(RestorePhase::Preparing)
    );
    let error = RunError::permanent(ErrorCode::new("PermissionDenied").unwrap(), "sin permiso");
    job.fail_item(b, error, t0()).unwrap();
    assert_eq!(job.finish(t0()).unwrap(), RestoreState::PartiallySucceeded);
    w.restores.save(&mut job).await.unwrap();
    assert_eq!(w.restores.get(id).await.unwrap().unwrap(), job);
    assert!(w.restores.list_active().await.unwrap().is_empty());

    // Every event went through the outbox codec and back.
    let pending = SqliteOutbox::new(w.db.clone()).pending(1000).await.unwrap();
    let names: Vec<&str> = pending.events.iter().map(|e| e.event.name()).collect();
    for name in [
        "RestoreQueued",
        "RestoreStarted",
        "RestoreSafetyBackupTaken",
        "RestoreItemStarted",
        "RestoreItemPhaseStarted",
        "RestoreItemPhaseCompleted",
        "RestoreItemSucceeded",
        "RestoreItemFailed",
        "RestorePartiallySucceeded",
    ] {
        assert!(names.contains(&name), "{name} missing: {names:?}");
    }
}

#[tokio::test]
async fn history_and_activity_are_projected_and_rebuilt() {
    let w = world().await;
    let web = server(&w.db, "web-01").await;
    let crm = server(&w.db, "crm-db").await;
    let mut first = job(&w, &web).await;
    w.restores.save(&mut first).await.unwrap();
    let mut second = job(&w, &crm).await;
    second.cancel(t0()).unwrap();
    w.restores.save(&mut second).await.unwrap();
    w.runner.catch_up().await.unwrap();

    let (rows, total) = w.history.list(None, PageRequest::first(10)).await.unwrap();
    assert_eq!(total, 2);
    let first_row = rows
        .iter()
        .find(|r| r.id == first.id().to_string())
        .unwrap();
    assert_eq!(first_row.state, RestoreStateDto::Queued);
    assert_eq!(first_row.servers[0].name, "web-01");
    assert_eq!(first_row.title, "BD shop + ficheros /var/www");
    assert_eq!(first_row.items, 2);
    assert!(first_row.point_in_time.is_some());
    let (only_crm, total) = w
        .history
        .list(Some(crm.id()), PageRequest::first(10))
        .await
        .unwrap();
    assert_eq!(total, 1);
    assert_eq!(only_crm[0].state, RestoreStateDto::Cancelled);
    assert_eq!(
        w.history.get(second.id()).await.unwrap().unwrap().id,
        second.id().to_string()
    );

    let restore_entries = w
        .activity
        .list_activity(
            &ActivityFilter {
                categories: vec![ActivityCategory::Restore],
                ..ActivityFilter::default()
            },
            ActivityPageRequest::first(50),
        )
        .await
        .unwrap()
        .items;
    let messages: Vec<&str> = restore_entries.iter().map(|e| e.message.as_str()).collect();
    assert!(
        messages.contains(&"Restauración en cola: BD shop + ficheros /var/www"),
        "{messages:?}"
    );
    assert!(
        messages.contains(&"Restauración cancelada: BD shop + ficheros /var/www"),
        "{messages:?}"
    );
    assert!(
        restore_entries
            .iter()
            .any(|e| e.level == ActivityLevel::Warn)
    );
    assert!(restore_entries.iter().all(|e| e.server_id.is_some()));

    // A rebuild gives the same history.
    let before = w.history.list(None, PageRequest::first(10)).await.unwrap();
    w.runner.rebuild().await.unwrap();
    assert_eq!(
        w.history.list(None, PageRequest::first(10)).await.unwrap(),
        before
    );
}
