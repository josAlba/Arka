//! `RestoreJob`: invariants of SDD §6.12 and its state machine.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use arka_domain::DomainError;
use arka_domain::DomainEvent;
use arka_domain::catalog::{BackupVersion, ContentsSummary, NewVersion, RepositoryPath};
use arka_domain::execution::{ErrorCode, PhaseOutcome, RunError};
use arka_domain::inventory::{
    Access, AccessKind, Host, Port, SecretRef, Server, ServerName, SshAuth, Username,
};
use arka_domain::restore::{
    ConflictPolicy, DbRestoreMode, ItemOutcome, ItemState, NewRestoreItem, RestoreEvent,
    RestoreJob, RestorePhase, RestoreState, RestoreTarget, SafetyBackup,
};
use arka_domain::shared::{
    ByteSize, PlanId, RestoreId, RestoreItemId, RunId, ServerId, Sha256, VersionId,
};
use arka_domain::tasks::{DbName, RemotePath, SourceKind, TableFilter, TableName};
use chrono::{DateTime, Utc};
use common::at;

fn now() -> DateTime<Utc> {
    at(2026, 11, 26, 10, 0)
}

fn server(accesses: Vec<Access>) -> Server {
    let mut s = Server::register(
        ServerId::new(),
        ServerName::new("web-01").unwrap(),
        Host::parse("10.0.0.12").unwrap(),
        accesses,
        vec![],
        now(),
    )
    .unwrap();
    s.pull_events();
    s
}

fn mysql() -> Access {
    Access::MySql {
        port: Port::MYSQL,
        user: Username::new("backup").unwrap(),
        secret: SecretRef::new("arka/web-01/mysql").unwrap(),
        tls: arka_domain::inventory::TlsMode::Preferred,
        tunnel: None,
        certificate: None,
    }
}

fn sftp() -> Access {
    Access::Sftp {
        port: Port::SSH,
        user: Username::new("deploy").unwrap(),
        auth: SshAuth::Password(SecretRef::new("arka/web-01/sftp").unwrap()),
        host_key: None,
        jump: None,
    }
}

fn version(kind: SourceKind) -> BackupVersion {
    let mut v = BackupVersion::record(
        NewVersion {
            id: VersionId::new(),
            plan: PlanId::new(),
            server: ServerId::new(),
            run: RunId::new(),
            kind,
            created_at: at(2026, 11, 26, 3, 15),
            file: RepositoryPath::new("web-01/db-shop/2026-11-26_031500.zip").unwrap(),
            original_size: ByteSize::new(100),
            stored_size: ByteSize::new(10),
            sha256: Sha256::new("0".repeat(64)).unwrap(),
            contents: ContentsSummary::Files {
                files: 1,
                directories: 0,
                breakdown: vec![],
            },
            warnings: 0,
            dedup: None,
        },
        now(),
    );
    v.pull_events();
    v
}

fn replace(server: &Server, name: &str, typed: &str) -> RestoreTarget {
    RestoreTarget::Database {
        server: server.id(),
        access: AccessKind::MySql,
        database: DbName::new(name).unwrap(),
        mode: DbRestoreMode::ReplaceExisting {
            confirmed_name: DbName::new(typed).unwrap(),
        },
        tables: TableFilter::All,
        file: None,
    }
}

fn create_new(server: &Server, name: &str) -> RestoreTarget {
    RestoreTarget::Database {
        server: server.id(),
        access: AccessKind::MySql,
        database: DbName::new(name).unwrap(),
        mode: DbRestoreMode::CreateNew,
        tables: TableFilter::Only(vec![TableName::new("orders").unwrap()]),
        file: None,
    }
}

fn server_files(server: &Server, root: &str, conflict: ConflictPolicy) -> RestoreTarget {
    RestoreTarget::ServerFiles {
        server: server.id(),
        access: AccessKind::Sftp,
        root: RemotePath::new(root).unwrap(),
        conflict,
        subset: vec![],
    }
}

fn item<'a>(
    version: &'a BackupVersion,
    target: RestoreTarget,
    server: Option<&'a Server>,
    plan: Option<PlanId>,
) -> NewRestoreItem<'a> {
    NewRestoreItem {
        id: RestoreItemId::new(),
        version,
        target,
        target_server: server,
        resource_plan: plan,
    }
}

fn restore_events(job: &mut RestoreJob) -> Vec<RestoreEvent> {
    job.pull_events()
        .into_iter()
        .map(|e| match e {
            DomainEvent::Restore(r) => r,
            other => panic!("unexpected {other:?}"),
        })
        .collect()
}

#[test]
fn queues_a_database_and_files_job_with_safety_backup() {
    let web = server(vec![mysql(), sftp()]);
    let (db_v, files_v) = (version(SourceKind::Database), version(SourceKind::Files));
    let (db_plan, files_plan) = (PlanId::new(), PlanId::new());
    let mut job = RestoreJob::queue(
        RestoreId::new(),
        vec![
            item(
                &db_v,
                replace(&web, "shop", "shop"),
                Some(&web),
                Some(db_plan),
            ),
            item(
                &files_v,
                server_files(&web, "/var/www", ConflictPolicy::Overwrite),
                Some(&web),
                Some(files_plan),
            ),
        ],
        Some(at(2026, 11, 26, 4, 0)),
        true,
        now(),
    )
    .unwrap();
    assert_eq!(job.state(), RestoreState::Queued);
    assert!(job.safety_backup().is_on());
    assert_eq!(job.safety_plans(), vec![db_plan, files_plan]);
    assert_eq!(job.servers(), vec![web.id()]);
    let events = restore_events(&mut job);
    assert!(matches!(
        events.as_slice(),
        [RestoreEvent::RestoreQueued { items: 2, .. }]
    ));
}

#[test]
fn safety_backup_is_off_when_nothing_is_replaced_or_asked() {
    let web = server(vec![mysql(), sftp()]);
    let files_v = version(SourceKind::Files);
    let db_v = version(SourceKind::Database);
    // KeepBoth and CreateNew destroy nothing.
    let job = RestoreJob::queue(
        RestoreId::new(),
        vec![
            item(
                &files_v,
                server_files(&web, "/var/www", ConflictPolicy::KeepBoth),
                Some(&web),
                Some(PlanId::new()),
            ),
            item(
                &db_v,
                create_new(&web, "shop_restaurada"),
                Some(&web),
                Some(PlanId::new()),
            ),
        ],
        None,
        true,
        now(),
    )
    .unwrap();
    assert_eq!(job.safety_backup(), &SafetyBackup::Off);
    // Replacing a resource without a plan: nothing to back up.
    let job = RestoreJob::queue(
        RestoreId::new(),
        vec![item(&db_v, replace(&web, "shop", "shop"), Some(&web), None)],
        None,
        true,
        now(),
    )
    .unwrap();
    assert!(!job.safety_backup().is_on());
    // Asked off.
    let job = RestoreJob::queue(
        RestoreId::new(),
        vec![item(
            &db_v,
            replace(&web, "shop", "shop"),
            Some(&web),
            Some(PlanId::new()),
        )],
        None,
        false,
        now(),
    )
    .unwrap();
    assert!(!job.safety_backup().is_on());
}

#[test]
fn invariants_reject_bad_requests() {
    let web = server(vec![mysql()]);
    let db_v = version(SourceKind::Database);
    let files_v = version(SourceKind::Files);
    let queue = |items| RestoreJob::queue(RestoreId::new(), items, None, true, now());

    assert!(matches!(
        queue(vec![]),
        Err(DomainError::InvalidValue { .. })
    ));
    // ReplaceExisting needs the typed name.
    assert_eq!(
        queue(vec![item(
            &db_v,
            replace(&web, "shop", "shoP"),
            Some(&web),
            None
        )])
        .unwrap_err(),
        DomainError::RestoreNotConfirmed("shop".into())
    );
    // Kind compatibility.
    assert!(matches!(
        queue(vec![item(
            &files_v,
            replace(&web, "shop", "shop"),
            Some(&web),
            None
        )]),
        Err(DomainError::IncompatibleRestoreTarget { .. })
    ));
    let local = RestoreTarget::LocalFolder {
        path: RemotePath::new("/Users/ana/restaurado").unwrap(),
        conflict: ConflictPolicy::Skip,
        subset: vec![],
    };
    assert!(matches!(
        queue(vec![item(&db_v, local.clone(), None, None)]),
        Err(DomainError::IncompatibleRestoreTarget { .. })
    ));
    assert!(queue(vec![item(&files_v, local, None, None)]).is_ok());
    // The access must exist on the server.
    assert_eq!(
        queue(vec![item(
            &files_v,
            server_files(&web, "/var/www", ConflictPolicy::Skip),
            Some(&web),
            None
        )])
        .unwrap_err(),
        DomainError::AccessNotFound("sftp")
    );
    // The server given must be the target's.
    let other = server(vec![mysql()]);
    assert_eq!(
        queue(vec![item(&db_v, create_new(&web, "x"), Some(&other), None)]).unwrap_err(),
        DomainError::ServerMismatch
    );
    assert!(queue(vec![item(&db_v, create_new(&web, "x"), None, None)]).is_err());
    // Two items to the same database.
    let db_v2 = version(SourceKind::Database);
    assert_eq!(
        queue(vec![
            item(&db_v, create_new(&web, "shop"), Some(&web), None),
            item(&db_v2, replace(&web, "shop", "shop"), Some(&web), None),
        ])
        .unwrap_err(),
        DomainError::OverlappingRestoreTargets
    );
}

#[test]
fn deleted_missing_and_corrupt_versions_cannot_be_restored() {
    let web = server(vec![mysql()]);
    for status in ["deleted", "missing", "corrupt"] {
        let mut v = version(SourceKind::Database);
        match status {
            "deleted" => v
                .delete(arka_domain::catalog::DeletionReason::Manual, now())
                .unwrap(),
            "missing" => v.mark_missing(now()).unwrap(),
            _ => v.mark_corrupt(now()).unwrap(),
        }
        let err = RestoreJob::queue(
            RestoreId::new(),
            vec![item(&v, create_new(&web, "x"), Some(&web), None)],
            None,
            false,
            now(),
        )
        .unwrap_err();
        assert_eq!(err, DomainError::VersionNotRestorable { status });
    }
}

fn single_job() -> (RestoreJob, arka_domain::shared::RestoreItemId) {
    let web = server(vec![mysql()]);
    let v = version(SourceKind::Database);
    let mut job = RestoreJob::queue(
        RestoreId::new(),
        vec![item(&v, create_new(&web, "shop2"), Some(&web), None)],
        None,
        false,
        now(),
    )
    .unwrap();
    job.pull_events();
    let id = job.items()[0].id();
    (job, id)
}

fn run_phases(
    job: &mut RestoreJob,
    item: arka_domain::shared::RestoreItemId,
    phases: &[RestorePhase],
) {
    for phase in phases {
        job.begin_item_phase(item, *phase, now()).unwrap();
        job.complete_item_phase(item, *phase, ByteSize::new(10), 1, now())
            .unwrap();
    }
}

#[test]
fn an_item_goes_through_its_phases_and_the_job_succeeds() {
    let (mut job, item) = single_job();
    assert!(
        job.begin_item_phase(item, RestorePhase::Preparing, now())
            .is_err(),
        "queued"
    );
    job.start(now()).unwrap();
    run_phases(
        &mut job,
        item,
        &[
            RestorePhase::Preparing,
            RestorePhase::Fetching,
            RestorePhase::Verifying,
            RestorePhase::Restoring,
            RestorePhase::Validating,
            RestorePhase::Cleanup,
        ],
    );
    // Phases only go forward.
    assert!(
        job.begin_item_phase(item, RestorePhase::Restoring, now())
            .is_err()
    );
    job.add_item_warnings(item, 2).unwrap();
    job.succeed_item(
        item,
        ItemOutcome {
            items: 42,
            bytes: ByteSize::new(1000),
            skipped: 0,
        },
        now(),
    )
    .unwrap();
    assert_eq!(job.finish(now()).unwrap(), RestoreState::Succeeded);
    assert_eq!(job.items()[0].warnings(), 2);
    assert_eq!(job.items()[0].outcome().items, 42);
    let names: Vec<&str> = restore_events(&mut job)
        .iter()
        .map(RestoreEvent::name)
        .collect();
    assert_eq!(names.first(), Some(&"RestoreStarted"));
    assert_eq!(names.get(1), Some(&"RestoreItemStarted"));
    assert!(names.contains(&"RestoreItemPhaseCompleted"));
    assert_eq!(names.iter().rev().nth(1), Some(&"RestoreItemSucceeded"));
    assert_eq!(names.last(), Some(&"RestoreSucceeded"));
}

#[test]
fn an_item_cannot_succeed_without_verifying_and_validating() {
    let (mut job, item) = single_job();
    job.start(now()).unwrap();
    run_phases(
        &mut job,
        item,
        &[RestorePhase::Preparing, RestorePhase::Restoring],
    );
    assert_eq!(
        job.succeed_item(item, ItemOutcome::default(), now()),
        Err(DomainError::PhaseNotCompleted("verifying"))
    );
    // An open phase blocks the next one.
    let (mut job, item) = single_job();
    job.start(now()).unwrap();
    job.begin_item_phase(item, RestorePhase::Preparing, now())
        .unwrap();
    assert!(
        job.begin_item_phase(item, RestorePhase::Fetching, now())
            .is_err()
    );
    assert!(job.finish(now()).is_err(), "items still running");
}

#[test]
fn failures_give_failed_or_partially_succeeded() {
    let web = server(vec![mysql(), sftp()]);
    let (db_v, files_v) = (version(SourceKind::Database), version(SourceKind::Files));
    let error = RunError::permanent(ErrorCode::new("AuthFailed").unwrap(), "credenciales");
    let mut job = RestoreJob::queue(
        RestoreId::new(),
        vec![
            item(&db_v, create_new(&web, "shop2"), Some(&web), None),
            item(
                &files_v,
                server_files(&web, "/srv", ConflictPolicy::Skip),
                Some(&web),
                None,
            ),
        ],
        None,
        false,
        now(),
    )
    .unwrap();
    let (a, b) = (job.items()[0].id(), job.items()[1].id());
    job.start(now()).unwrap();
    job.begin_item_phase(a, RestorePhase::Preparing, now())
        .unwrap();
    job.fail_item(a, error.clone(), now()).unwrap();
    assert_eq!(
        job.items()[0].phases()[0].outcome(),
        Some(PhaseOutcome::Failed)
    );
    run_phases(
        &mut job,
        b,
        &[
            RestorePhase::Preparing,
            RestorePhase::Verifying,
            RestorePhase::Restoring,
            RestorePhase::Validating,
        ],
    );
    job.succeed_item(b, ItemOutcome::default(), now()).unwrap();
    assert_eq!(job.finish(now()).unwrap(), RestoreState::PartiallySucceeded);
    assert!(matches!(
        restore_events(&mut job).last(),
        Some(RestoreEvent::RestorePartiallySucceeded {
            succeeded: 1,
            failed: 1,
            ..
        })
    ));

    let (mut job, item) = single_job();
    job.start(now()).unwrap();
    job.fail_item(item, error.clone(), now()).unwrap();
    assert_eq!(job.items()[0].state(), &ItemState::Failed(error.clone()));
    assert_eq!(job.finish(now()).unwrap(), RestoreState::Failed);
    assert!(matches!(
        restore_events(&mut job).last(),
        Some(RestoreEvent::RestoreFailed { error: Some(e), .. }) if *e == error
    ));
}

#[test]
fn cancellation_while_queued_or_running() {
    let (mut job, _) = single_job();
    job.cancel(now()).unwrap();
    assert_eq!(job.state(), RestoreState::Cancelled);
    assert_eq!(job.items()[0].state(), &ItemState::Skipped);
    assert!(job.cancel(now()).is_err(), "terminal");

    let (mut job, item) = single_job();
    job.start(now()).unwrap();
    job.begin_item_phase(item, RestorePhase::Restoring, now())
        .unwrap();
    job.cancel(now()).unwrap();
    assert_eq!(
        job.state(),
        RestoreState::Running,
        "the pipeline cleans up first"
    );
    assert!(job.is_cancel_requested());
    job.complete_item_phase(item, RestorePhase::Restoring, ByteSize::ZERO, 0, now())
        .unwrap();
    job.begin_item_phase(item, RestorePhase::Cleanup, now())
        .unwrap();
    job.cancel_item(item, now()).unwrap();
    assert_eq!(job.items()[0].state(), &ItemState::Cancelled);
    assert_eq!(
        job.items()[0].phases().last().unwrap().outcome(),
        Some(PhaseOutcome::Cancelled)
    );
    assert_eq!(job.finish(now()).unwrap(), RestoreState::Cancelled);
}

#[test]
fn safety_backup_records_runs_and_versions() {
    let web = server(vec![mysql()]);
    let v = version(SourceKind::Database);
    let plan = PlanId::new();
    let mut job = RestoreJob::queue(
        RestoreId::new(),
        vec![item(
            &v,
            replace(&web, "shop", "shop"),
            Some(&web),
            Some(plan),
        )],
        None,
        true,
        now(),
    )
    .unwrap();
    assert!(
        job.record_safety_backup(vec![], vec![], now()).is_err(),
        "queued"
    );
    job.start(now()).unwrap();
    let (run, version) = (RunId::new(), VersionId::new());
    job.record_safety_backup(vec![run], vec![version], now())
        .unwrap();
    assert_eq!(job.safety_backup().versions(), &[version]);
    assert_eq!(job.safety_backup().runs(), &[run]);
    assert!(
        restore_events(&mut job)
            .iter()
            .any(|e| matches!(e, RestoreEvent::RestoreSafetyBackupTaken { versions, .. } if versions == &vec![version]))
    );
    // Off: nothing to record.
    let (mut off, _) = single_job();
    off.start(now()).unwrap();
    assert!(off.record_safety_backup(vec![], vec![], now()).is_err());
}
