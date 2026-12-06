//! Every valid and invalid transition of `BackupRun` (SDD §6.4).
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use arka_domain::execution::{
    BackupRun, ErrorCode, PhaseOutcome, RunError, RunParts, RunPhase, RunState, RunTrigger,
    SkipReason,
};
use arka_domain::shared::{ByteSize, DomainError, DomainEvent, RunId, VersionId};
use arka_time::{SignedDuration, Timestamp};
use common::{at, snapshot};
use pretty_assertions::assert_eq;

fn now() -> Timestamp {
    at(2026, 11, 26, 3, 15)
}

fn transient() -> RunError {
    RunError::transient(
        ErrorCode::new("Timeout").unwrap(),
        "Tiempo de espera agotado",
    )
}

fn permanent() -> RunError {
    RunError::permanent(
        ErrorCode::new("AuthFailed").unwrap(),
        "Credenciales incorrectas",
    )
}

fn queued(max_retries: u8) -> BackupRun {
    let mut run = BackupRun::queue(
        RunId::new(),
        snapshot(max_retries),
        RunTrigger::Manual,
        now(),
    );
    let events = run.pull_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].name(), "RunQueued");
    run
}

fn running(max_retries: u8) -> BackupRun {
    let mut run = queued(max_retries);
    run.start(now()).unwrap();
    run.pull_events();
    run
}

fn complete(run: &mut BackupRun, phases: &[RunPhase]) {
    for &phase in phases {
        run.begin_phase(phase, now()).unwrap();
        run.complete_phase(phase, ByteSize::new(10), 1, now())
            .unwrap();
    }
}

fn retrying() -> BackupRun {
    let mut run = running(2);
    run.fail_transient(transient(), now()).unwrap();
    run.pull_events();
    run
}

fn cancelling() -> BackupRun {
    let mut run = running(0);
    run.cancel(now()).unwrap();
    run.pull_events();
    run
}

fn succeeded() -> BackupRun {
    let mut run = running(0);
    complete(&mut run, &RunPhase::ALL);
    run.succeed(VersionId::new(), now()).unwrap();
    run.pull_events();
    run
}

fn failed() -> BackupRun {
    let mut run = running(0);
    run.fail(permanent(), now()).unwrap();
    run.pull_events();
    run
}

fn cancelled() -> BackupRun {
    let mut run = queued(0);
    run.cancel(now()).unwrap();
    run.pull_events();
    run
}

fn skipped() -> BackupRun {
    let mut run = queued(0);
    run.skip(SkipReason::AlreadyRunning, now()).unwrap();
    run.pull_events();
    run
}

fn names(run: &mut BackupRun) -> Vec<&'static str> {
    run.pull_events().iter().map(DomainEvent::name).collect()
}

fn assert_invalid(result: Result<(), DomainError>, from: &str, action: &str) {
    match result {
        Err(DomainError::InvalidTransition { from: f, action: a }) => {
            assert_eq!((f, a), (from, action));
        }
        other => panic!("expected InvalidTransition {from}/{action}, got {other:?}"),
    }
}

// --- Valid transitions -------------------------------------------------------------------

#[test]
fn queued_to_running() {
    let mut run = queued(0);
    assert_eq!(run.attempt(), 0);
    run.start(now()).unwrap();
    assert_eq!(run.state(), RunState::Running);
    assert_eq!(run.attempt(), 1);
    assert_eq!(run.started_at(), Some(now()));
    assert_eq!(names(&mut run), vec!["RunStarted"]);
}

#[test]
fn queued_to_skipped() {
    let mut run = queued(0);
    run.skip(SkipReason::AlreadyRunning, now()).unwrap();
    assert_eq!(run.state(), RunState::Skipped);
    assert_eq!(run.skip_reason(), Some(SkipReason::AlreadyRunning));
    assert!(run.state().is_terminal());
    assert_eq!(names(&mut run), vec!["RunSkipped"]);
}

#[test]
fn queued_to_cancelled() {
    let mut run = queued(0);
    run.cancel(now()).unwrap();
    assert_eq!(run.state(), RunState::Cancelled);
    assert_eq!(run.error(), Some(&RunError::cancelled()));
    assert_eq!(names(&mut run), vec!["RunCancelled"]);
}

#[test]
fn running_advances_through_phases_and_succeeds() {
    let mut run = running(0);
    complete(&mut run, &RunPhase::ALL);
    assert_eq!(run.state(), RunState::Running);
    assert_eq!(run.current_phase(), Some(RunPhase::Cleanup));
    let version = VersionId::new();
    run.succeed(version, now() + SignedDuration::from_mins(2))
        .unwrap();
    assert_eq!(run.state(), RunState::Succeeded);
    assert_eq!(run.produced_version(), Some(version));
    assert_eq!(run.duration(), Some(SignedDuration::from_mins(2)));
    let events = names(&mut run);
    assert_eq!(events.len(), RunPhase::ALL.len() * 2 + 1);
    assert_eq!(events.last(), Some(&"RunSucceeded"));
    assert_eq!(run.phases().len(), RunPhase::ALL.len());
    assert!(
        run.phases()
            .iter()
            .all(|p| p.outcome() == Some(PhaseOutcome::Completed))
    );
}

#[test]
fn files_pipeline_may_overlap_extracting_and_compressing() {
    let mut run = running(0);
    run.begin_phase(RunPhase::Preparing, now()).unwrap();
    run.complete_phase(RunPhase::Preparing, ByteSize::ZERO, 0, now())
        .unwrap();
    run.begin_phase(RunPhase::Extracting, now()).unwrap();
    run.begin_phase(RunPhase::Compressing, now()).unwrap();
    run.complete_phase(RunPhase::Extracting, ByteSize::new(5), 3, now())
        .unwrap();
    run.complete_phase(RunPhase::Compressing, ByteSize::new(2), 3, now())
        .unwrap();
    complete(
        &mut run,
        &[
            RunPhase::Verifying,
            RunPhase::Storing,
            RunPhase::Cataloging,
            RunPhase::Cleanup,
        ],
    );
    run.succeed(VersionId::new(), now()).unwrap();
}

#[test]
fn running_to_failed_closes_open_phases() {
    let mut run = running(3);
    run.begin_phase(RunPhase::Preparing, now()).unwrap();
    run.fail(permanent(), now()).unwrap();
    assert_eq!(run.state(), RunState::Failed);
    assert_eq!(run.error(), Some(&permanent()));
    assert_eq!(run.phases()[0].outcome(), Some(PhaseOutcome::Failed));
    assert_eq!(names(&mut run), vec!["RunPhaseStarted", "RunFailed"]);
}

#[test]
fn running_to_retrying_to_running() {
    let mut run = running(1);
    run.begin_phase(RunPhase::Preparing, now()).unwrap();
    run.fail_transient(transient(), now()).unwrap();
    assert_eq!(run.state(), RunState::Retrying);
    assert_eq!(run.error(), Some(&transient()));
    run.retry(now()).unwrap();
    assert_eq!(run.state(), RunState::Running);
    assert_eq!(run.attempt(), 2);
    assert_eq!(run.error(), None);
    // Phases restart for the new attempt.
    run.begin_phase(RunPhase::Preparing, now()).unwrap();
    assert_eq!(
        names(&mut run),
        vec![
            "RunPhaseStarted",
            "RunRetrying",
            "RunStarted",
            "RunPhaseStarted"
        ]
    );
    // No retries left now: 2 attempts = 1 + max_retries(1).
    assert!(!run.has_retries_left());
    assert_eq!(
        run.fail_transient(transient(), now()).unwrap_err(),
        DomainError::RetriesExhausted { attempt: 2, max: 1 }
    );
    run.fail(transient(), now()).unwrap();
    assert_eq!(run.state(), RunState::Failed);
}

#[test]
fn retrying_to_failed_when_retries_exhausted() {
    let mut run = retrying();
    run.exhaust_retries(now()).unwrap();
    assert_eq!(run.state(), RunState::Failed);
    assert_eq!(run.error(), Some(&transient()));
    assert_eq!(names(&mut run), vec!["RunFailed"]);
}

#[test]
fn retrying_to_cancelling_to_cancelled() {
    let mut run = retrying();
    run.cancel(now()).unwrap();
    assert_eq!(run.state(), RunState::Cancelling);
    run.begin_phase(RunPhase::Cleanup, now()).unwrap();
    run.complete_phase(RunPhase::Cleanup, ByteSize::ZERO, 0, now())
        .unwrap();
    run.cleanup_done(now()).unwrap();
    assert_eq!(run.state(), RunState::Cancelled);
}

#[test]
fn running_to_cancelling_to_cancelled() {
    let mut run = running(0);
    run.begin_phase(RunPhase::Extracting, now()).unwrap();
    run.cancel(now()).unwrap();
    assert_eq!(run.state(), RunState::Cancelling);
    run.begin_phase(RunPhase::Cleanup, now()).unwrap();
    run.complete_phase(RunPhase::Cleanup, ByteSize::ZERO, 0, now())
        .unwrap();
    run.cleanup_done(now()).unwrap();
    assert_eq!(run.state(), RunState::Cancelled);
    assert_eq!(run.phases()[0].outcome(), Some(PhaseOutcome::Cancelled));
    assert_eq!(run.phases()[1].outcome(), Some(PhaseOutcome::Completed));
    assert_eq!(
        names(&mut run),
        vec![
            "RunPhaseStarted",
            "RunCancellationRequested",
            "RunPhaseStarted",
            "RunPhaseCompleted",
            "RunCancelled"
        ]
    );
}

// --- Invalid transitions -----------------------------------------------------------------

#[test]
fn invalid_from_queued() {
    let mut run = queued(1);
    assert_invalid(run.succeed(VersionId::new(), now()), "queued", "succeed");
    assert_invalid(run.fail(permanent(), now()), "queued", "fail");
    assert_invalid(
        run.fail_transient(transient(), now()),
        "queued",
        "fail_transient",
    );
    assert_invalid(run.retry(now()), "queued", "retry");
    assert_invalid(run.exhaust_retries(now()), "queued", "exhaust_retries");
    assert_invalid(run.cleanup_done(now()), "queued", "cleanup_done");
    assert_invalid(
        run.begin_phase(RunPhase::Preparing, now()),
        "queued",
        "begin_phase",
    );
    assert_invalid(
        run.complete_phase(RunPhase::Preparing, ByteSize::ZERO, 0, now()),
        "queued",
        "complete_phase",
    );
    assert!(run.pull_events().is_empty());
}

#[test]
fn invalid_from_running() {
    let mut run = running(1);
    assert_invalid(run.start(now()), "running", "start");
    assert_invalid(
        run.skip(SkipReason::AlreadyRunning, now()),
        "running",
        "skip",
    );
    assert_invalid(run.retry(now()), "running", "retry");
    assert_invalid(run.exhaust_retries(now()), "running", "exhaust_retries");
    assert_invalid(run.cleanup_done(now()), "running", "cleanup_done");
}

#[test]
fn invalid_from_retrying() {
    let mut run = retrying();
    assert_invalid(run.start(now()), "retrying", "start");
    assert_invalid(
        run.skip(SkipReason::AlreadyRunning, now()),
        "retrying",
        "skip",
    );
    assert_invalid(run.succeed(VersionId::new(), now()), "retrying", "succeed");
    assert_invalid(run.fail(permanent(), now()), "retrying", "fail");
    assert_invalid(
        run.fail_transient(transient(), now()),
        "retrying",
        "fail_transient",
    );
    assert_invalid(run.cleanup_done(now()), "retrying", "cleanup_done");
    assert_invalid(
        run.begin_phase(RunPhase::Preparing, now()),
        "retrying",
        "begin_phase",
    );
}

#[test]
fn invalid_from_cancelling() {
    let mut run = cancelling();
    assert_invalid(run.start(now()), "cancelling", "start");
    assert_invalid(
        run.skip(SkipReason::AlreadyRunning, now()),
        "cancelling",
        "skip",
    );
    assert_invalid(run.cancel(now()), "cancelling", "cancel");
    assert_invalid(
        run.succeed(VersionId::new(), now()),
        "cancelling",
        "succeed",
    );
    assert_invalid(run.fail(permanent(), now()), "cancelling", "fail");
    assert_invalid(
        run.fail_transient(transient(), now()),
        "cancelling",
        "fail_transient",
    );
    assert_invalid(run.retry(now()), "cancelling", "retry");
    assert_invalid(run.exhaust_retries(now()), "cancelling", "exhaust_retries");
    assert_invalid(
        run.begin_phase(RunPhase::Extracting, now()),
        "cancelling",
        "begin_phase",
    );
}

#[test]
fn terminal_states_accept_nothing() {
    for (mut run, state) in [
        (succeeded(), "succeeded"),
        (failed(), "failed"),
        (cancelled(), "cancelled"),
        (skipped(), "skipped"),
    ] {
        assert!(run.state().is_terminal());
        assert_invalid(run.start(now()), state, "start");
        assert_invalid(run.skip(SkipReason::AlreadyRunning, now()), state, "skip");
        assert_invalid(run.cancel(now()), state, "cancel");
        assert_invalid(run.succeed(VersionId::new(), now()), state, "succeed");
        assert_invalid(run.fail(permanent(), now()), state, "fail");
        assert_invalid(
            run.fail_transient(transient(), now()),
            state,
            "fail_transient",
        );
        assert_invalid(run.retry(now()), state, "retry");
        assert_invalid(run.exhaust_retries(now()), state, "exhaust_retries");
        assert_invalid(run.cleanup_done(now()), state, "cleanup_done");
        assert_invalid(
            run.begin_phase(RunPhase::Cleanup, now()),
            state,
            "begin_phase",
        );
        assert_invalid(
            run.complete_phase(RunPhase::Cleanup, ByteSize::ZERO, 0, now()),
            state,
            "complete_phase",
        );
        assert!(run.pull_events().is_empty());
    }
}

// --- Guards --------------------------------------------------------------------------------

#[test]
fn succeed_requires_verifying_and_cataloging() {
    let mut run = running(0);
    complete(
        &mut run,
        &[
            RunPhase::Preparing,
            RunPhase::Extracting,
            RunPhase::Compressing,
        ],
    );
    assert_eq!(
        run.succeed(VersionId::new(), now()).unwrap_err(),
        DomainError::PhaseNotCompleted("verifying")
    );
    run.begin_phase(RunPhase::Verifying, now()).unwrap();
    assert_eq!(
        run.succeed(VersionId::new(), now()).unwrap_err(),
        DomainError::PhaseNotCompleted("verifying")
    );
    run.complete_phase(RunPhase::Verifying, ByteSize::ZERO, 0, now())
        .unwrap();
    assert_eq!(
        run.succeed(VersionId::new(), now()).unwrap_err(),
        DomainError::PhaseNotCompleted("storing")
    );
    complete(&mut run, &[RunPhase::Storing]);
    assert_eq!(
        run.succeed(VersionId::new(), now()).unwrap_err(),
        DomainError::PhaseNotCompleted("cataloging")
    );
    complete(&mut run, &[RunPhase::Cataloging]);
    run.begin_phase(RunPhase::Cleanup, now()).unwrap();
    assert!(matches!(
        run.succeed(VersionId::new(), now()),
        Err(DomainError::InvalidPhase {
            phase: "cleanup",
            ..
        })
    ));
    run.complete_phase(RunPhase::Cleanup, ByteSize::ZERO, 0, now())
        .unwrap();
    run.succeed(VersionId::new(), now()).unwrap();
}

#[test]
fn verifying_of_a_previous_attempt_does_not_count() {
    let mut run = running(1);
    complete(
        &mut run,
        &[RunPhase::Verifying, RunPhase::Storing, RunPhase::Cataloging],
    );
    run.begin_phase(RunPhase::Retention, now()).unwrap();
    run.fail_transient(transient(), now()).unwrap();
    run.retry(now()).unwrap();
    assert_eq!(
        run.succeed(VersionId::new(), now()).unwrap_err(),
        DomainError::PhaseNotCompleted("verifying")
    );
}

#[test]
fn phases_only_move_forward() {
    let mut run = running(0);
    complete(&mut run, &[RunPhase::Extracting]);
    assert!(matches!(
        run.begin_phase(RunPhase::Preparing, now()),
        Err(DomainError::InvalidPhase { .. })
    ));
    assert!(matches!(
        run.begin_phase(RunPhase::Extracting, now()),
        Err(DomainError::InvalidPhase { .. })
    ));
    assert!(matches!(
        run.complete_phase(RunPhase::Verifying, ByteSize::ZERO, 0, now()),
        Err(DomainError::InvalidPhase { .. })
    ));
    // Jumping ahead (e.g. straight to cleanup) is allowed.
    run.begin_phase(RunPhase::Cleanup, now()).unwrap();
}

#[test]
fn only_transient_errors_are_retried() {
    let mut run = running(3);
    assert!(matches!(
        run.fail_transient(permanent(), now()),
        Err(DomainError::InvalidValue { .. })
    ));
    assert_eq!(run.state(), RunState::Running);
}

#[test]
fn no_retries_configured() {
    let mut run = running(0);
    assert_eq!(
        run.fail_transient(transient(), now()).unwrap_err(),
        DomainError::RetriesExhausted { attempt: 1, max: 0 }
    );
}

#[test]
fn scheduled_trigger_is_kept_in_the_event() {
    let fire_time = at(2026, 11, 26, 3, 15);
    let mut run = BackupRun::queue(
        RunId::new(),
        snapshot(0),
        RunTrigger::Scheduled { fire_time },
        now(),
    );
    assert!(matches!(
        run.pull_events()[0],
        DomainEvent::RunQueued {
            trigger: RunTrigger::Scheduled { .. },
            ..
        }
    ));
}

#[test]
fn restore_does_not_emit_or_validate() {
    let mut run = BackupRun::restore(RunParts {
        id: RunId::new(),
        plan: snapshot(0),
        trigger: RunTrigger::Manual,
        state: RunState::Running,
        phases: vec![],
        attempt: 1,
        produced: None,
        error: None,
        skip_reason: None,
        queued_at: now(),
        started_at: Some(now()),
        finished_at: None,
    });
    assert!(run.pull_events().is_empty());
    assert_eq!(run.state(), RunState::Running);
    run.cancel(now()).unwrap();
}
