//! The queries of the SourceControl context read live and never write.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use arka_domain::source_control::{GitMode, OperationImpact};
use futures::executor::block_on;

use super::*;
use crate::source_control::dto::{GitModeDto, GitOperationDto, SafetyKindDto};
use crate::source_control::testing::{GitEnv, HEAD};

#[test]
fn lists_repositories_and_capabilities() {
    let env = GitEnv::new();
    let a = env.sftp_server("web-01");
    let b = env.sftp_server("web-02");
    env.seed_repo(&a, "/var/www/shop", GitMode::Commands);
    env.seed_repo(&b, "/srv/app", GitMode::ReadOnly);
    let all = block_on(env.queries().ask(ListGitRepositories::default())).unwrap();
    assert_eq!(all.repositories.len(), 2);
    let one = block_on(env.queries().ask(ListGitRepositories {
        server_id: Some(a.id().to_string()),
    }))
    .unwrap();
    assert_eq!(one.repositories.len(), 1);
    assert_eq!(one.repositories[0].name, "shop");
    assert!(one.capabilities.is_empty());
    let bad = block_on(env.queries().ask(ListGitRepositories {
        server_id: Some("nope".into()),
    }));
    assert_eq!(bad.unwrap_err().code(), "validation");
}

#[test]
fn status_graph_and_commit_use_the_reader_of_the_mode() {
    let env = GitEnv::new();
    let server = env.sftp_server("web-01");
    let repo = env.seed_repo(&server, "/var/www/shop", GitMode::ReadOnly);
    let status = block_on(env.queries().ask(GetGitStatus {
        repo_id: repo.to_string(),
    }))
    .unwrap();
    assert_eq!(status.repo_id, repo.to_string());
    assert_eq!(status.mode, GitModeDto::ReadOnly);
    assert_eq!(status.branch.as_deref(), Some("main"));
    let graph = block_on(env.queries().ask(GetGitGraph {
        repo_id: repo.to_string(),
        skip: Some(1),
        limit: Some(5000),
    }))
    .unwrap();
    assert_eq!(graph.skip, 1);
    assert_eq!(graph.commits.len(), 1);
    let commit = block_on(env.queries().ask(GetGitCommit {
        repo_id: repo.to_string(),
        commit: HEAD.into(),
    }))
    .unwrap();
    assert_eq!(commit.commit.summary, "Second");
    let bad = block_on(env.queries().ask(GetGitCommit {
        repo_id: repo.to_string(),
        commit: "not-a-sha".into(),
    }));
    assert_eq!(bad.unwrap_err().code(), "validation");
    assert!(env.repos.all()[0].version() == 1, "nothing was saved");
}

#[test]
fn preview_tells_destructiveness_word_and_safety() {
    let env = GitEnv::new();
    let server = env.sftp_server("web-01");
    let repo = env.seed_repo(&server, "/var/www/shop", GitMode::Commands);
    let preview = |op: GitOperationDto| {
        block_on(env.queries().ask(PreviewGitOperation {
            repo_id: repo.to_string(),
            operation: op,
        }))
        .unwrap()
    };
    let fetch = preview(GitOperationDto::Fetch);
    assert!(!fetch.destructive);
    assert_eq!(fetch.confirmation_word, None);
    assert_eq!(fetch.safety.kind, SafetyKindDto::None);
    env.operator.set_impact(OperationImpact {
        modified: vec!["a.php".into()],
        lost_commits_total: 2,
        ..OperationImpact::default()
    });
    let reset = preview(GitOperationDto::ResetHard { to: "v1.0".into() });
    assert!(reset.destructive);
    assert_eq!(reset.confirmation_word.as_deref(), Some("main"));
    assert_eq!(reset.safety.kind, SafetyKindDto::Stash);
    assert_eq!(reset.impact.lost_commits_total, 2);
    let plan = env.base.seed_files_plan(&server, "/var/www");
    let force = preview(GitOperationDto::ForceCheckout {
        branch: "release".into(),
    });
    assert_eq!(force.confirmation_word.as_deref(), Some("release"));
    assert_eq!(force.safety.kind, SafetyKindDto::Backup);
    assert_eq!(force.safety.plan_id, Some(plan.id().to_string()));
    let ro = env.seed_repo(&server, "/srv/ro", GitMode::ReadOnly);
    let err = block_on(env.queries().ask(PreviewGitOperation {
        repo_id: ro.to_string(),
        operation: GitOperationDto::Fetch,
    }));
    assert_eq!(err.unwrap_err().code(), "validation");
}
