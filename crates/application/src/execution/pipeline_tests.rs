//! Tests of the backup pipeline with programmable fakes.

use std::num::NonZeroU32;
use std::time::Duration;

use arka_domain::DomainEvent;
use arka_domain::catalog::{ContentsSummary, DeletionReason, RetentionRule, VersionStatus};
use arka_domain::execution::{PhaseOutcome, RunErrorKind, RunPhase, RunState};
use arka_domain::shared::{ByteSize, RunId};
use arka_domain::tasks::{BackupOptions, BackupPlan, RetentionPolicy};
use arka_time::{SignedDuration, Timestamp};
use futures::executor::block_on;
use pretty_assertions::assert_eq;
use tokio_util::sync::CancellationToken;

use super::RunOutcome;
use crate::error::AppError;
use crate::ports::{
    ConnectorError, ConnectorErrorKind, IndexFileKind, IndexFileStatus, ProgressRegistry,
    StoreError,
};
use crate::testing::{TestEnv, mysql_access, sftp_access};

fn options(max_retries: u8) -> BackupOptions {
    BackupOptions::new(
        Default::default(),
        Default::default(),
        Duration::from_secs(10),
        None,
        max_retries,
    )
    .unwrap()
}

fn db_env_with(retention: RetentionPolicy, max_retries: u8) -> (TestEnv, BackupPlan) {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    env.secrets.insert("arka/web-01/mysql", "pw");
    let plan = env.seed_db_plan_with(&server, "shop", retention, options(max_retries));
    (env, plan)
}

fn db_env() -> (TestEnv, BackupPlan) {
    db_env_with(RetentionPolicy::basic(), 2)
}

fn files_env() -> (TestEnv, BackupPlan) {
    let env = TestEnv::new();
    let server = env.seed_server(
        "web-01",
        vec![sftp_access(Some(crate::testing::FINGERPRINT))],
    );
    env.secrets.insert("arka/web-01/sftp", "pw");
    let plan = env.seed_files_plan(&server, "/var/www");
    env.files
        .add_file("/var/www/index.php", b"<?php echo 'hola';");
    env.files
        .add_file("/var/www/assets/app.js", b"console.log(1)");
    env.files.add_file("/var/www/assets/app.css", b"body{}");
    env.files.add_file("/etc/passwd", b"outside the root");
    (env, plan)
}

fn execute(
    env: &TestEnv,
    plan: &BackupPlan,
    cancel: CancellationToken,
) -> (RunId, Result<RunOutcome, AppError>) {
    let id = env.queue_run(plan);
    (id, block_on(env.pipeline().execute(id, cancel)))
}

fn run_ok(env: &TestEnv, plan: &BackupPlan) -> (RunId, RunOutcome) {
    let (id, outcome) = execute(env, plan, CancellationToken::new());
    (id, outcome.unwrap())
}

/// Nothing left behind: no `.partial`, no staging, power released, progress closed.
fn assert_clean(env: &TestEnv) {
    assert!(env.store.partials_is_empty(), "no .partial left");
    assert!(env.store.staging_is_empty(), "no staging left");
    assert_eq!(env.power.active(), 0, "power assertion released");
    assert!(env.progress.snapshot().is_empty(), "progress closed");
}

fn phases(env: &TestEnv, id: RunId) -> Vec<(RunPhase, Option<PhaseOutcome>)> {
    env.run(id)
        .phases()
        .iter()
        .filter(|p| p.attempt() == env.run(id).attempt())
        .map(|p| (p.phase(), p.outcome()))
        .collect()
}

fn failed_code(outcome: &RunOutcome) -> String {
    match outcome {
        RunOutcome::Failed(e) => e.code().to_string(),
        other => panic!("expected a failure, got {other:?}"),
    }
}

// --- Success ---------------------------------------------------------------------------------

#[test]
fn database_success_records_a_verified_version() {
    let (env, plan) = db_env();
    let (id, outcome) = run_ok(&env, &plan);
    let RunOutcome::Succeeded {
        version,
        warnings,
        deleted,
    } = outcome
    else {
        panic!("expected success, got {outcome:?}");
    };
    assert_eq!((warnings, deleted), (0, 0));
    let run = env.run(id);
    assert_eq!(run.state(), RunState::Succeeded);
    assert_eq!(run.produced_version(), Some(version));
    let all_completed = RunPhase::ALL
        .iter()
        .map(|p| (*p, Some(PhaseOutcome::Completed)))
        .collect::<Vec<_>>();
    assert_eq!(phases(&env, id), all_completed);

    let v = env.version(version);
    assert_eq!(v.status(), VersionStatus::Available);
    assert_eq!(v.file().as_str(), "web-01/db-shop/2026-11-26_031500.zip");
    assert_eq!(v.original_size(), ByteSize::new(env.dumper.sql_len()));
    assert!(v.stored_size() < v.original_size());
    assert!(matches!(
        v.contents(),
        ContentsSummary::Database {
            tables: 2,
            rows: 100,
            ..
        }
    ));
    assert_eq!(v.contents().server_version(), Some("8.4.3"));
    let tables: Vec<_> = v
        .contents()
        .breakdown()
        .iter()
        .map(|i| (i.label.as_str(), i.items))
        .collect();
    assert_eq!(tables, [("orders", Some(50)), ("users", Some(50))]);
    let zip = env.store.file(v.file().as_str()).expect("committed zip");
    let text = String::from_utf8_lossy(&zip);
    assert!(text.contains("db/shop.sql") && text.contains("manifest.json"));
    let sidecar = env
        .store
        .file("web-01/db-shop/2026-11-26_031500.zip.sha256")
        .unwrap();
    assert!(String::from_utf8_lossy(&sidecar).starts_with(v.sha256().as_str()));
    assert_eq!(env.events_named("VersionRecorded"), 1);
    assert_eq!(env.events_named("RunSucceeded"), 1);
    assert_eq!(env.power.holds(), 1);
    assert_clean(&env);
}

#[test]
fn files_success_counts_vanished_files_as_warnings() {
    let (env, plan) = files_env();
    env.files.add_file("/var/www/gone.log", b"bye");
    env.files.vanish_on_open("/var/www/gone.log");
    env.files.add_file("/var/www/tmp/changing.txt", b"...");
    env.files.vanish_on_read("/var/www/tmp/changing.txt");
    let (id, outcome) = run_ok(&env, &plan);
    let RunOutcome::Succeeded {
        version, warnings, ..
    } = outcome
    else {
        panic!("expected success, got {outcome:?}");
    };
    assert_eq!(warnings, 2);
    let v = env.version(version);
    assert_eq!(v.warnings(), 2);
    let ContentsSummary::Files {
        files,
        directories,
        breakdown,
    } = v.contents()
    else {
        panic!("files contents expected");
    };
    assert_eq!((*files, *directories), (3, 2));
    let types: u64 = breakdown.iter().filter_map(|i| i.items).sum();
    assert_eq!(types, 3, "only the copied files: {breakdown:?}");
    assert!(breakdown.iter().any(|i| i.label == "PHP"), "{breakdown:?}");
    let zip = String::from_utf8_lossy(&env.store.file(v.file().as_str()).unwrap()).into_owned();
    assert!(zip.contains("files/index.php") && zip.contains("files/assets/app.js"));
    assert!(!zip.contains("passwd"), "only the root is copied");
    assert!(!zip.contains("files/gone.log") && !zip.contains("files/tmp/changing.txt"));
    // Extracting and Compressing overlap for files.
    let run = env.run(id);
    assert_eq!(run.state(), RunState::Succeeded);
    assert!(
        run.phase_completed(RunPhase::Extracting) && run.phase_completed(RunPhase::Compressing)
    );
    assert_clean(&env);
}

/// A file without read permission used to abort the whole copy (`PermissionDenied` is
/// permanent): it is a warning of the version, like a file that vanished (SDD §10.3).
#[test]
fn unreadable_files_are_warnings_not_failures() {
    let (env, plan) = files_env();
    env.files.fail_next_open(ConnectorError::new(
        ConnectorErrorKind::PermissionDenied,
        "/var/www/assets/app.css: Permission denied (os error 13)",
    ));
    let (_, outcome) = run_ok(&env, &plan);
    let RunOutcome::Succeeded {
        version, warnings, ..
    } = outcome
    else {
        panic!("expected success, got {outcome:?}");
    };
    assert_eq!(warnings, 1);
    let v = env.version(version);
    assert_eq!(v.warnings(), 1);
    let ContentsSummary::Files { files, .. } = v.contents() else {
        panic!("files contents expected");
    };
    assert_eq!(*files, 2, "the other files are copied");
    assert_clean(&env);
}

/// A file whose name the zip cannot hold used to be left out with a warning, and the version
/// passed for a good one (issue #168): the copy fails and says which file.
#[test]
fn a_name_the_zip_cannot_hold_fails_the_run_and_says_which() {
    let (env, plan) = files_env();
    env.files.add_file("/var/www/a%5Cb.txt", b"one");
    env.files.add_file(r"/var/www/a\b.txt", b"two");
    let (_, outcome) = run_ok(&env, &plan);
    assert_eq!(failed_code(&outcome), "NameNotStorable");
    let RunOutcome::Failed(e) = &outcome else {
        unreachable!()
    };
    assert!(e.message().contains("b.txt"), "{}", e.message());
    assert!(env.versions.all().is_empty());
    assert_clean(&env);
}

/// Folders the listing could not read reach the version as warnings (they used to be only
/// logged, so the version looked complete).
#[test]
fn listing_warnings_reach_the_version() {
    let (env, plan) = files_env();
    env.files.fail_in_listing(ConnectorError::new(
        ConnectorErrorKind::PermissionDenied,
        "/var/www/private: Permission denied (os error 13)",
    ));
    let (_, outcome) = run_ok(&env, &plan);
    let RunOutcome::Succeeded {
        version, warnings, ..
    } = outcome
    else {
        panic!("expected success, got {outcome:?}");
    };
    assert_eq!(warnings, 1);
    assert_eq!(env.version(version).warnings(), 1);
    assert_clean(&env);
}

/// Any other error in the middle of a listing still fails the attempt.
/// SDD §6.3.2: the `.arkaignore` of the source is copied, what it excludes is not, and an
/// invalid rule is a warning of the version, never a failure.
#[test]
fn ignore_files_exclude_and_invalid_rules_are_warnings() {
    let (env, plan) = files_env();
    env.files
        .add_file("/var/www/.arkaignore", b"assets/\n*.log\nbad[\n");
    env.files.add_file("/var/www/debug.log", b"0123456789");
    let (_, outcome) = run_ok(&env, &plan);
    let RunOutcome::Succeeded {
        version, warnings, ..
    } = outcome
    else {
        panic!("expected success, got {outcome:?}");
    };
    assert_eq!(warnings, 1, "the invalid rule");
    let v = env.version(version);
    let ContentsSummary::Files { files, .. } = v.contents() else {
        panic!("files contents expected");
    };
    assert_eq!(*files, 2, "index.php and the .arkaignore itself");
    let zip = String::from_utf8_lossy(&env.store.file(v.file().as_str()).unwrap()).into_owned();
    assert!(zip.contains("files/.arkaignore") && zip.contains("files/index.php"));
    assert!(!zip.contains("files/assets") && !zip.contains("debug.log"));
    assert_clean(&env);
}

#[test]
fn a_broken_listing_fails() {
    let (env, plan) = files_env();
    env.files.fail_in_listing(ConnectorError::new(
        ConnectorErrorKind::Protocol,
        "unexpected packet",
    ));
    let (_, outcome) = run_ok(&env, &plan);
    assert_eq!(failed_code(&outcome), "Protocol");
    assert_clean(&env);
}

// --- Errors and retries -------------------------------------------------------------------

#[test]
fn transient_failure_is_retried_and_succeeds() {
    let (env, plan) = db_env();
    env.dumper.fail_next_dump(ConnectorError::new(
        ConnectorErrorKind::Network,
        "connection reset",
    ));
    let (id, outcome) = run_ok(&env, &plan);
    assert!(
        matches!(outcome, RunOutcome::Succeeded { .. }),
        "{outcome:?}"
    );
    let run = env.run(id);
    assert_eq!(run.attempt(), 2);
    assert_eq!(env.dumper.dumps(), 2);
    assert_eq!(env.events_named("RunRetrying"), 1);
    let slept = env.sleeper.slept();
    assert_eq!(slept.len(), 1);
    assert!(slept[0] >= Duration::from_secs(30), "back-off base");
    // The failed attempt was cleaned up too.
    let first: Vec<_> = run
        .phases()
        .iter()
        .filter(|p| p.attempt() == 1)
        .map(|p| (p.phase(), p.outcome()))
        .collect();
    assert!(first.contains(&(RunPhase::Extracting, Some(PhaseOutcome::Failed))));
    assert!(first.contains(&(RunPhase::Cleanup, Some(PhaseOutcome::Completed))));
    assert_eq!(env.versions.all().len(), 1);
    assert_clean(&env);
}

#[test]
fn permanent_failure_is_not_retried() {
    let (env, plan) = db_env();
    env.dumper.fail_next_dump(ConnectorError::new(
        ConnectorErrorKind::Auth,
        "access denied",
    ));
    let (id, outcome) = run_ok(&env, &plan);
    assert_eq!(failed_code(&outcome), "AuthFailed");
    let run = env.run(id);
    assert_eq!(run.state(), RunState::Failed);
    assert_eq!(run.error().map(|e| e.kind()), Some(RunErrorKind::Permanent));
    assert_eq!(env.dumper.dumps(), 1);
    assert!(env.sleeper.slept().is_empty());
    assert!(env.versions.all().is_empty());
    assert!(env.store.zip_files().is_empty());
    assert!(phases(&env, id).contains(&(RunPhase::Cleanup, Some(PhaseOutcome::Completed))));
    assert_clean(&env);
}

#[test]
fn transient_failures_end_as_failed_when_retries_run_out() {
    let (env, plan) = db_env_with(RetentionPolicy::basic(), 1);
    for _ in 0..2 {
        env.dumper
            .fail_next_dump(ConnectorError::new(ConnectorErrorKind::Timeout, "10 s"));
    }
    let (id, outcome) = run_ok(&env, &plan);
    assert_eq!(failed_code(&outcome), "Timeout");
    assert_eq!(env.run(id).attempt(), 2);
    assert_eq!(env.dumper.dumps(), 2);
    assert_eq!(env.sleeper.slept().len(), 1);
    assert_clean(&env);
}

#[test]
fn a_failure_never_runs_retention_nor_deletes_anything() {
    let (env, plan) = db_env_with(RetentionPolicy::keep_last_n(NonZeroU32::new(2).unwrap()), 0);
    let now = env.clock.now();
    let seeded: Vec<_> = (1..=6)
        .map(|d| env.seed_version(&plan, now - SignedDuration::from_hours(24 * (d)), 100))
        .collect();
    env.dumper.fail_next_dump(ConnectorError::new(
        ConnectorErrorKind::PermissionDenied,
        "no SELECT",
    ));
    let (id, outcome) = run_ok(&env, &plan);
    assert_eq!(failed_code(&outcome), "PermissionDenied");
    for v in &seeded {
        assert_eq!(env.version(v.id()).status(), VersionStatus::Available);
        assert!(env.store.has_file(v.file().as_str()));
    }
    assert_eq!(env.events_named("VersionDeleted"), 0);
    assert!(
        !env.run(id)
            .phases()
            .iter()
            .any(|p| p.phase() == RunPhase::Retention)
    );
    assert_clean(&env);
}

#[test]
fn failed_verification_does_not_record_a_version() {
    let (env, plan) = db_env();
    env.archiver.corrupt_on_verify();
    let (_, outcome) = run_ok(&env, &plan);
    assert_eq!(failed_code(&outcome), "VerificationFailed");
    assert!(env.versions.all().is_empty());
    assert!(env.store.zip_files().is_empty(), "never renamed");
    assert!(
        !env.store
            .has_file("web-01/db-shop/2026-11-26_031500.zip.sha256")
    );
    assert_clean(&env);
}

#[test]
fn not_enough_disk_fails_in_preparing() {
    let (env, plan) = db_env();
    env.store.set_free(100);
    let (id, outcome) = run_ok(&env, &plan);
    let RunOutcome::Failed(error) = &outcome else {
        panic!("expected failure, got {outcome:?}");
    };
    assert_eq!(error.code().as_str(), "InsufficientSpace");
    assert!(
        error
            .message()
            .starts_with("Sin espacio en el repositorio: faltan ~")
    );
    assert_eq!(env.dumper.dumps(), 0, "nothing was extracted");
    assert_eq!(
        phases(&env, id),
        vec![
            (RunPhase::Preparing, Some(PhaseOutcome::Failed)),
            (RunPhase::Cleanup, Some(PhaseOutcome::Completed)),
        ]
    );
    assert_clean(&env);
}

#[test]
fn unmounted_repository_and_missing_secret_are_permanent() {
    let (env, plan) = db_env();
    env.store.unmount();
    let (_, outcome) = run_ok(&env, &plan);
    assert_eq!(failed_code(&outcome), "RepositoryUnavailable");

    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let plan = env.seed_db_plan(&server, "shop");
    let (_, outcome) = run_ok(&env, &plan);
    assert_eq!(failed_code(&outcome), "SecretMissing");
    assert_clean(&env);
}

#[test]
fn commit_failure_cleans_the_partial() {
    let (env, plan) = db_env();
    env.store.fail_store(StoreError::DiskFull("ENOSPC".into()));
    let (_, outcome) = run_ok(&env, &plan);
    assert_eq!(failed_code(&outcome), "DiskFull");
    assert!(env.versions.all().is_empty());
    assert!(
        !env.store
            .has_file("web-01/db-shop/2026-11-26_031500.zip.sha256")
    );
    assert_clean(&env);
}

#[test]
fn internal_errors_still_clean_up_and_fail_the_run() {
    let (env, plan) = db_env();
    env.runs.fail_on_phase(RunPhase::Verifying);
    let (id, outcome) = execute(&env, &plan, CancellationToken::new());
    assert_eq!(outcome.unwrap_err().code(), "repository");
    let run = env.run(id);
    assert_eq!(run.state(), RunState::Failed);
    assert_eq!(
        run.error().map(|e| e.code().to_string()).as_deref(),
        Some("Internal")
    );
    assert!(env.versions.all().is_empty());
    assert_clean(&env);
}

/// The version is registered: a hiccup of the database afterwards neither fails the run nor
/// leaves it active (its plan would never copy again), and the staging is removed.
#[test]
fn a_run_with_its_version_registered_always_ends_succeeded() {
    for phase in [RunPhase::Retention, RunPhase::Cleanup] {
        let (env, plan) = db_env();
        env.runs.fail_on_phase(phase);
        let (id, outcome) = run_ok(&env, &plan);
        assert!(
            matches!(outcome, RunOutcome::Succeeded { .. }),
            "{phase:?}: {outcome:?}"
        );
        assert_eq!(env.run(id).state(), RunState::Succeeded, "{phase:?}");
        assert_eq!(env.events_named("RunSucceeded"), 1);
        assert_eq!(env.versions.all().len(), 1);
        assert_clean(&env);
    }
}

#[test]
fn orphan_partials_of_the_plan_are_removed() {
    let (env, plan) = db_env();
    env.store
        .put_orphan_partial("web-01/db-shop/2026-11-20_031500.zip.partial");
    run_ok(&env, &plan);
    assert_clean(&env);
}

// --- Cancellation ---------------------------------------------------------------------------

fn assert_cancelled(
    env: &TestEnv,
    id: RunId,
    outcome: Result<RunOutcome, AppError>,
    phase: RunPhase,
) {
    assert_eq!(
        outcome.unwrap(),
        RunOutcome::Cancelled,
        "cancelled in {phase}"
    );
    let run = env.run(id);
    assert_eq!(
        run.state(),
        RunState::Cancelled,
        "state after cancelling in {phase}"
    );
    assert!(
        env.versions.all().is_empty(),
        "no version when cancelled in {phase}"
    );
    assert!(
        env.store.zip_files().is_empty(),
        "no zip when cancelled in {phase}"
    );
    assert!(
        run.phases()
            .iter()
            .any(|p| p.phase() == RunPhase::Cleanup && p.is_completed()),
        "cleanup ran when cancelled in {phase}"
    );
    assert!(
        run.phases()
            .iter()
            .any(|p| p.phase() == phase && p.outcome() == Some(PhaseOutcome::Cancelled)),
        "{phase} closed as cancelled"
    );
    assert_eq!(env.events_named("RunCancellationRequested"), 1);
    assert_eq!(env.events_named("RunCancelled"), 1);
    assert_clean(env);
}

#[test]
fn cancellation_in_every_phase_of_a_database_run() {
    for phase in [
        RunPhase::Preparing,
        RunPhase::Extracting,
        RunPhase::Compressing,
        RunPhase::Verifying,
        RunPhase::Storing,
    ] {
        let (env, plan) = db_env();
        let token = CancellationToken::new();
        env.runs.cancel_on_phase(phase, token.clone());
        let (id, outcome) = execute(&env, &plan, token);
        assert_cancelled(&env, id, outcome, phase);
    }
}

#[test]
fn cancellation_in_every_phase_of_a_files_run() {
    for phase in [
        RunPhase::Preparing,
        RunPhase::Extracting,
        RunPhase::Compressing,
        RunPhase::Verifying,
        RunPhase::Storing,
    ] {
        let (env, plan) = files_env();
        let token = CancellationToken::new();
        env.runs.cancel_on_phase(phase, token.clone());
        let (id, outcome) = execute(&env, &plan, token);
        assert_cancelled(&env, id, outcome, phase);
    }
}

#[test]
fn cancellation_after_the_delivery_still_records_the_version() {
    // From `Storing` on the version exists in the destination: the run completes.
    let (env, plan) = db_env();
    let token = CancellationToken::new();
    env.runs
        .cancel_on_phase(RunPhase::Cataloging, token.clone());
    let (id, outcome) = execute(&env, &plan, token);
    assert!(
        matches!(outcome.unwrap(), RunOutcome::Succeeded { .. }),
        "the delivered version is recorded"
    );
    assert_eq!(env.run(id).state(), RunState::Succeeded);
    assert_eq!(env.versions.all().len(), 1);
    assert_eq!(env.store.zip_files().len(), 1);
    assert_clean(&env);
}

#[test]
fn cancelled_before_start_never_runs() {
    let (env, plan) = db_env();
    let token = CancellationToken::new();
    token.cancel();
    let (id, outcome) = execute(&env, &plan, token);
    assert_eq!(outcome.unwrap(), RunOutcome::Cancelled);
    let run = env.run(id);
    assert_eq!(run.state(), RunState::Cancelled);
    assert!(run.phases().is_empty());
    assert_eq!(env.power.holds(), 0);
    assert_eq!(env.dumper.dumps(), 0);
}

#[test]
fn cancellation_during_back_off_ends_cancelled() {
    let (env, plan) = db_env();
    env.dumper
        .fail_next_dump(ConnectorError::new(ConnectorErrorKind::Network, "reset"));
    let token = CancellationToken::new();
    env.sleeper.cancel_while_sleeping(token.clone());
    let (id, outcome) = execute(&env, &plan, token);
    assert_eq!(outcome.unwrap(), RunOutcome::Cancelled);
    let run = env.run(id);
    assert_eq!(run.state(), RunState::Cancelled);
    assert_eq!(env.events_named("RunFailed"), 0);
    assert_eq!(env.dumper.dumps(), 1);
    assert_clean(&env);
}

#[test]
fn only_queued_runs_can_be_executed() {
    let (env, plan) = db_env();
    let (id, _) = run_ok(&env, &plan);
    let err = block_on(env.pipeline().execute(id, CancellationToken::new())).unwrap_err();
    assert_eq!(err.message_key(), "errors.validation.invalidTransition");
}

// --- Retention ------------------------------------------------------------------------------

#[test]
fn retention_deletes_exactly_what_the_evaluator_says() {
    let (env, plan) = db_env_with(RetentionPolicy::keep_last_n(NonZeroU32::new(3).unwrap()), 0);
    let now = env.clock.now();
    // 5, 4, 3, 2, 1 days ago; the oldest is pinned.
    let seeded: Vec<_> = (1..=5)
        .rev()
        .map(|d| env.seed_version(&plan, now - SignedDuration::from_hours(24 * (d)), 100))
        .collect();
    let mut pinned = env.version(seeded[0].id());
    pinned.pin(now).unwrap();
    block_on(crate::ports::VersionRepository::save(
        &*env.versions,
        &mut pinned,
    ))
    .unwrap();

    let (_, outcome) = run_ok(&env, &plan);
    let RunOutcome::Succeeded {
        version, deleted, ..
    } = outcome
    else {
        panic!("expected success, got {outcome:?}");
    };
    assert_eq!(deleted, 2);
    // Newest first: new, 1d, 2d kept by keep_last 3; 5d pinned; 3d and 4d deleted.
    let deleted_ids: Vec<_> = env
        .versions
        .all()
        .into_iter()
        .filter(|v| v.status().is_deleted())
        .map(|v| v.id())
        .collect();
    assert_eq!(deleted_ids, vec![seeded[1].id(), seeded[2].id()]);
    for v in [&seeded[1], &seeded[2]] {
        assert!(matches!(
            env.version(v.id()).status(),
            VersionStatus::Deleted {
                reason: DeletionReason::Retention {
                    rule: RetentionRule::KeepRules
                },
                ..
            }
        ));
        assert!(!env.store.has_file(v.file().as_str()), "file deleted");
    }
    assert_eq!(
        env.version(version).status(),
        VersionStatus::Available,
        "the new version is kept"
    );
    assert!(
        env.version(seeded[0].id()).status().is_available(),
        "pinned is kept"
    );
    assert_eq!(env.events_named("VersionDeleted"), 2);
    assert_clean(&env);
}

#[test]
fn retention_never_deletes_the_new_version_and_reports_the_quota() {
    // At most 1 byte: everything but the protected new version goes, and it still does
    // not fit → RetentionQuotaExceeded.
    let policy =
        RetentionPolicy::new(None, None, None, Some(ByteSize::new(1)), NonZeroU32::MIN).unwrap();
    let (env, plan) = db_env_with(policy, 0);
    let now = env.clock.now();
    for d in 1..=3 {
        env.seed_version(&plan, now - SignedDuration::from_hours(24 * (d)), 100);
    }
    let (_, outcome) = run_ok(&env, &plan);
    let RunOutcome::Succeeded {
        version, deleted, ..
    } = outcome
    else {
        panic!("expected success, got {outcome:?}");
    };
    assert_eq!(deleted, 3);
    assert!(env.version(version).status().is_available());
    let quota: Vec<_> = env
        .events()
        .into_iter()
        .filter(|e| matches!(e, DomainEvent::RetentionQuotaExceeded { .. }))
        .collect();
    assert_eq!(quota.len(), 1);
    assert!(
        matches!(quota[0], DomainEvent::RetentionQuotaExceeded { limit, .. } if limit == ByteSize::new(1))
    );
}

#[test]
fn deleted_versions_are_not_touched_again_by_retention() {
    let (env, plan) = db_env_with(RetentionPolicy::keep_last_n(NonZeroU32::MIN), 0);
    let now = env.clock.now();
    let old = env.seed_version(&plan, now - SignedDuration::from_hours(216), 100);
    env.seed_deleted(&old);
    let (_, outcome) = run_ok(&env, &plan);
    assert!(matches!(outcome, RunOutcome::Succeeded { deleted: 0, .. }));
    assert_eq!(env.events_named("VersionDeleted"), 0);
}

/// `PinVersion` lands after retention listed the versions but before it deletes them: the
/// pinned version must survive (file and row) and stay pinned.
#[test]
fn a_version_pinned_while_retention_runs_is_not_deleted() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use arka_domain::catalog::BackupVersion;
    use arka_domain::shared::{PlanId, VersionId};
    use async_trait::async_trait;

    use super::{BackoffPolicy, BackupPipeline, PipelineDeps};
    use crate::ports::{RepoError, VersionRepository};

    struct PinAfterListing {
        inner: Arc<dyn VersionRepository>,
        target: VersionId,
        now: Timestamp,
        calls: AtomicUsize,
    }

    #[async_trait]
    impl VersionRepository for PinAfterListing {
        async fn get(&self, id: VersionId) -> Result<Option<BackupVersion>, RepoError> {
            self.inner.get(id).await
        }
        async fn list_by_plan(&self, plan: PlanId) -> Result<Vec<BackupVersion>, RepoError> {
            let listed = self.inner.list_by_plan(plan).await?;
            // 1st call: version naming; 2nd call: retention.
            if self.calls.fetch_add(1, Ordering::SeqCst) == 1 {
                let mut v = self.inner.get(self.target).await?.unwrap();
                v.pin(self.now).unwrap();
                self.inner.save(&mut v).await?;
            }
            Ok(listed)
        }
        async fn list_by_destination(
            &self,
            destination: arka_domain::shared::DestinationId,
        ) -> Result<Vec<BackupVersion>, RepoError> {
            self.inner.list_by_destination(destination).await
        }
        async fn has_dedup_versions(
            &self,
            destination: arka_domain::shared::DestinationId,
        ) -> Result<bool, RepoError> {
            self.inner.has_dedup_versions(destination).await
        }
        async fn save(&self, version: &mut BackupVersion) -> Result<(), RepoError> {
            self.inner.save(version).await
        }
    }

    let (env, plan) = db_env_with(RetentionPolicy::keep_last_n(NonZeroU32::MIN), 0);
    let now = env.clock.now();
    let old = env.seed_version(&plan, now - SignedDuration::from_hours(72), 100);
    let pipeline = BackupPipeline::new(PipelineDeps {
        runs: env.runs.clone(),
        versions: Arc::new(PinAfterListing {
            inner: env.versions.clone(),
            target: old.id(),
            now,
            calls: AtomicUsize::new(0),
        }),
        outbox: env.outbox.clone(),
        secrets: env.secrets.clone(),
        connectors: env.ctx.connectors.clone(),
        archiver: env.archiver.clone(),
        staging: env.store.clone(),
        destination: env.store.clone(),
        clock: env.clock.clone(),
        sleeper: env.sleeper.clone(),
        calendar: env.ctx.calendar.clone(),
        progress: env.progress.clone(),
        power: env.power.clone(),
        backoff: BackoffPolicy::default(),
    });
    let id = env.queue_run(&plan);
    let outcome = block_on(pipeline.execute(id, CancellationToken::new())).unwrap();
    assert!(
        matches!(outcome, RunOutcome::Succeeded { deleted: 0, .. }),
        "{outcome:?}"
    );
    let old = env.version(old.id());
    assert!(old.is_pinned(), "the pin is kept");
    assert!(old.status().is_available());
    assert!(
        env.store.has_file(old.file().as_str()),
        "the pinned file is kept"
    );
}

// --- Run timeout -----------------------------------------------------------------------------

fn options_with_timeout(max_retries: u8) -> BackupOptions {
    BackupOptions::new(
        Default::default(),
        Default::default(),
        Duration::from_secs(10),
        Some(Duration::from_secs(600)),
        max_retries,
    )
    .unwrap()
}

/// A stuck dump must not block its server forever: the attempt fails as `Transient`
/// (`Timeout`) when `run_timeout` expires, everything is cleaned and the run is retried.
#[test]
fn a_hung_attempt_times_out_cleans_up_and_is_retried() {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    env.secrets.insert("arka/web-01/mysql", "pw");
    let plan = env.seed_db_plan_with(
        &server,
        "shop",
        RetentionPolicy::basic(),
        options_with_timeout(1),
    );
    env.dumper.hang_next_dump();
    let (id, outcome) = run_ok(&env, &plan);
    assert!(
        matches!(outcome, RunOutcome::Succeeded { .. }),
        "{outcome:?}"
    );
    let run = env.run(id);
    assert_eq!(run.attempt(), 2);
    assert!(env.sleeper.slept().contains(&Duration::from_secs(600)));
    assert_eq!(env.dumper.dumps(), 2);
    assert_clean(&env);
}

#[test]
fn a_hung_attempt_without_retries_fails_with_timeout() {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    env.secrets.insert("arka/web-01/mysql", "pw");
    let plan = env.seed_db_plan_with(
        &server,
        "shop",
        RetentionPolicy::basic(),
        options_with_timeout(0),
    );
    env.dumper.hang_next_dump();
    let (id, outcome) = run_ok(&env, &plan);
    assert_eq!(failed_code(&outcome), "Timeout");
    let RunOutcome::Failed(error) = outcome else {
        unreachable!()
    };
    assert_eq!(error.kind(), RunErrorKind::Transient);
    assert_eq!(env.run(id).state(), RunState::Failed);
    assert!(env.versions.all().is_empty(), "no version recorded");
    assert!(env.store.zip_files().is_empty(), "no file left");
    assert_clean(&env);
}

/// "Cancelar" must work even when the connector is stuck and never looks at the token.
#[test]
fn a_hung_attempt_can_still_be_cancelled() {
    let (env, plan) = db_env();
    env.dumper.hang_next_dump();
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        trigger.cancel();
    });
    let (id, outcome) = execute(&env, &plan, cancel);
    canceller.join().unwrap();
    assert_eq!(outcome.unwrap(), RunOutcome::Cancelled);
    assert_eq!(env.run(id).state(), RunState::Cancelled);
    assert_clean(&env);
}

// --- Index of the version (SDD §12.3) --------------------------------------------------------

/// The pipeline writes one row per file with its status and fingerprint, the warnings and
/// the log, adds the index as the last entry of the zip and delivers it next to the zip.
#[test]
fn files_versions_get_an_index_with_every_status() {
    let (env, plan) = files_env();
    env.files.add_file("/var/www/gone.log", b"bye");
    env.files.vanish_on_open("/var/www/gone.log");
    env.files.add_file("/var/www/config.php", b"<?php 1;");
    env.files
        .change_on_read("/var/www/config.php", b"<?php 1; // edited");
    env.files.add_file("/var/www/secret.key", b"k");
    let (_, outcome) = run_ok(&env, &plan);
    let RunOutcome::Succeeded { version, .. } = outcome else {
        panic!("expected success, got {outcome:?}");
    };
    let v = env.version(version);
    let written = env.restore.index.all_written();
    assert_eq!(written.len(), 1);
    let data = &written[0].1;
    assert!(data.finished);
    let row = |p: &str| {
        data.files
            .iter()
            .find(|f| f.path == p)
            .unwrap_or_else(|| panic!("{p}: {:?}", data.files))
    };
    assert_eq!(row("index.php").status, IndexFileStatus::Stored);
    assert_eq!(
        row("index.php").zip_entry.as_deref(),
        Some("files/index.php")
    );
    assert_eq!(row("index.php").sha256.as_ref().map(String::len), Some(64));
    assert_eq!(
        row("index.php").stored_size,
        Some(9),
        "half of 18 bytes in the fake"
    );
    assert_eq!(row("index.php").owner.as_deref(), Some("ana"));
    assert_eq!(row("gone.log").status, IndexFileStatus::Vanished);
    assert!(row("gone.log").sha256.is_none());
    assert_eq!(row("config.php").status, IndexFileStatus::Changed);
    assert_eq!(row("config.php").size, 18, "the bytes actually copied");
    assert_eq!(row("assets").kind, IndexFileKind::Dir);
    let meta = &data.meta;
    assert_eq!(meta.backup.version_id, v.id().to_string());
    assert_eq!(meta.backup.kind, "files");
    assert_eq!(meta.backup.trigger, "manual");
    assert_eq!(meta.host.name, "Mac mini de prueba");
    assert_eq!(meta.server.name, "web-01");
    assert_eq!(meta.plan.name, plan.name().as_str());
    let codes: Vec<&str> = meta.warnings.iter().map(|w| w.code.as_str()).collect();
    assert_eq!(codes, vec!["FileChanged", "FileVanished"]);
    assert!(
        meta.log
            .iter()
            .any(|l| l.message.starts_with("Preparación: completada"))
    );
    assert!(
        meta.phases
            .iter()
            .any(|p| p.phase == "compressing" && p.finished_at.is_none())
    );
    // Last entry of the zip, and next to it.
    let zip = String::from_utf8_lossy(&env.store.file(v.file().as_str()).unwrap()).into_owned();
    let index_at = zip.find(".arka/index.sqlite").expect("index in the zip");
    assert!(
        index_at > zip.find("manifest.json").unwrap(),
        "after the manifest"
    );
    assert!(env.store.has_file(&crate::testing::index_path(v.file())));
    assert_clean(&env);
}

/// A database version indexes the `.sql`, every table with its details and the content
/// fingerprint.
#[test]
fn database_versions_index_their_tables() {
    let (env, plan) = db_env();
    let (_, outcome) = run_ok(&env, &plan);
    let RunOutcome::Succeeded { version, .. } = outcome else {
        panic!("expected success, got {outcome:?}");
    };
    let data = env.restore.index.all_written().remove(0).1;
    assert_eq!(data.files.len(), 1);
    assert_eq!(data.files[0].path, "shop.sql");
    assert_eq!(data.files[0].zip_entry.as_deref(), Some("db/shop.sql"));
    assert_eq!(data.meta.backup.sha256_of_content, data.files[0].sha256);
    let tables: Vec<(&str, Option<u64>, Option<&str>)> = data
        .meta
        .tables
        .iter()
        .map(|t| (t.name.as_str(), t.rows, t.engine.as_deref()))
        .collect();
    assert_eq!(
        tables,
        vec![
            ("orders", Some(50), Some("InnoDB")),
            ("users", Some(50), Some("InnoDB"))
        ]
    );
    assert_eq!(data.meta.server.server_version.as_deref(), Some("8.4.3"));
    let v = env.version(version);
    assert!(env.store.has_file(&crate::testing::index_path(v.file())));
}

/// An index that cannot be written fails the attempt like any staging error: nothing is
/// delivered and nothing is left behind.
#[test]
fn a_failing_index_fails_the_attempt_and_cleans_up() {
    let (env, plan) = files_env();
    env.restore
        .index
        .fail_create(crate::ports::IndexError::Io("disk full".into()));
    let (_, outcome) = run_ok(&env, &plan);
    assert_eq!(failed_code(&outcome), "IndexFailed");
    assert!(env.store.zip_files().is_empty());
    assert_clean(&env);
}

// --- Preparing telemetry ---------------------------------------------------------------------

/// The listing of a files source is observed: Preparing tells what the walk found.
#[test]
fn files_listing_is_observed_while_preparing() {
    let (env, plan) = files_env();
    run_ok(&env, &plan);
    let reports = env.files.listing_reports();
    assert_eq!(reports.len(), 1, "the pipeline lists through list_observed");
    assert_eq!(reports[0].files, 3);
    assert_eq!(reports[0].current_dir, "/var/www");
    assert_clean(&env);
}

/// Issue #57: a source of many files goes through the temporary listing (never a
/// `Vec<RemoteEntry>`) and its index rows are written to the sink in bounded batches while
/// the zip is compressed.
#[test]
fn many_files_use_the_listing_spill_and_write_the_index_in_batches() {
    let (env, plan) = files_env();
    for i in 0..20_000 {
        env.files.add_file(
            &format!("/var/www/bulk/file-{i:05}.txt"),
            format!("content {i}").as_bytes(),
        );
    }
    let (id, outcome) = run_ok(&env, &plan);
    assert!(
        matches!(outcome, RunOutcome::Succeeded { .. }),
        "{outcome:?}"
    );
    let written = env.store.staging_written(id);
    assert!(
        written.iter().any(|name| name == "listing.rows"),
        "the listing was spilled to the staging area: {written:?}"
    );
    assert!(
        written.iter().any(|name| name == "manifest.entries"),
        "the manifest list was streamed too: {written:?}"
    );
    let batches = env.restore.index.write_batches();
    let sizes: Vec<usize> = batches.iter().flat_map(|(_, b)| b.clone()).collect();
    assert!(
        sizes.len() > 1,
        "the index was written in more than one batch: {sizes:?}"
    );
    assert!(
        sizes.iter().all(|n| *n <= super::pipeline::INDEX_BATCH),
        "no batch exceeds the limit: {sizes:?}"
    );
    assert!(
        sizes.contains(&super::pipeline::INDEX_BATCH),
        "a full batch was streamed: {sizes:?}"
    );
    assert_clean(&env);
}

/// Issue #57: cancelling during the copy removes the listing and every other staging file.
#[test]
fn cancelling_during_the_copy_removes_the_listing_spill() {
    let (env, plan) = files_env();
    env.files.add_file("/var/www/bulk/hang.bin", b"stuck");
    env.files.hang_on_open("/var/www/bulk/hang.bin");
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        trigger.cancel();
    });
    let (id, outcome) = execute(&env, &plan, cancel);
    canceller.join().unwrap();
    assert_eq!(outcome.unwrap(), RunOutcome::Cancelled);
    assert_eq!(env.run(id).state(), RunState::Cancelled);
    assert!(
        env.store
            .staging_written(id)
            .iter()
            .any(|name| name == "listing.rows"),
        "the listing spill was created before the cancellation"
    );
    assert_clean(&env);
}
