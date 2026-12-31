//! Restore pipeline over the in-memory fakes (SDD §10.7).

use arka_domain::execution::PhaseOutcome;
use arka_domain::inventory::Server;
use arka_domain::restore::{ItemState, RestorePhase, RestoreState};
use arka_domain::shared::RestoreId;
use arka_domain::tasks::BackupPlan;
use futures::executor::block_on;
use pretty_assertions::assert_eq;
use tokio_util::sync::CancellationToken;

use crate::commands::{RestoreItemInput, RestoreTargetInput, StartRestore};
use crate::dto::{AccessKindDto, ConflictPolicyDto, DbRestoreModeDto};
use crate::ports::{ConnectorError, ConnectorErrorKind, ManifestTable, VersionManifest};
use crate::testing::{FakeBackup, FakeEntry, TestEnv, mysql_access, sftp_access};

const DUMP: &[u8] = b"--\n-- Table structure for table `orders`\n--\nDROP TABLE IF EXISTS `orders`;\nCREATE TABLE `orders` (id INT);\nINSERT INTO `orders` VALUES (1),(2);\n";

struct Fixture {
    env: TestEnv,
    server: Server,
    db_plan: BackupPlan,
    files_plan: BackupPlan,
}

fn fixture() -> Fixture {
    let env = TestEnv::new();
    let server = env.seed_server(
        "web-01",
        vec![
            mysql_access(),
            sftp_access(Some(crate::testing::FINGERPRINT)),
        ],
    );
    let db_plan = env.seed_db_plan(&server, "shop");
    let files_plan = env.seed_files_plan(&server, "/var/www");
    env.secrets.insert("arka/web-01/mysql", "pw");
    env.secrets.insert("arka/web-01/sftp", "pw");
    Fixture {
        env,
        server,
        db_plan,
        files_plan,
    }
}

impl Fixture {
    fn db_version(&self) -> arka_domain::catalog::BackupVersion {
        self.env.seed_restorable_version_with(
            &self.db_plan,
            &[FakeEntry::file("db/shop.sql", DUMP)],
            Some(VersionManifest {
                kind: "database".into(),
                database: Some("shop".into()),
                tables: vec![ManifestTable {
                    name: "orders".into(),
                    rows: Some(2),
                    bytes: None,
                }],
                ..VersionManifest::default()
            }),
        )
    }

    fn files_version(&self) -> arka_domain::catalog::BackupVersion {
        self.env.seed_restorable_version(
            &self.files_plan,
            &[
                FakeEntry::file("files/index.php", b"<?php echo 1;"),
                FakeEntry::dir("files/empty"),
                FakeEntry::file("files/src/app/a.php", b"aaaa"),
                FakeEntry::file("files/informe.pdf", b"pdf"),
                FakeEntry::link("files/link.php", "index.php"),
            ],
        )
    }

    fn replace_db(&self, version: &arka_domain::catalog::BackupVersion) -> RestoreItemInput {
        RestoreItemInput {
            version_id: version.id().to_string(),
            target: RestoreTargetInput::Database {
                server_id: self.server.id().to_string(),
                access: None,
                database: "shop".into(),
                mode: DbRestoreModeDto::ReplaceExisting,
                confirmed_name: Some("shop".into()),
                tables: None,
                file: None,
            },
        }
    }

    fn new_db(
        &self,
        version: &arka_domain::catalog::BackupVersion,
        name: &str,
    ) -> RestoreItemInput {
        RestoreItemInput {
            version_id: version.id().to_string(),
            target: RestoreTargetInput::Database {
                server_id: self.server.id().to_string(),
                access: None,
                database: name.into(),
                mode: DbRestoreModeDto::CreateNew,
                confirmed_name: None,
                tables: None,
                file: None,
            },
        }
    }

    fn server_files(
        &self,
        version: &arka_domain::catalog::BackupVersion,
        conflict: ConflictPolicyDto,
    ) -> RestoreItemInput {
        RestoreItemInput {
            version_id: version.id().to_string(),
            target: RestoreTargetInput::ServerFiles {
                server_id: self.server.id().to_string(),
                access: AccessKindDto::Sftp,
                root: "/var/www".into(),
                conflict,
                subset: vec![],
            },
        }
    }

    fn start(&self, items: Vec<RestoreItemInput>, safety: bool) -> RestoreId {
        block_on(self.env.restore_commands().dispatch(StartRestore {
            items,
            point_in_time: None,
            safety_backup: safety,
        }))
        .unwrap()
    }

    fn run(&self, id: RestoreId) -> RestoreState {
        self.run_with(id, CancellationToken::new())
    }

    fn run_with(&self, id: RestoreId, cancel: CancellationToken) -> RestoreState {
        block_on(self.env.restore_pipeline().execute(id, cancel)).unwrap()
    }
}

#[test]
fn database_and_files_at_once_with_a_safety_backup() {
    let fx = fixture();
    let env = &fx.env;
    env.restore.restorer.set_existing(&["shop"]);
    env.restore.restorer.set_rows("orders", 2);
    env.restore.writer.put("/var/www/index.php", b"old");
    let (db_v, files_v) = (fx.db_version(), fx.files_version());
    let id = fx.start(
        vec![
            fx.server_files(&files_v, ConflictPolicyDto::Overwrite),
            fx.replace_db(&db_v),
        ],
        true,
    );
    assert_eq!(fx.run(id), RestoreState::Succeeded);
    let job = env.restore_job(id);
    // The database first (same server), each with every phase.
    assert!(matches!(
        job.items()[0].target(),
        arka_domain::restore::RestoreTarget::ServerFiles { .. }
    ));
    for item in job.items() {
        assert_eq!(item.state(), &ItemState::Succeeded, "{item:?}");
        let phases: Vec<RestorePhase> = item.phases().iter().map(|p| p.phase()).collect();
        assert_eq!(phases, RestorePhase::ALL.to_vec(), "{item:?}");
        assert!(
            item.phases()
                .iter()
                .all(|p| p.outcome() == Some(PhaseOutcome::Completed))
        );
    }
    // Safety backup: both plans backed up first, their versions pinned and recorded.
    let mut launched = env.restore.launcher.launched();
    launched.sort();
    let mut expected = vec![fx.db_plan.id(), fx.files_plan.id()];
    expected.sort();
    assert_eq!(launched, expected);
    let safety = job.safety_backup().versions().to_vec();
    assert_eq!(safety.len(), 2);
    assert!(safety.iter().all(|v| env.version(*v).is_pinned()));
    assert_eq!(env.events_named("RestoreSafetyBackupTaken"), 1);
    // The dump ran over `shop`, the files were written (the link is a warning).
    let restored = env.restore.restorer.restored();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].0, "shop");
    assert_eq!(restored[0].1, "replace_existing");
    assert_eq!(
        env.restore.writer.file("/var/www/index.php").unwrap(),
        b"<?php echo 1;"
    );
    assert_eq!(
        env.restore.writer.file("/var/www/src/app/a.php").unwrap(),
        b"aaaa"
    );
    assert_eq!(
        env.restore
            .writer
            .meta("/var/www/src/app/a.php")
            .unwrap()
            .unix_mode,
        Some(0o644)
    );
    let files = job
        .items()
        .iter()
        .find(|i| i.version() == files_v.id())
        .unwrap();
    assert_eq!(files.outcome().items, 3);
    assert_eq!(files.warnings(), 1, "the symbolic link is not restored");
    let db = job
        .items()
        .iter()
        .find(|i| i.version() == db_v.id())
        .unwrap();
    assert_eq!(db.outcome().items, 2, "rows counted after the restore");
    assert_eq!(db.warnings(), 0);
    // Slots: Preparing and Restoring of the server.
    assert_eq!(
        env.restore.slots.acquired(),
        vec![fx.server.id(), fx.server.id()]
    );
    // Nothing is left in the staging area and no progress is published anymore.
    assert!(env.store.staging_is_empty());
    assert_eq!(env.restore.progress.active(), 0);
    assert_eq!(env.events_named("RestoreSucceeded"), 1);
    assert_eq!(env.events_named("RestoreItemSucceeded"), 2);
}

#[test]
fn conflict_policies_skip_overwrite_and_keep_both() {
    for (policy, expected) in [
        (ConflictPolicyDto::Skip, b"old".to_vec()),
        (ConflictPolicyDto::Overwrite, b"pdf".to_vec()),
        (ConflictPolicyDto::KeepBoth, b"old".to_vec()),
    ] {
        let fx = fixture();
        let env = &fx.env;
        env.restore.writer.put("/var/www/informe.pdf", b"old");
        env.restore
            .writer
            .put("/var/www/informe (restaurado 2026-11-26).pdf", b"older");
        let v = fx.files_version();
        let id = fx.start(vec![fx.server_files(&v, policy)], false);
        assert_eq!(fx.run(id), RestoreState::Succeeded, "{policy:?}");
        assert_eq!(
            env.restore.writer.file("/var/www/informe.pdf").unwrap(),
            expected,
            "{policy:?}"
        );
        let job = env.restore_job(id);
        let item = &job.items()[0];
        match policy {
            ConflictPolicyDto::Skip => {
                assert_eq!(item.outcome().skipped, 1);
                assert_eq!(item.outcome().items, 2);
            }
            ConflictPolicyDto::KeepBoth => {
                assert_eq!(
                    env.restore
                        .writer
                        .file("/var/www/informe (restaurado 2026-11-26 2).pdf")
                        .unwrap(),
                    b"pdf"
                );
                assert_eq!(item.outcome().items, 3);
            }
            ConflictPolicyDto::Overwrite => assert_eq!(item.outcome().items, 3),
        }
    }
}

/// SDD §10.7: on Windows `a:b` is written with another name, and that name is the one the
/// conflict policy looks at.
#[test]
fn names_the_target_cannot_hold_are_written_with_another_one() {
    let fx = fixture();
    let env = &fx.env;
    env.restore.writer.windows_names();
    env.restore.writer.put("/var/www/cur/2.M2%3A2,S", b"old");
    let v = env.seed_restorable_version(
        &fx.files_plan,
        &[
            FakeEntry::dir("files/a:dir"),
            FakeEntry::file("files/cur/1.M1:2,S", b"one"),
            FakeEntry::file("files/cur/2.M2:2,S", b"two"),
            FakeEntry::file("files/index.php", b"x"),
        ],
    );
    let id = fx.start(vec![fx.server_files(&v, ConflictPolicyDto::Skip)], false);
    assert_eq!(fx.run(id), RestoreState::Succeeded);
    let mut paths = env.restore.writer.paths();
    paths.sort();
    assert_eq!(
        paths,
        [
            "/var/www/cur/1.M1%3A2,S",
            "/var/www/cur/2.M2%3A2,S",
            "/var/www/index.php"
        ]
    );
    let old = env.restore.writer.file("/var/www/cur/2.M2%3A2,S").unwrap();
    assert_eq!(old, b"old");
    let job = env.restore_job(id);
    assert_eq!(job.items()[0].outcome().skipped, 1);
    assert_eq!(job.items()[0].warnings(), 1, "one for all of them");
}

/// SDD §6.3.2: a restore writes what the version has (its `.arkaignore` too) and never
/// deletes at the target what an ignore file left out of the copy.
#[test]
fn restoring_keeps_what_an_ignore_file_left_out_of_the_copy() {
    let fx = fixture();
    let env = &fx.env;
    env.restore.writer.put("/var/www/cache/big.bin", b"cached");
    env.restore.writer.put("/var/www/a.log", b"log");
    let v = fx.env.seed_restorable_version(
        &fx.files_plan,
        &[
            FakeEntry::file("files/.arkaignore", b"cache/\n*.log\n"),
            FakeEntry::file("files/index.php", b"<?php echo 1;"),
        ],
    );
    let id = fx.start(
        vec![fx.server_files(&v, ConflictPolicyDto::Overwrite)],
        false,
    );
    assert_eq!(fx.run(id), RestoreState::Succeeded);
    assert_eq!(
        env.restore.writer.file("/var/www/.arkaignore").unwrap(),
        b"cache/\n*.log\n"
    );
    assert_eq!(
        env.restore.writer.file("/var/www/cache/big.bin").unwrap(),
        b"cached"
    );
    assert_eq!(env.restore.writer.file("/var/www/a.log").unwrap(), b"log");
}

#[test]
fn files_to_a_folder_of_this_computer_need_no_slot() {
    let fx = fixture();
    let env = &fx.env;
    let v = fx.files_version();
    let id = fx.start(
        vec![RestoreItemInput {
            version_id: v.id().to_string(),
            target: RestoreTargetInput::LocalFolder {
                path: "/Users/ana/restaurado".into(),
                conflict: ConflictPolicyDto::KeepBoth,
                subset: vec!["src".into()],
            },
        }],
        true,
    );
    assert!(
        !env.restore_job(id).safety_backup().is_on(),
        "nothing is replaced"
    );
    assert_eq!(fx.run(id), RestoreState::Succeeded);
    assert_eq!(
        env.restore.writer.paths(),
        vec!["/Users/ana/restaurado/src/app/a.php".to_owned()]
    );
    assert!(env.restore.slots.acquired().is_empty());
}

#[test]
fn a_failed_create_new_drops_the_database_it_created() {
    let fx = fixture();
    let env = &fx.env;
    let v = fx.db_version();
    env.restore.restorer.fail_next_restore(ConnectorError::new(
        ConnectorErrorKind::Protocol,
        "syntax error (1064)",
    ));
    let id = fx.start(vec![fx.new_db(&v, "shop_restaurada")], true);
    assert_eq!(fx.run(id), RestoreState::Failed);
    assert_eq!(
        env.restore.restorer.dropped(),
        vec!["shop_restaurada".to_owned()]
    );
    assert!(!env.restore.restorer.exists("shop_restaurada"));
    let job = env.restore_job(id);
    let item = &job.items()[0];
    assert_eq!(item.error().unwrap().code().as_str(), "Protocol");
    let phases: Vec<(RestorePhase, Option<PhaseOutcome>)> = item
        .phases()
        .iter()
        .map(|p| (p.phase(), p.outcome()))
        .collect();
    assert_eq!(
        phases.last().copied(),
        Some((RestorePhase::Cleanup, Some(PhaseOutcome::Completed)))
    );
    assert!(phases.contains(&(RestorePhase::Restoring, Some(PhaseOutcome::Failed))));
}

#[test]
fn an_existing_database_is_never_dropped_and_create_new_refuses_it() {
    let fx = fixture();
    let env = &fx.env;
    env.restore.restorer.set_existing(&["shop", "taken"]);
    let v = fx.db_version();
    // CreateNew over an existing database: refused in Preparing, nothing dropped.
    let id = fx.start(vec![fx.new_db(&v, "taken")], false);
    assert_eq!(fx.run(id), RestoreState::Failed);
    assert_eq!(
        env.restore_job(id).items()[0]
            .error()
            .unwrap()
            .code()
            .as_str(),
        "DatabaseExists"
    );
    assert!(env.restore.restorer.dropped().is_empty());
    assert!(env.restore.restorer.restored().is_empty());
    // A ReplaceExisting that fails never drops the database.
    env.restore
        .restorer
        .fail_next_restore(ConnectorError::new(ConnectorErrorKind::Network, "lost"));
    let id = fx.start(vec![fx.replace_db(&v)], false);
    assert_eq!(fx.run(id), RestoreState::Failed);
    assert!(env.restore.restorer.dropped().is_empty());
    assert!(env.restore.restorer.exists("shop"));
}

#[test]
fn a_database_created_after_preparing_by_someone_else_is_never_dropped() {
    let fx = fixture();
    let env = &fx.env;
    let v = fx.db_version();
    // `Preparing` sees no `shop_copy`; someone creates it before `Restoring`.
    env.restore.restorer.create_after_check("shop_copy");
    let id = fx.start(vec![fx.new_db(&v, "shop_copy")], false);
    assert_eq!(fx.run(id), RestoreState::Failed);
    // The restorer refused to create it over the existing one, and Cleanup left it alone.
    assert!(env.restore.restorer.dropped().is_empty());
    assert!(env.restore.restorer.exists("shop_copy"));
    assert!(env.restore.restorer.restored().is_empty());
    let job = env.restore_job(id);
    let item = &job.items()[0];
    assert!(
        item.phases()
            .iter()
            .any(|p| p.phase() == RestorePhase::Restoring
                && p.outcome() == Some(PhaseOutcome::Failed))
    );
}

#[test]
fn one_failing_item_does_not_stop_the_others() {
    let fx = fixture();
    let env = &fx.env;
    env.restore.writer.read_only("/var/www");
    env.restore.restorer.set_rows("orders", 2);
    let (db_v, files_v) = (fx.db_version(), fx.files_version());
    let id = fx.start(
        vec![
            fx.new_db(&db_v, "shop2"),
            fx.server_files(&files_v, ConflictPolicyDto::Skip),
        ],
        false,
    );
    assert_eq!(fx.run(id), RestoreState::PartiallySucceeded);
    let job = env.restore_job(id);
    let states: Vec<&str> = job.items().iter().map(|i| i.state().as_str()).collect();
    assert_eq!(states, vec!["succeeded", "failed"]);
    assert_eq!(env.events_named("RestorePartiallySucceeded"), 1);
}

#[test]
fn a_failed_safety_backup_touches_nothing() {
    let fx = fixture();
    let env = &fx.env;
    env.restore.restorer.set_existing(&["shop"]);
    env.restore.launcher.set(fx.db_plan.id(), FakeBackup::Fail);
    let (db_v, files_v) = (fx.db_version(), fx.files_version());
    let id = fx.start(
        vec![
            fx.replace_db(&db_v),
            fx.server_files(&files_v, ConflictPolicyDto::Overwrite),
        ],
        true,
    );
    assert_eq!(fx.run(id), RestoreState::Failed);
    let job = env.restore_job(id);
    for item in job.items() {
        let e = item.error().unwrap();
        assert_eq!(e.code().as_str(), "SafetyBackupFailed");
        assert!(e.message().contains("no se ha tocado nada"), "{e}");
        assert!(!item.phase_completed(RestorePhase::Restoring));
    }
    assert!(env.restore.restorer.restored().is_empty());
    assert_eq!(env.restore.writer.writes(), 0);
}

#[test]
fn a_damaged_version_fails_in_verifying_before_writing() {
    let fx = fixture();
    let env = &fx.env;
    let v = fx.files_version();
    // The file in the destination no longer matches the registry.
    env.store.put_file(
        v.file().as_str(),
        &crate::testing::fake_archive(&[FakeEntry::file("files/x", b"tampered")], None).0,
    );
    let id = fx.start(
        vec![fx.server_files(&v, ConflictPolicyDto::Overwrite)],
        false,
    );
    assert_eq!(fx.run(id), RestoreState::Failed);
    let job = env.restore_job(id);
    let item = &job.items()[0];
    assert_eq!(item.error().unwrap().code().as_str(), "ChecksumMismatch");
    assert_eq!(env.restore.writer.writes(), 0);
    assert!(env.store.staging_is_empty());
}

#[test]
fn an_archive_escaping_its_root_is_refused() {
    let fx = fixture();
    let env = &fx.env;
    let v = env.seed_restorable_version(
        &fx.files_plan,
        &[FakeEntry::file("files/../../etc/passwd", b"x")],
    );
    let id = fx.start(
        vec![fx.server_files(&v, ConflictPolicyDto::Overwrite)],
        false,
    );
    assert_eq!(fx.run(id), RestoreState::Failed);
    assert_eq!(
        env.restore_job(id).items()[0]
            .error()
            .unwrap()
            .code()
            .as_str(),
        "VerificationFailed"
    );
    assert_eq!(env.restore.writer.writes(), 0);
}

#[test]
fn row_counts_that_differ_are_warnings() {
    let fx = fixture();
    let env = &fx.env;
    env.restore.restorer.set_rows("orders", 1);
    let v = fx.db_version();
    let id = fx.start(vec![fx.new_db(&v, "copy")], false);
    assert_eq!(fx.run(id), RestoreState::Succeeded);
    assert_eq!(env.restore_job(id).items()[0].warnings(), 1);
}

#[test]
fn cancelled_before_it_starts() {
    let fx = fixture();
    let v = fx.files_version();
    let id = fx.start(vec![fx.server_files(&v, ConflictPolicyDto::Skip)], false);
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(fx.run_with(id, cancel), RestoreState::Cancelled);
    assert_eq!(
        fx.env.restore_job(id).items()[0].state(),
        &ItemState::Skipped
    );
}

#[test]
fn cancelled_while_restoring_cleans_up() {
    let fx = fixture();
    let env = &fx.env;
    let (db_v, files_v) = (fx.db_version(), fx.files_version());
    let cancel = CancellationToken::new();
    env.restore.restorer.cancel_during_restore(cancel.clone());
    let id = fx.start(
        vec![
            fx.new_db(&db_v, "copy"),
            fx.server_files(&files_v, ConflictPolicyDto::Overwrite),
        ],
        false,
    );
    assert_eq!(fx.run_with(id, cancel), RestoreState::Cancelled);
    let job = env.restore_job(id);
    assert_eq!(job.items()[0].state(), &ItemState::Cancelled);
    assert_eq!(
        job.items()[0]
            .phases()
            .iter()
            .find(|p| p.phase() == RestorePhase::Restoring)
            .unwrap()
            .outcome(),
        Some(PhaseOutcome::Cancelled)
    );
    // The database the cancelled CreateNew created is dropped; the files never started.
    assert_eq!(env.restore.restorer.dropped(), vec!["copy".to_owned()]);
    // The files item was prepared (it is running) but never wrote anything.
    assert_eq!(job.items()[1].state(), &ItemState::Cancelled);
    assert_eq!(env.restore.writer.writes(), 0);
    assert!(env.store.staging_is_empty());
    assert_eq!(env.events_named("RestoreCancelled"), 1);
}

#[test]
fn cancelled_during_the_safety_backup() {
    let fx = fixture();
    let env = &fx.env;
    env.restore.restorer.set_existing(&["shop"]);
    // The backup never ends: the restore waits until it is cancelled.
    let pending = env.queue_run(&fx.db_plan);
    crate::ports::RunExecutor::submit(&*env.executor, pending).unwrap();
    env.restore
        .launcher
        .set(fx.db_plan.id(), FakeBackup::AlreadyRunning);
    let v = fx.db_version();
    let id = fx.start(vec![fx.replace_db(&v)], true);
    let cancel = CancellationToken::new();
    env.sleeper.cancel_while_sleeping(cancel.clone());
    assert_eq!(fx.run_with(id, cancel), RestoreState::Cancelled);
    // The backup it was waiting for is cancelled too.
    assert_eq!(env.executor.cancelled(), vec![pending]);
    assert!(env.restore.restorer.restored().is_empty());
    let job = env.restore_job(id);
    let item = &job.items()[0];
    assert_eq!(item.state(), &ItemState::Cancelled);
    assert!(
        item.phases()
            .iter()
            .any(|p| p.phase() == RestorePhase::SafetyBackup
                && p.outcome() == Some(PhaseOutcome::Cancelled))
    );
}

#[test]
fn recovery_closes_interrupted_jobs_and_resubmits_queued_ones() {
    let fx = fixture();
    let env = &fx.env;
    let v = fx.files_version();
    let queued = fx.start(vec![fx.server_files(&v, ConflictPolicyDto::Skip)], false);
    // Another folder: two active jobs never write to the same place.
    let mut elsewhere = fx.server_files(&v, ConflictPolicyDto::Overwrite);
    if let RestoreTargetInput::ServerFiles { root, .. } = &mut elsewhere.target {
        *root = "/srv/www".into();
    }
    let running = fx.start(vec![elsewhere], false);
    let mut job = env.restore_job(running);
    job.start(env.clock.now()).unwrap();
    let item = job.items()[0].id();
    job.begin_item_phase(item, RestorePhase::Restoring, env.clock.now())
        .unwrap();
    block_on(crate::ports::RestoreRepository::save(
        &*env.restores,
        &mut job,
    ))
    .unwrap();
    let resubmit = block_on(env.restore_pipeline().recover_interrupted()).unwrap();
    assert_eq!(resubmit, vec![queued]);
    let job = env.restore_job(running);
    assert_eq!(job.state(), RestoreState::Failed);
    assert_eq!(
        job.items()[0].error().unwrap().code().as_str(),
        "Interrupted"
    );
}

#[test]
fn a_job_that_is_not_queued_is_not_executed_again() {
    let fx = fixture();
    let v = fx.files_version();
    let id = fx.start(vec![fx.server_files(&v, ConflictPolicyDto::Skip)], false);
    assert_eq!(fx.run(id), RestoreState::Succeeded);
    assert!(
        block_on(
            fx.env
                .restore_pipeline()
                .execute(id, CancellationToken::new())
        )
        .is_err()
    );
}

#[test]
fn a_version_that_cannot_be_read_in_place_is_staged_and_cleaned_up() {
    let fx = fixture();
    let env = &fx.env;
    env.store.remote_only();
    let v = fx.files_version();
    let id = fx.start(
        vec![fx.server_files(&v, ConflictPolicyDto::Overwrite)],
        false,
    );
    assert_eq!(fx.run(id), RestoreState::Succeeded);
    assert_eq!(
        env.restore.writer.file("/var/www/informe.pdf").unwrap(),
        b"pdf"
    );
    let job = env.restore_job(id);
    let fetching = job.items()[0]
        .phases()
        .iter()
        .find(|p| p.phase() == RestorePhase::Fetching)
        .unwrap();
    assert_eq!(fetching.bytes().bytes(), v.stored_size().bytes());
    assert!(env.store.staging_is_empty(), "the staged copy is removed");
}

/// A cancellation in any phase leaves nothing behind: no staged copy, no database created by
/// a `CreateNew`, no file written before `Restoring`.
#[test]
fn cancellation_in_every_phase_leaves_no_garbage() {
    for phase in [
        RestorePhase::Preparing,
        RestorePhase::Fetching,
        RestorePhase::Verifying,
        RestorePhase::Restoring,
    ] {
        let fx = fixture();
        let env = &fx.env;
        env.store.remote_only();
        let (db_v, files_v) = (fx.db_version(), fx.files_version());
        let id = fx.start(
            vec![
                fx.new_db(&db_v, "copy"),
                fx.server_files(&files_v, ConflictPolicyDto::Overwrite),
            ],
            false,
        );
        let cancel = CancellationToken::new();
        env.restores.cancel_on_phase(phase, cancel.clone());
        assert_eq!(
            fx.run_with(id, cancel),
            RestoreState::Cancelled,
            "{phase:?}"
        );
        let job = env.restore_job(id);
        assert!(
            job.items()
                .iter()
                .all(|i| matches!(i.state(), ItemState::Cancelled | ItemState::Skipped)),
            "{phase:?}: {:?}",
            job.items().iter().map(|i| i.state()).collect::<Vec<_>>()
        );
        assert!(env.store.staging_is_empty(), "{phase:?}: staging left");
        assert!(
            !env.restore.restorer.exists("copy"),
            "{phase:?}: database left"
        );
        assert_eq!(env.restore.writer.writes(), 0, "{phase:?}: files written");
        // Every phase that started is closed; the item ran its cleanup if it had started.
        for item in job.items() {
            assert!(item.phases().iter().all(|p| !p.is_open()), "{phase:?}");
            if !item.phases().is_empty() {
                assert_eq!(
                    item.current_phase(),
                    Some(RestorePhase::Cleanup),
                    "{phase:?}"
                );
            }
        }
    }
}

/// Free space where it writes (SDD §10.9): the gauge says what is left.
struct FixedGauge(u64);

#[async_trait::async_trait]
impl crate::space::ports::SpaceGauge for FixedGauge {
    async fn free_at(
        &self,
        _server: Option<&Server>,
        path: &str,
    ) -> Option<(arka_domain::ops::SpacePath, arka_domain::ops::SpaceReading)> {
        Some((
            arka_domain::ops::SpacePath::new(path).unwrap(),
            arka_domain::ops::SpaceReading::new(None, arka_domain::shared::ByteSize::new(self.0))
                .unwrap(),
        ))
    }

    async fn free_for_database(
        &self,
        server: &Server,
        _access: arka_domain::inventory::AccessKind,
    ) -> Option<(arka_domain::ops::SpacePath, arka_domain::ops::SpaceReading)> {
        self.free_at(Some(server), "/var/lib/mysql").await
    }
}

#[test]
fn preparing_fails_when_the_restore_does_not_fit() {
    let fx = fixture();
    let env = &fx.env;
    let files_v = fx.files_version();
    let id = fx.start(
        vec![fx.server_files(&files_v, ConflictPolicyDto::Skip)],
        false,
    );
    let pipeline = env.restore_pipeline_with_space(Some(std::sync::Arc::new(FixedGauge(1))));
    let state = block_on(pipeline.execute(id, CancellationToken::new())).unwrap();
    assert_eq!(state, RestoreState::Failed);
    let job = env.restore_job(id);
    let item = &job.items()[0];
    assert!(
        matches!(item.state(), ItemState::Failed(e) if e.code().as_str() == "InsufficientSpace")
    );
    assert_eq!(env.restore.writer.writes(), 0, "nothing was written");
    // Enough room: it restores.
    let id = fx.start(
        vec![fx.server_files(&files_v, ConflictPolicyDto::Skip)],
        false,
    );
    let pipeline =
        env.restore_pipeline_with_space(Some(std::sync::Arc::new(FixedGauge(u64::MAX / 2))));
    let state = block_on(pipeline.execute(id, CancellationToken::new())).unwrap();
    assert_eq!(state, RestoreState::Succeeded);
}
