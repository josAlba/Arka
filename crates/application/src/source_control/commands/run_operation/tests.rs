//! `RunGitOperation`: confirmation, safety copy, slots, one operation per repository and the
//! audit.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use arka_domain::source_control::{GitMode, OperationImpact};
use futures::executor::block_on;

use super::*;
use crate::source_control::dto::PullStrategyDto;
use crate::source_control::testing::GitEnv;
use crate::testing::FakeBackup;

fn run(
    env: &GitEnv,
    repo: GitRepoId,
    operation: GitOperationDto,
    typed: Option<&str>,
    safety: bool,
) -> Result<GitOperationResultDto, AppError> {
    block_on(env.commands().dispatch(RunGitOperation {
        repo_id: repo.to_string(),
        operation,
        confirmation: typed.map(str::to_owned),
        safety_backup: safety,
    }))
}

fn reset() -> GitOperationDto {
    GitOperationDto::ResetHard {
        to: "origin/main".into(),
    }
}

#[test]
fn safe_operations_run_without_confirmation_and_are_audited() {
    let env = GitEnv::new();
    let server = env.sftp_server("web-01");
    let repo = env.seed_repo(&server, "/var/www/shop", GitMode::Commands);
    let out = run(
        &env,
        repo,
        GitOperationDto::Pull {
            strategy: PullStrategyDto::FfOnly,
        },
        None,
        true,
    )
    .unwrap();
    assert_eq!(
        out.safety.kind,
        SafetyKindDto::None,
        "not destructive: no copy"
    );
    assert_eq!(
        out.to.as_deref(),
        Some(crate::source_control::testing::PARENT)
    );
    assert_eq!(env.operator.applied().len(), 1);
    assert_eq!(env.journal(), ["slot", "apply pull"]);
    assert_eq!(env.base.events_named("GitOperationPerformed"), 1);
}

#[test]
fn destructive_operations_need_the_typed_branch() {
    let env = GitEnv::new();
    let server = env.sftp_server("web-01");
    let repo = env.seed_repo(&server, "/var/www/shop", GitMode::Commands);
    let err = run(&env, repo, reset(), None, true).unwrap_err();
    assert_eq!(err.message_key(), "errors.validation.gitNotConfirmed");
    let err = run(&env, repo, reset(), Some("master"), true).unwrap_err();
    assert_eq!(err.code(), "validation");
    assert!(env.operator.applied().is_empty(), "nothing ran");
    assert_eq!(env.operator.stashes(), 0);
    // A plain checkout is destructive only with local changes.
    let checkout = GitOperationDto::Checkout {
        branch: "dev".into(),
    };
    run(&env, repo, checkout.clone(), None, true).unwrap();
    env.operator.set_impact(OperationImpact {
        modified: vec!["index.php".into()],
        ..OperationImpact::default()
    });
    assert!(run(&env, repo, checkout.clone(), None, true).is_err());
    run(&env, repo, checkout, Some("dev"), false).unwrap();
}

#[test]
fn without_a_task_the_safety_copy_is_a_stash_before_the_slot() {
    let env = GitEnv::new();
    let server = env.sftp_server("web-01");
    let repo = env.seed_repo(&server, "/var/www/shop", GitMode::Commands);
    let out = run(&env, repo, reset(), Some("main"), true).unwrap();
    assert_eq!(out.safety.kind, SafetyKindDto::Stash);
    assert!(out.safety.stashed);
    assert_eq!(env.journal(), ["stash", "slot", "apply reset_hard"]);
    // Turned off by the user: no stash.
    run(&env, repo, reset(), Some("main"), false).unwrap();
    assert_eq!(env.operator.stashes(), 1);
}

#[test]
fn a_covering_task_is_backed_up_waited_for_and_pinned() {
    let env = GitEnv::new();
    let server = env.sftp_server("web-01");
    let plan = env.base.seed_files_plan(&server, "/var/www");
    let repo = env.seed_repo(&server, "/var/www/shop", GitMode::Commands);
    let out = run(&env, repo, reset(), Some("main"), true).unwrap();
    assert_eq!(out.safety.kind, SafetyKindDto::Backup);
    assert_eq!(env.base.restore.launcher.launched(), [plan.id()]);
    let version: VersionId = out.safety.version_id.unwrap().parse().unwrap();
    assert!(env.base.version(version).is_pinned());
    assert_eq!(env.operator.stashes(), 0);

    // The backup fails: nothing is touched, the failure is audited.
    env.base.restore.launcher.set(plan.id(), FakeBackup::Fail);
    let before = env.operator.applied().len();
    let err = run(&env, repo, reset(), Some("main"), true).unwrap_err();
    assert_eq!(err.code(), "unavailable");
    assert_eq!(env.operator.applied().len(), before);
    let failed = env
        .base
        .events()
        .into_iter()
        .filter(|e| e.name() == "GitOperationPerformed")
        .count();
    assert_eq!(failed, 2);
}

#[test]
fn read_only_repositories_and_busy_ones_are_refused() {
    let env = GitEnv::new();
    let server = env.sftp_server("web-01");
    let read_only = env.seed_repo(&server, "/srv/ro", GitMode::ReadOnly);
    let err = run(&env, read_only, GitOperationDto::Fetch, None, true).unwrap_err();
    assert_eq!(err.message_key(), "errors.validation.gitReadOnly");
    let repo = env.seed_repo(&server, "/srv/app", GitMode::Commands);
    let guard = env.ctx.locks.try_lock(repo).unwrap();
    let err = run(&env, repo, GitOperationDto::Fetch, None, true).unwrap_err();
    assert_eq!(err.code(), "git_busy");
    drop(guard);
    run(&env, repo, GitOperationDto::Fetch, None, true).unwrap();
    assert!(
        !env.ctx.locks.is_locked(repo),
        "released after the operation"
    );
    let bad = run(
        &env,
        repo,
        GitOperationDto::Checkout {
            branch: "--orphan".into(),
        },
        None,
        true,
    );
    assert_eq!(bad.unwrap_err().code(), "validation");
}

#[test]
fn a_failed_operation_is_audited_and_reported() {
    let env = GitEnv::new();
    let server = env.sftp_server("web-01");
    let repo = env.seed_repo(&server, "/srv/app", GitMode::Commands);
    env.operator
        .fail_next_apply("Not possible to fast-forward, aborting.");
    let err = run(
        &env,
        repo,
        GitOperationDto::Pull {
            strategy: PullStrategyDto::FfOnly,
        },
        None,
        true,
    )
    .unwrap_err();
    assert_eq!(err.code(), "connector");
    assert_eq!(env.base.events_named("GitOperationPerformed"), 1);
    let audited = env
        .base
        .events()
        .into_iter()
        .find_map(|e| match e {
            arka_domain::DomainEvent::SourceControl(
                arka_domain::source_control::SourceControlEvent::GitOperationPerformed {
                    outcome,
                    ..
                },
            ) => Some(outcome),
            _ => None,
        })
        .unwrap();
    assert!(!audited.succeeded());
}
