//! The read models of the charts (SDD §9.3): `rm_plan_stats` and `rm_storage_history` are
//! projected from a successful run, a failed one and a deleted version, and a rebuild from the
//! outbox gives the same rows.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use arka_application::ports::{PlanRepository, RunRepository, ServerRepository, VersionRepository};
use arka_application::stats::ports::{RunEnd, StatsReader};
use arka_application::testing::mysql_access;
use arka_domain::catalog::{
    BackupVersion, ContentsSummary, DeletionReason, NewVersion, RepositoryPath,
};
use arka_domain::execution::{BackupRun, ErrorCode, PlanSnapshot, RunError, RunPhase, RunTrigger};
use arka_domain::inventory::{AccessKind, Host, Server, ServerName};
use arka_domain::shared::{ByteSize, PlanId, RunId, ServerId, Sha256, VersionId};
use arka_domain::storage::THIS_MAC_DESTINATION;
use arka_domain::tasks::{
    BackupOptions, BackupPlan, DbName, MisfirePolicy, NewPlan, PlanName, RetentionPolicy, Schedule,
    Source, SourceKind, TableSelection,
};
use arka_infrastructure::persistence::{
    Database, ProjectionRunner, SqlitePlanRepository, SqliteRunRepository, SqliteServerRepository,
    SqliteVersionRepository,
};
use arka_infrastructure::stats::{SqliteStatsReader, StatsProjector};
use arka_time::{SignedDuration, Timestamp};

fn t0() -> Timestamp {
    arka_time::utc_at(2026, 11, 20, 3, 15, 0).unwrap()
}

async fn plan(db: &Database) -> (Server, BackupPlan) {
    let mut server = Server::register(
        ServerId::new(),
        ServerName::new("web-01").unwrap(),
        Host::parse("10.0.0.12").unwrap(),
        vec![mysql_access()],
        vec![],
        t0(),
    )
    .unwrap();
    SqliteServerRepository::new(db.clone())
        .save(&mut server)
        .await
        .unwrap();
    let mut plan = BackupPlan::create(
        NewPlan {
            id: PlanId::new(),
            name: PlanName::new("shop").unwrap(),
            source: Source::Database {
                access: AccessKind::MySql,
                database: DbName::new("shop").unwrap(),
                selection: TableSelection::all(),
                container: None,
                file: None,
            },
            schedule: Schedule::Manual,
            misfire: MisfirePolicy::RunOnce,
            retention: RetentionPolicy::basic(),
            options: BackupOptions::default(),
        },
        &server,
        &[],
        t0(),
    )
    .unwrap();
    SqlitePlanRepository::new(db.clone())
        .save(&mut plan)
        .await
        .unwrap();
    (server, plan)
}

/// A run that starts at `at`, spends 100 s extracting and 20 s compressing, and succeeds with a
/// version (verifying, storing and cataloging in no time) or fails after compressing.
async fn run(
    db: &Database,
    server: &Server,
    plan: &BackupPlan,
    at: Timestamp,
    succeed: bool,
) -> (RunId, Option<BackupVersion>) {
    let runs = SqliteRunRepository::new(db.clone());
    let mut run = BackupRun::queue(
        RunId::new(),
        PlanSnapshot::capture(plan, server).unwrap(),
        RunTrigger::Manual,
        at,
    );
    runs.save(&mut run).await.unwrap();
    run.start(at).unwrap();
    let mut clock = at;
    for (phase, secs) in [(RunPhase::Extracting, 100), (RunPhase::Compressing, 20)] {
        run.begin_phase(phase, clock).unwrap();
        clock += SignedDuration::from_secs(secs);
        run.complete_phase(phase, ByteSize::new(1_000), 1, clock)
            .unwrap();
    }
    if !succeed {
        run.fail(
            RunError::permanent(ErrorCode::new("Boom").unwrap(), "falló"),
            clock,
        )
        .unwrap();
        runs.save(&mut run).await.unwrap();
        return (run.id(), None);
    }
    // A run only succeeds once its version is verified, stored and cataloged.
    for phase in [RunPhase::Verifying, RunPhase::Storing, RunPhase::Cataloging] {
        run.begin_phase(phase, clock).unwrap();
        run.complete_phase(phase, ByteSize::new(1_000), 1, clock)
            .unwrap();
    }
    let mut version = BackupVersion::record(
        NewVersion {
            id: VersionId::new(),
            plan: plan.id(),
            server: plan.server_id(),
            run: run.id(),
            kind: SourceKind::Database,
            created_at: clock,
            file: RepositoryPath::in_subdir(
                plan.repo_subdir(),
                &format!("{}.zip", clock.as_second()),
            )
            .unwrap(),
            original_size: ByteSize::new(4_000_000_000),
            stored_size: ByteSize::new(1_000_000_000),
            sha256: Sha256::new("ab".repeat(32)).unwrap(),
            contents: ContentsSummary::Database {
                tables: 3,
                rows: 10,
                excluded_data: vec![],
                server_version: None,
                breakdown: vec![],
            },
            warnings: 0,
            dedup: None,
        },
        clock,
    );
    SqliteVersionRepository::new(db.clone())
        .save(&mut version)
        .await
        .unwrap();
    run.succeed(version.id(), clock).unwrap();
    runs.save(&mut run).await.unwrap();
    (run.id(), Some(version))
}

#[tokio::test]
async fn runs_and_copies_are_projected_and_rebuilt_alike() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let runner = ProjectionRunner::new(db.clone()).with(Arc::new(StatsProjector::new(db.clone())));
    let reader = SqliteStatsReader::new(db.clone());
    let (server, plan) = plan(&db).await;
    let (ok_run, first) = run(&db, &server, &plan, t0(), true).await;
    let (failed_run, _) = run(
        &db,
        &server,
        &plan,
        t0() + SignedDuration::from_hours(24),
        false,
    )
    .await;
    let (_, second) = run(
        &db,
        &server,
        &plan,
        t0() + SignedDuration::from_hours(48),
        true,
    )
    .await;
    // Retention deletes the first version on day 3.
    let mut first = first.unwrap();
    first
        .delete(
            DeletionReason::Manual,
            t0() + SignedDuration::from_hours(72),
        )
        .unwrap();
    SqliteVersionRepository::new(db.clone())
        .save(&mut first)
        .await
        .unwrap();
    runner.catch_up().await.unwrap();

    let since = t0() - SignedDuration::from_hours(720);
    let runs = reader.plan_runs(plan.id(), since).await.unwrap();
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[0].run_id, ok_run);
    assert_eq!(runs[0].outcome, RunEnd::Succeeded);
    assert_eq!(runs[0].duration_ms, 120_000);
    assert_eq!(
        runs[0].phases,
        vec![
            ("extracting".to_owned(), 100_000),
            ("compressing".to_owned(), 20_000),
            ("verifying".to_owned(), 0),
            ("storing".to_owned(), 0),
            ("cataloging".to_owned(), 0)
        ]
    );
    assert_eq!(runs[0].original_bytes, Some(4_000_000_000));
    assert_eq!(runs[0].stored_bytes, Some(1_000_000_000));
    assert_eq!(runs[1].run_id, failed_run);
    assert_eq!(
        (runs[1].outcome, runs[1].original_bytes),
        (RunEnd::Failed, None)
    );
    assert!(
        reader
            .plan_runs(PlanId::new(), since)
            .await
            .unwrap()
            .is_empty()
    );

    let copies = reader
        .stored_copies(THIS_MAC_DESTINATION, since)
        .await
        .unwrap();
    assert_eq!(copies.len(), 2);
    let deleted = copies.iter().find(|c| c.version_id == first.id()).unwrap();
    assert_eq!(
        deleted.deleted_at,
        Some(t0() + SignedDuration::from_hours(72))
    );
    let kept = copies
        .iter()
        .find(|c| c.version_id == second.as_ref().unwrap().id())
        .unwrap();
    assert_eq!((kept.bytes, kept.deleted_at), (1_000_000_000, None));
    // A window that starts after the deletion no longer sees the deleted copy.
    assert_eq!(
        reader
            .stored_copies(THIS_MAC_DESTINATION, t0() + SignedDuration::from_hours(96))
            .await
            .unwrap()
            .len(),
        1
    );

    // Rebuilding (twice) gives the same rows.
    runner.rebuild().await.unwrap();
    assert_eq!(reader.plan_runs(plan.id(), since).await.unwrap(), runs);
    assert_eq!(
        reader
            .stored_copies(THIS_MAC_DESTINATION, since)
            .await
            .unwrap(),
        copies
    );
    runner.rebuild().await.unwrap();
    assert_eq!(reader.plan_runs(plan.id(), since).await.unwrap(), runs);
}
