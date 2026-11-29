//! The drills over SQLite and tokio: the store, the journal, the projection and its readers;
//! the runtime (one drill at a time on the multi-threaded runtime, cancellation, shutdown);
//! the SHA-256 of a file.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use arka_application::drill::ports::{
    DrillFilter, DrillJob, DrillJournal, DrillReader, DrillRepository, DrillRunner, DrillSettings,
    DrillStore, FileDigester, JournalEntry, PlanDrillSettings, TestDatabase,
};
use arka_application::drill::testing::DrillFakes;
use arka_application::ports::{IndexMeta, IndexTable, PageRequest};
use arka_application::testing::{FakeEntry, IndexData, TestEnv, mysql_access};
use arka_domain::drill::{
    DrillMethod, DrillOutcome, DrillParts, DrillSkipReason, DrillTrigger, PlanCadence,
    RestoreDrill, TestServerChoice,
};
use arka_domain::inventory::AccessKind;
use arka_domain::shared::{DrillId, PlanId, ServerId, VersionId};
use chrono::{TimeZone, Utc};

use super::{
    DrillProjector, Sha256FileDigester, SqliteDrillReader, SqliteDrillStore, TokioDrillRuntime,
};
use crate::persistence::{Database, ProjectionRunner};

async fn db() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    (dir, db)
}

fn drill(plan: PlanId, version: VersionId, outcome: DrillOutcome, day: u32) -> RestoreDrill {
    let at = Utc.with_ymd_and_hms(2026, 11, day, 3, 0, 0).unwrap();
    RestoreDrill::record(DrillParts {
        id: DrillId::new(),
        version,
        version_created_at: at,
        plan,
        server: ServerId::new(),
        trigger: DrillTrigger::Scheduled,
        method: DrillMethod::Sqlite,
        outcome,
        checked: 2,
        total: 2,
        reduced: false,
        findings: vec![],
        started_at: at,
        finished_at: at + chrono::TimeDelta::seconds(5),
    })
    .unwrap()
}

#[tokio::test]
async fn settings_plans_and_the_journal_round_trip() {
    let (_dir, db) = db().await;
    let store = SqliteDrillStore::new(db);
    assert_eq!(store.settings().await.unwrap(), DrillSettings::default());
    let test = ServerId::new();
    let settings = DrillSettings {
        enabled: false,
        every_days: 14,
        test_server: Some(test),
    };
    store.save_settings(&settings).await.unwrap();
    assert_eq!(store.settings().await.unwrap(), settings);

    let plan = PlanId::new();
    let own = PlanDrillSettings {
        cadence: PlanCadence::Every(7),
        test_server: TestServerChoice::Server(test),
    };
    store.save_plan(plan, &own).await.unwrap();
    assert_eq!(store.plans().await.unwrap().get(&plan), Some(&own));
    store
        .save_plan(plan, &PlanDrillSettings::default())
        .await
        .unwrap();
    assert!(store.plans().await.unwrap().is_empty(), "default: no row");

    let id = DrillId::new();
    let entry = JournalEntry {
        drill: id,
        version: VersionId::new(),
        test_database: Some(TestDatabase {
            server: test,
            access: AccessKind::Postgres,
            database: arka_domain::drill::drill_database(id).unwrap(),
        }),
        started_at: Utc.with_ymd_and_hms(2026, 11, 26, 3, 0, 0).unwrap(),
    };
    store.begin(&entry).await.unwrap();
    assert_eq!(store.leftovers().await.unwrap(), vec![entry]);
    store.end(id).await.unwrap();
    assert!(store.leftovers().await.unwrap().is_empty());
}

#[tokio::test]
async fn drills_are_saved_with_their_event_projected_and_read() {
    let (_dir, db) = db().await;
    let store = SqliteDrillStore::new(db.clone());
    let plan = PlanId::new();
    let version = VersionId::new();
    let mut passed = drill(plan, version, DrillOutcome::Passed, 20);
    let mut failed = drill(
        plan,
        version,
        DrillOutcome::Failed {
            reason: "La tabla `orders` tiene 3 filas y la copia tenía 4".into(),
        },
        26,
    );
    let mut skipped = drill(
        PlanId::new(),
        VersionId::new(),
        DrillOutcome::Skipped {
            reason: DrillSkipReason::DestinationLocked,
        },
        27,
    );
    for d in [&mut passed, &mut failed, &mut skipped] {
        store.save(d).await.unwrap();
    }
    let back = store.of_version(version).await.unwrap();
    assert_eq!(back.len(), 2);
    assert_eq!(back[1].outcome(), failed.outcome());
    let last = store.last_by_plan().await.unwrap();
    assert_eq!(last.len(), 2);
    assert_eq!(last[&plan].at, failed.finished_at());
    assert!(!last[&plan].skipped);

    // The outbox → rm_drills (idempotent).
    let runner = ProjectionRunner::new(db.clone()).with(Arc::new(DrillProjector::new(db.clone())));
    runner.catch_up().await.unwrap();
    runner.rebuild().await.unwrap();
    let reader = SqliteDrillReader::new(db.clone());
    let page = reader
        .list(
            &DrillFilter {
                version: Some(version),
                ..DrillFilter::default()
            },
            PageRequest::first(10),
        )
        .await
        .unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(page.items[0].outcome, "failed", "newest first");
    assert_eq!(page.items[0].findings.len(), 1);

    let latest = crate::persistence::tx::read(&db, move |c| {
        Box::pin(async move { super::latest_by_version(c, &[version.to_string()]).await })
    })
    .await
    .unwrap();
    assert_eq!(latest[&version.to_string()].outcome, "failed");

    let summary = super::drills_between(
        &db,
        Utc.with_ymd_and_hms(2026, 11, 21, 0, 0, 0).unwrap(),
        Utc.with_ymd_and_hms(2026, 11, 30, 0, 0, 0).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!((summary.passed, summary.failed, summary.skipped), (0, 1, 1));
    assert_eq!(summary.failures[0].plan_id, plan);
}

#[tokio::test]
async fn the_digest_is_the_sha256_of_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    std::fs::write(&path, b"abc").unwrap();
    assert_eq!(
        Sha256FileDigester.sha256(&path).await.unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert!(
        Sha256FileDigester
            .sha256(&dir.path().join("missing"))
            .await
            .is_err()
    );
}

/// A MySQL plan with `n` versions, each with a dump of two tables and an index that matches.
fn lab(n: usize) -> (TestEnv, DrillFakes, Vec<VersionId>) {
    let env = TestEnv::new();
    let fakes = DrillFakes::new(&env);
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let plan = env.seed_db_plan(&server, "shop");
    let mut versions = Vec::new();
    for _ in 0..n {
        let v = env.seed_restorable_version(
            &plan,
            &[FakeEntry::file("db/shop.sql", b"orders=4\nusers=2\n")],
        );
        env.restore.index.insert(
            v.file(),
            IndexData {
                meta: IndexMeta {
                    tables: ["orders", "users"]
                        .iter()
                        .zip([4, 2])
                        .map(|(name, rows)| IndexTable {
                            name: (*name).to_owned(),
                            kind: "table".into(),
                            rows: Some(rows),
                            ..IndexTable::default()
                        })
                        .collect(),
                    ..IndexMeta::default()
                },
                files: vec![],
                finished: true,
            },
        );
        versions.push(v.id());
    }
    (env, fakes, versions)
}

async fn wait_idle(runtime: &TokioDrillRuntime) {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !runtime.active().is_empty() {
        assert!(std::time::Instant::now() < deadline, "drills stuck");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Wraps the fake converter, sleeping while converting and counting how many convert at
/// the same time.
struct SlowConverter {
    inner: Arc<arka_application::drill::testing::FakeConverter>,
    active: std::sync::atomic::AtomicUsize,
    max: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl arka_application::ports::DumpConverter for SlowConverter {
    fn supports(&self, engine: arka_application::dto::DbEngine) -> bool {
        self.inner.supports(engine)
    }

    async fn convert(
        &self,
        sql: Box<dyn futures::io::AsyncRead + Unpin + Send>,
        target: &std::path::Path,
        opts: &arka_application::ports::ConvertOptions,
        ctx: &arka_application::ports::TransferContext,
    ) -> Result<arka_application::ports::ConversionReport, arka_application::ports::ConnectorError>
    {
        use std::sync::atomic::Ordering::SeqCst;
        let now = self.active.fetch_add(1, SeqCst) + 1;
        self.max.fetch_max(now, SeqCst);
        tokio::time::sleep(Duration::from_millis(40)).await;
        let out = self.inner.convert(sql, target, opts, ctx).await;
        self.active.fetch_sub(1, SeqCst);
        out
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_runtime_runs_one_drill_at_a_time_on_the_multi_threaded_runtime() {
    let (env, fakes, versions) = lab(4);
    let slow = Arc::new(SlowConverter {
        inner: fakes.converter.clone(),
        active: std::sync::atomic::AtomicUsize::new(0),
        max: std::sync::atomic::AtomicUsize::new(0),
    });
    let mut deps = fakes.deps(&env);
    deps.converters = Arc::new(arka_application::ports::DumpConverters::new().with(slow.clone()));
    let runtime = TokioDrillRuntime::new(Arc::new(
        arka_application::drill::pipeline::DrillPipeline::new(deps),
    ));
    for v in &versions {
        let job = DrillJob {
            id: DrillId::new(),
            version: *v,
            trigger: DrillTrigger::Manual,
        };
        fakes.progress.queued(job, None);
        runtime.submit(job).unwrap();
    }
    assert_eq!(super::DRILL_SLOTS, 1);
    wait_idle(&runtime).await;
    let drills = fakes.repository.all();
    assert_eq!(drills.len(), 4);
    assert!(drills.iter().all(|d| d.outcome().is_passed()));
    assert_eq!(
        slow.max.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "one drill at a time"
    );
    assert!(env.store.staging_is_empty());
    assert!(fakes.progress.status().drills.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelled_and_shut_down_drills_record_nothing() {
    let (env, fakes, versions) = lab(2);
    let runtime = TokioDrillRuntime::new(Arc::new(fakes.pipeline(&env)));
    let job = DrillJob {
        id: DrillId::new(),
        version: versions[0],
        trigger: DrillTrigger::Manual,
    };
    fakes.progress.queued(job, None);
    // Cancelled before it gets the slot.
    let hold = runtime.clone();
    runtime.submit(job).unwrap();
    assert!(hold.cancel(job.id));
    wait_idle(&runtime).await;
    assert!(
        fakes.repository.all().is_empty()
            || fakes
                .repository
                .all()
                .iter()
                .all(|d| d.outcome().is_passed()),
        "a drill that won the race may have ended"
    );
    assert!(!runtime.cancel(DrillId::new()), "unknown drill");

    runtime.shutdown(Duration::from_secs(5)).await;
    let late = DrillJob {
        id: DrillId::new(),
        version: versions[1],
        trigger: DrillTrigger::Manual,
    };
    assert!(runtime.submit(late).is_err(), "closed");
    assert!(env.store.staging_is_empty());
}
