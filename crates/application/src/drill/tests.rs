//! Tests of the restore drills over the in-memory fakes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use arka_domain::DomainEvent;
use arka_domain::catalog::BackupVersion;
use arka_domain::drill::{
    DrillMethod, DrillOutcome, DrillParts, DrillSkipReason, DrillTrigger, PlanCadence,
    RestoreDrill, TestServerChoice,
};
use arka_domain::shared::{DrillId, RunId};
use arka_domain::tasks::BackupPlan;
use arka_time::civil::Date;
use arka_time::{SignedDuration, Timestamp};
use async_trait::async_trait;
use futures::executor::block_on;
use tokio_util::sync::CancellationToken;

use super::commands::{SetPlanDrill, StartDrill, UpdateDrillSettings};
use super::dto::{CadenceModeDto, PlanCadenceDto, TestServerChoiceDto, TestServerModeDto};
use super::pipeline::{DrillDeps, DrillPipeline};
use super::ports::{DrillJob, DrillJournal, DrillSettings, DrillStore, JournalEntry};
use super::queries::{GetDrillSettings, GetDrillStatus, ListDrills};
use super::testing::DrillFakes;
use crate::bus::{CommandBus, QueryBus};
use crate::ports::{
    IndexFile, IndexFileKind, IndexFileStatus, IndexMeta, IndexTable, ManifestTable, RunRepository,
    Sleeper, VersionManifest,
};
use crate::testing::{FakeEntry, IndexData, TestEnv, fake_sha256, mysql_access, sftp_access};

fn job(version: &BackupVersion) -> DrillJob {
    DrillJob {
        id: DrillId::new(),
        version: version.id(),
        trigger: DrillTrigger::Manual,
    }
}

fn db_index(tables: &[(&str, u64)]) -> IndexData {
    IndexData {
        meta: IndexMeta {
            tables: tables
                .iter()
                .map(|(name, rows)| IndexTable {
                    name: (*name).to_owned(),
                    kind: "table".into(),
                    rows: Some(*rows),
                    dump_bytes: Some(100),
                    ..IndexTable::default()
                })
                .collect(),
            ..IndexMeta::default()
        },
        files: Vec::new(),
        finished: true,
    }
}

fn indexed_file(path: &str, data: &[u8]) -> IndexFile {
    let mut f = IndexFile::new(path, IndexFileKind::File, IndexFileStatus::Stored);
    f.size = data.len() as u64;
    f.sha256 = Some(fake_sha256(data).to_string());
    f.zip_entry = Some(format!("files/{path}"));
    f
}

struct Db {
    env: TestEnv,
    fakes: DrillFakes,
    plan: BackupPlan,
    version: BackupVersion,
}

/// A MySQL plan with a version whose dump has `orders=4` and `users=2`, and an index saying
/// `index`.
fn db(index: &[(&str, u64)]) -> Db {
    let env = TestEnv::new();
    let fakes = DrillFakes::new(&env);
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let plan = env.seed_db_plan(&server, "shop");
    let version = env.seed_restorable_version(
        &plan,
        // `table=rows` for the fake converter; the markers for the fake restorer.
        &[FakeEntry::file(
            "db/shop.sql",
            b"-- Table structure for table `orders`\norders=4\n\
              -- Table structure for table `users`\nusers=2\n",
        )],
    );
    env.restore.index.insert(version.file(), db_index(index));
    Db {
        env,
        fakes,
        plan,
        version,
    }
}

fn drilled(env: &TestEnv) -> Vec<DomainEvent> {
    env.events()
        .into_iter()
        .filter(|e| matches!(e, DomainEvent::VersionDrilled { .. }))
        .collect()
}

#[test]
fn a_good_database_version_passes_through_sqlite() {
    let t = db(&[("orders", 4), ("users", 2)]);
    let pipeline = t.fakes.pipeline(&t.env);
    let drill = block_on(pipeline.run(job(&t.version), CancellationToken::new()))
        .unwrap()
        .unwrap();
    assert_eq!(drill.outcome(), &DrillOutcome::Passed);
    assert_eq!(drill.method(), DrillMethod::Sqlite);
    assert_eq!((drill.checked(), drill.total()), (2, 2));
    assert!(!drill.is_reduced());
    assert_eq!(t.fakes.converter.targets().len(), 1);
    assert!(
        t.env.store.staging_is_empty(),
        "the temporary SQLite is gone"
    );
    assert!(t.fakes.journal.entries().is_empty());
    assert_eq!(drilled(&t.env).len(), 1);
    assert_eq!(t.fakes.repository.all().len(), 1);
}

#[test]
fn a_truncated_table_fails() {
    let t = db(&[("orders", 5), ("users", 2)]);
    let drill = block_on(
        t.fakes
            .pipeline(&t.env)
            .run(job(&t.version), CancellationToken::new()),
    )
    .unwrap()
    .unwrap();
    match drill.outcome() {
        DrillOutcome::Failed { reason } => {
            assert_eq!(reason, "La tabla `orders` tiene 4 filas y la copia tenía 5");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(drill.findings().len(), 1);
    assert!(t.env.store.staging_is_empty());
}

#[test]
fn a_version_without_index_compares_with_its_manifest_or_is_reduced() {
    let env = TestEnv::new();
    let fakes = DrillFakes::new(&env);
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let plan = env.seed_db_plan(&server, "shop");
    let version = env.seed_restorable_version_with(
        &plan,
        &[FakeEntry::file("db/shop.sql", b"orders=4\n")],
        Some(VersionManifest {
            kind: "database".into(),
            tables: vec![ManifestTable {
                name: "orders".into(),
                rows: Some(4),
                bytes: None,
            }],
            ..VersionManifest::default()
        }),
    );
    let drill = block_on(
        fakes
            .pipeline(&env)
            .run(job(&version), CancellationToken::new()),
    )
    .unwrap()
    .unwrap();
    assert!(drill.outcome().is_passed());
    assert!(!drill.is_reduced(), "the manifest has the rows");
    assert_eq!(drill.checked(), 1);

    // Other bytes: the fake archive reader keys manifests by content.
    let old = env.seed_restorable_version(&plan, &[FakeEntry::file("db/shop.sql", b"orders=3\n")]);
    let drill = block_on(
        fakes
            .pipeline(&env)
            .run(job(&old), CancellationToken::new()),
    )
    .unwrap()
    .unwrap();
    assert!(drill.outcome().is_passed());
    assert!(drill.is_reduced(), "no rows to compare: reduced check");
}

#[test]
fn a_dump_that_does_not_convert_fails_and_cleans_up() {
    let env = TestEnv::new();
    let fakes = DrillFakes::new(&env);
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let plan = env.seed_db_plan(&server, "shop");
    let version = env.seed_restorable_version(&plan, &[FakeEntry::file("db/shop.sql", b"fail\n")]);
    let drill = block_on(
        fakes
            .pipeline(&env)
            .run(job(&version), CancellationToken::new()),
    )
    .unwrap()
    .unwrap();
    assert!(drill.outcome().is_failed());
    assert!(env.store.staging_is_empty());
}

struct Files {
    env: TestEnv,
    fakes: DrillFakes,
    version: BackupVersion,
}

/// A files version of 3 files, indexed (the third one with a wrong hash if `changed`).
fn files(changed: bool) -> Files {
    let env = TestEnv::new();
    let fakes = DrillFakes::new(&env);
    let server = env.seed_server(
        "web-01",
        vec![sftp_access(Some(crate::testing::FINGERPRINT))],
    );
    let plan = env.seed_files_plan(&server, "/var/www");
    let content: [(&str, &[u8]); 3] = [
        ("index.php", b"<?php echo 1;"),
        ("img/logo.png", b"PNG...."),
        ("config.php", b"<?php $db = 'x';"),
    ];
    let entries: Vec<FakeEntry> = content
        .iter()
        .map(|(p, d)| FakeEntry::file(&format!("files/{p}"), d))
        .collect();
    let version = env.seed_restorable_version(&plan, &entries);
    let mut indexed: Vec<IndexFile> = content.iter().map(|(p, d)| indexed_file(p, d)).collect();
    if changed {
        indexed[2].sha256 = Some(fake_sha256(b"something else").to_string());
    }
    env.restore.index.insert(
        version.file(),
        IndexData {
            meta: IndexMeta::default(),
            files: indexed,
            finished: true,
        },
    );
    Files {
        env,
        fakes,
        version,
    }
}

#[test]
fn a_good_files_version_passes_with_its_sample() {
    let t = files(false);
    let drill = block_on(
        t.fakes
            .pipeline(&t.env)
            .run(job(&t.version), CancellationToken::new()),
    )
    .unwrap()
    .unwrap();
    assert_eq!(drill.outcome(), &DrillOutcome::Passed);
    assert_eq!(drill.method(), DrillMethod::FileSample);
    assert_eq!((drill.checked(), drill.total()), (3, 3), "few files: all");
    assert!(
        t.env.store.staging_is_empty(),
        "the extracted sample is gone"
    );
}

#[test]
fn a_changed_file_fails() {
    let t = files(true);
    let drill = block_on(
        t.fakes
            .pipeline(&t.env)
            .run(job(&t.version), CancellationToken::new()),
    )
    .unwrap()
    .unwrap();
    match drill.outcome() {
        DrillOutcome::Failed { reason } => assert!(reason.contains("config.php"), "{reason}"),
        other => panic!("{other:?}"),
    }
    assert!(t.env.store.staging_is_empty());
}

#[test]
fn a_files_version_without_index_gets_the_reduced_check() {
    let env = TestEnv::new();
    let fakes = DrillFakes::new(&env);
    let server = env.seed_server(
        "web-01",
        vec![sftp_access(Some(crate::testing::FINGERPRINT))],
    );
    let plan = env.seed_files_plan(&server, "/var/www");
    let version = env.seed_restorable_version(
        &plan,
        &[
            FakeEntry::dir("files/img"),
            FakeEntry::file("files/a.txt", b"a"),
            FakeEntry::file("files/img/b.txt", b"b"),
        ],
    );
    let drill = block_on(
        fakes
            .pipeline(&env)
            .run(job(&version), CancellationToken::new()),
    )
    .unwrap()
    .unwrap();
    assert!(drill.outcome().is_passed());
    assert_eq!(drill.method(), DrillMethod::Archive);
    assert!(drill.is_reduced());
    assert_eq!(drill.checked(), 2);
}

#[test]
fn a_remote_version_is_copied_to_staging_and_deleted() {
    let t = db(&[("orders", 4), ("users", 2)]);
    t.env.store.remote_only();
    let drill = block_on(
        t.fakes
            .pipeline(&t.env)
            .run(job(&t.version), CancellationToken::new()),
    )
    .unwrap()
    .unwrap();
    assert!(drill.outcome().is_passed());
    assert!(t.env.store.staging_is_empty());
}

#[test]
fn a_locked_encrypted_destination_skips_the_drill() {
    let t = db(&[("orders", 4)]);
    t.env.store.lock_reads("dest-1");
    let drill = block_on(
        t.fakes
            .pipeline(&t.env)
            .run(job(&t.version), CancellationToken::new()),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        drill.outcome(),
        &DrillOutcome::Skipped {
            reason: DrillSkipReason::DestinationLocked
        }
    );
    assert!(drill.findings()[0].contains("contraseña"));
    assert!(t.env.store.staging_is_empty());
}

#[test]
fn without_space_the_drill_is_skipped() {
    let t = db(&[("orders", 4)]);
    t.env.store.set_free(10);
    let drill = block_on(
        t.fakes
            .pipeline(&t.env)
            .run(job(&t.version), CancellationToken::new()),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        drill.outcome(),
        &DrillOutcome::Skipped {
            reason: DrillSkipReason::InsufficientSpace
        }
    );
    assert!(t.fakes.converter.targets().is_empty(), "nothing converted");
}

#[test]
fn a_deleted_version_is_skipped() {
    let t = db(&[("orders", 4)]);
    t.env.seed_deleted(&t.version);
    let drill = block_on(
        t.fakes
            .pipeline(&t.env)
            .run(job(&t.version), CancellationToken::new()),
    )
    .unwrap()
    .unwrap();
    assert!(drill.outcome().is_skipped());
}

#[test]
fn a_cancelled_drill_records_nothing_and_cleans_up() {
    let t = db(&[("orders", 4)]);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let out = block_on(t.fakes.pipeline(&t.env).run(job(&t.version), cancel)).unwrap();
    assert!(out.is_none());
    assert!(drilled(&t.env).is_empty());
    assert!(t.env.store.staging_is_empty());
    assert!(t.fakes.journal.entries().is_empty());
}

/// Finishes the active runs when the drill waits (a copy ending).
struct FinishingSleeper {
    env: Arc<TestEnv>,
    slept: std::sync::Mutex<u32>,
}

#[async_trait]
impl Sleeper for FinishingSleeper {
    async fn sleep(&self, _duration: Duration) {
        *self.slept.lock().unwrap() += 1;
        for mut run in self.env.runs.list_active().await.unwrap() {
            run.cancel(self.env.clock.now()).unwrap();
            self.env.runs.save(&mut run).await.unwrap();
        }
    }
}

#[test]
fn a_drill_never_runs_while_a_copy_writes_to_its_destination() {
    let t = db(&[("orders", 4), ("users", 2)]);
    let env = Arc::new(t.env);
    env.queue_run(&t.plan);
    let sleeper = Arc::new(FinishingSleeper {
        env: env.clone(),
        slept: std::sync::Mutex::default(),
    });
    let mut deps: DrillDeps = t.fakes.deps(&env);
    deps.sleeper = sleeper.clone();
    let pipeline = DrillPipeline::new(deps);
    let drill = block_on(pipeline.run(job(&t.version), CancellationToken::new()))
        .unwrap()
        .unwrap();
    assert_eq!(*sleeper.slept.lock().unwrap(), 1, "it waited for the copy");
    assert!(drill.outcome().is_passed());
    assert!(block_on(env.runs.list_active()).unwrap().is_empty());
}

#[test]
fn cancelling_while_waiting_for_a_copy_cleans_up() {
    let t = db(&[("orders", 4)]);
    t.env.queue_run(&t.plan);
    let cancel = CancellationToken::new();
    t.env.sleeper.cancel_while_sleeping(cancel.clone());
    let out = futures::executor::block_on(async {
        t.fakes.pipeline(&t.env).run(job(&t.version), cancel).await
    })
    .unwrap();
    assert!(out.is_none());
    assert!(t.fakes.journal.entries().is_empty());
    assert!(t.env.store.staging_is_empty());
    assert!(t.fakes.converter.targets().is_empty());
}

// --- Test server ------------------------------------------------------------------------------

#[test]
fn a_test_server_restores_counts_and_drops_its_own_database() {
    let t = db(&[("orders", 4), ("users", 2)]);
    let test = t.env.seed_server("test-db", vec![mysql_access()]);
    t.env.secrets.insert("arka/web-01/mysql", "pw");
    block_on(t.fakes.store.save_settings(&DrillSettings {
        test_server: Some(test.id()),
        ..DrillSettings::default()
    }))
    .unwrap();
    t.env.restore.restorer.set_rows("orders", 4);
    t.env.restore.restorer.set_rows("users", 2);
    let drill = block_on(
        t.fakes
            .pipeline(&t.env)
            .run(job(&t.version), CancellationToken::new()),
    )
    .unwrap()
    .unwrap();
    assert_eq!(drill.method(), DrillMethod::TestServer, "{drill:?}");
    assert!(drill.outcome().is_passed(), "{:?}", drill.outcome());
    let restored = t.env.restore.restorer.restored();
    assert_eq!(restored.len(), 1);
    assert!(restored[0].0.starts_with("arka_drill_"), "never the source");
    assert_eq!(
        t.env.restore.restorer.dropped(),
        vec![restored[0].0.clone()]
    );
    assert_eq!(t.env.restore.slots.acquired(), vec![test.id()]);
    assert!(t.fakes.journal.entries().is_empty());
}

#[test]
fn the_source_server_is_never_a_test_server() {
    let t = db(&[("orders", 4), ("users", 2)]);
    block_on(t.fakes.store.save_settings(&DrillSettings {
        test_server: Some(t.plan.server_id()),
        ..DrillSettings::default()
    }))
    .unwrap();
    let drill = block_on(
        t.fakes
            .pipeline(&t.env)
            .run(job(&t.version), CancellationToken::new()),
    )
    .unwrap()
    .unwrap();
    assert_eq!(drill.method(), DrillMethod::Sqlite, "fell back to SQLite");
    assert!(t.env.restore.restorer.restored().is_empty());

    let bus = commands(&t.env, &t.fakes);
    let refused = block_on(bus.dispatch(SetPlanDrill {
        plan_id: t.plan.id().to_string(),
        cadence: PlanCadenceDto {
            mode: CadenceModeDto::Inherit,
            every_days: None,
        },
        test_server: TestServerChoiceDto {
            mode: TestServerModeDto::Server,
            server_id: Some(t.plan.server_id().to_string()),
        },
    }));
    assert!(refused.is_err());
}

#[test]
fn the_start_up_purge_cleans_what_a_crash_left() {
    let t = db(&[("orders", 4)]);
    let test = t.env.seed_server("test-db", vec![mysql_access()]);
    t.env.secrets.insert("arka/web-01/mysql", "pw");
    let drill = DrillId::new();
    let database = arka_domain::drill::drill_database(drill).unwrap();
    t.env.restore.restorer.set_existing(&[database.as_str()]);
    t.env
        .store
        .put_staging(RunId::from_uuid(*drill.as_uuid()), "drill.sqlite", b"x");
    block_on(t.fakes.journal.begin(&JournalEntry {
        drill,
        version: t.version.id(),
        test_database: Some(super::ports::TestDatabase {
            server: test.id(),
            access: arka_domain::inventory::AccessKind::MySql,
            database: database.clone(),
        }),
        started_at: t.env.clock.now(),
    }))
    .unwrap();
    let purged = block_on(t.fakes.pipeline(&t.env).purge_leftovers());
    assert_eq!(purged, 1);
    assert!(t.env.store.staging_is_empty());
    assert_eq!(
        t.env.restore.restorer.dropped(),
        vec![database.as_str().to_owned()]
    );
    assert!(t.fakes.journal.entries().is_empty());
}

// --- Scheduler ---------------------------------------------------------------------------------

fn local(hour: u32) -> arka_time::CivilDateTime {
    Date::new(2026, 11, 26)
        .unwrap()
        .at(i8::try_from(hour).unwrap_or(0), 0, 0, 0)
}

fn recorded(plan: &BackupPlan, version: &BackupVersion, at: Timestamp) -> RestoreDrill {
    let mut d = RestoreDrill::record(DrillParts {
        id: DrillId::new(),
        version: version.id(),
        version_created_at: version.created_at(),
        plan: plan.id(),
        server: plan.server_id(),
        trigger: DrillTrigger::Scheduled,
        method: DrillMethod::Sqlite,
        outcome: DrillOutcome::Passed,
        checked: 1,
        total: 1,
        reduced: false,
        findings: vec![],
        started_at: at,
        finished_at: at,
    })
    .unwrap();
    d.pull_events();
    d
}

#[test]
fn scheduled_drills_run_inside_the_quiet_hours_every_thirty_days() {
    let t = db(&[("orders", 4)]);
    let scheduler = t.fakes.scheduler(&t.env);
    // Outside the window (default 01:00–06:00): nothing.
    assert_eq!(block_on(scheduler.tick(local(12))).unwrap(), None);
    assert!(t.fakes.runner.submitted().is_empty());
    // Inside: the latest version of the plan.
    let queued = block_on(scheduler.tick(local(3))).unwrap().unwrap();
    let submitted = t.fakes.runner.submitted();
    assert_eq!(submitted.len(), 1);
    assert_eq!(submitted[0].id, queued);
    assert_eq!(submitted[0].version, t.version.id());
    assert_eq!(submitted[0].trigger, DrillTrigger::Scheduled);
    // One scheduled drill at a time.
    assert_eq!(block_on(scheduler.tick(local(3))).unwrap(), None);
    t.fakes.progress.finished(queued);

    // It ran now: not due again for 30 days.
    let now = t.env.clock.now();
    t.fakes.repository.seed(recorded(&t.plan, &t.version, now));
    t.env.clock.advance(SignedDuration::from_hours(696));
    assert_eq!(block_on(scheduler.tick(local(3))).unwrap(), None);
    t.env.clock.advance(SignedDuration::from_hours(24));
    assert!(block_on(scheduler.tick(local(3))).unwrap().is_some());
    assert_eq!(t.fakes.runner.submitted().len(), 2);
}

#[test]
fn the_cadence_follows_the_plan_and_the_global_switch() {
    let t = db(&[("orders", 4)]);
    let scheduler = t.fakes.scheduler(&t.env);
    block_on(t.fakes.store.save_settings(&DrillSettings {
        enabled: false,
        ..DrillSettings::default()
    }))
    .unwrap();
    assert_eq!(block_on(scheduler.tick(local(2))).unwrap(), None, "off");
    block_on(t.fakes.store.save_plan(
        t.plan.id(),
        &super::ports::PlanDrillSettings {
            cadence: PlanCadence::Every(7),
            test_server: TestServerChoice::Inherit,
        },
    ))
    .unwrap();
    assert!(
        block_on(scheduler.tick(local(2))).unwrap().is_some(),
        "its own cadence"
    );
    let now = t.env.clock.now();
    assert!(local(2).hour() == 2);
    let due = block_on(scheduler.due(now + SignedDuration::from_hours(24))).unwrap();
    assert_eq!(due.len(), 1, "never drilled yet");
}

// --- Commands and queries ----------------------------------------------------------------------

fn commands(env: &TestEnv, fakes: &DrillFakes) -> CommandBus {
    super::register_commands(
        CommandBus::builder_without_transactions(),
        &env.ctx,
        &fakes.ctx,
    )
    .build()
}

fn queries(env: &TestEnv, fakes: &DrillFakes) -> QueryBus {
    super::register_queries(QueryBus::builder(), &env.ctx, &fakes.ctx).build()
}

#[test]
fn start_drill_queues_once_per_version() {
    let t = db(&[("orders", 4)]);
    let bus = commands(&t.env, &t.fakes);
    let a = block_on(bus.dispatch(StartDrill {
        version_id: t.version.id().to_string(),
    }))
    .unwrap();
    let b = block_on(bus.dispatch(StartDrill {
        version_id: t.version.id().to_string(),
    }))
    .unwrap();
    assert_eq!(a, b);
    assert_eq!(t.fakes.runner.submitted().len(), 1);
    let status = block_on(queries(&t.env, &t.fakes).ask(GetDrillStatus {})).unwrap();
    assert_eq!(status.drills.len(), 1);
    assert_eq!(status.drills[0].phase, "queued");
    assert_eq!(status.drills[0].trigger, "manual");

    t.env.seed_deleted(&t.version);
    let other = t
        .env
        .seed_restorable_version(&t.plan, &[FakeEntry::file("db/a.sql", b"")]);
    t.env.seed_deleted(&other);
    assert!(
        block_on(bus.dispatch(StartDrill {
            version_id: other.id().to_string()
        }))
        .is_err()
    );
}

#[test]
fn settings_are_validated_audited_and_listed() {
    let t = db(&[("orders", 4)]);
    let bus = commands(&t.env, &t.fakes);
    assert!(
        block_on(bus.dispatch(UpdateDrillSettings {
            enabled: true,
            every_days: 0,
            test_server_id: None,
        }))
        .is_err()
    );
    let sftp_only = t.env.seed_server(
        "files",
        vec![sftp_access(Some(crate::testing::FINGERPRINT))],
    );
    assert!(
        block_on(bus.dispatch(UpdateDrillSettings {
            enabled: true,
            every_days: 14,
            test_server_id: Some(sftp_only.id().to_string()),
        }))
        .is_err(),
        "a test server needs a database access"
    );
    let test = t.env.seed_server("test-db", vec![mysql_access()]);
    block_on(bus.dispatch(UpdateDrillSettings {
        enabled: true,
        every_days: 14,
        test_server_id: Some(test.id().to_string()),
    }))
    .unwrap();
    assert_eq!(t.fakes.activity.entries().len(), 1);
    block_on(bus.dispatch(SetPlanDrill {
        plan_id: t.plan.id().to_string(),
        cadence: PlanCadenceDto {
            mode: CadenceModeDto::Every,
            every_days: Some(7),
        },
        test_server: TestServerChoiceDto {
            mode: TestServerModeDto::None,
            server_id: None,
        },
    }))
    .unwrap();
    let settings = block_on(queries(&t.env, &t.fakes).ask(GetDrillSettings {})).unwrap();
    assert_eq!(settings.every_days, 14);
    assert_eq!(settings.test_server_id, Some(test.id().to_string()));
    assert_eq!(
        (settings.window_start_hour, settings.window_end_hour),
        (1, 6)
    );
    let plan = &settings.plans[0];
    assert_eq!(plan.effective_every_days, Some(7));
    assert_eq!(plan.test_server.mode, TestServerModeDto::None);
    assert_eq!(plan.next_due_at.as_deref(), Some("2026-11-26T03:15:00Z"));
    assert_eq!(settings.test_servers.len(), 2, "web-01 and test-db");
}

#[test]
fn the_history_lists_the_recorded_drills() {
    let t = db(&[("orders", 4), ("users", 2)]);
    block_on(
        t.fakes
            .pipeline(&t.env)
            .run(job(&t.version), CancellationToken::new()),
    )
    .unwrap();
    let page = block_on(queries(&t.env, &t.fakes).ask(ListDrills {
        version_id: Some(t.version.id().to_string()),
        ..ListDrills::default()
    }))
    .unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].outcome, "passed");
    assert_eq!(page.items[0].method, "sqlite");
}
