//! The SourceControl context over SQLite and real repositories on this computer (no Docker):
//! the repositories and capabilities tables, the outbox codec and the activity entries; both
//! readers (`git` through `LocalRemoteCommand`, and `gix` over the `.git` read through the
//! local file source) agreeing; operations with confirmation and stash; and, on the
//! multi-threaded runtime, an operation that waits for the backup of its server.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arka_application::AppError;
use arka_application::bus::{CommandBus, QueryBus};
use arka_application::dto::{AccessKindDto, ActivityCategory, ActivityLevel};
use arka_application::ports::{
    ActivityFilter, ActivityReader, BackupLauncher, PageRequest, ResolvedAccess, RunExecutor,
    ServerRepository, TransferContext,
};
use arka_application::source_control::commands::{
    AddGitRepository, ProbeExecCapability, RemoveGitRepository, RunGitOperation,
};
use arka_application::source_control::dto::{
    GitChangeKindDto, GitModeDto, GitOperationDto, PullStrategyDto, SafetyKindDto,
};
use arka_application::source_control::ports::{
    ExecCapability, ExecCapabilityStore, GitReader, GitRepositoryRepository, GraphPage,
};
use arka_application::source_control::queries::{
    GetGitCommit, GetGitGraph, GetGitStatus, ListGitRepositories, PreviewGitOperation,
};
use arka_application::source_control::testing::GitEnv;
use arka_application::source_control::{
    RepoLocks, SourceControlContext, register_commands, register_queries,
};
use arka_application::testing::{FakeServerSlots, FixedClock, InstantSleeper, MemorySecretStore};
use arka_domain::inventory::{Access, AccessKind, Host, Server, ServerName};
use arka_domain::services::NextFireCalculator;
use arka_domain::shared::{PlanId, RunId, ServerId};
use arka_domain::source_control::{GitMode, GitRepository};
use arka_domain::tasks::RemotePath;
use arka_infrastructure::connectors::default_registry;
use arka_infrastructure::execution::{ExecutorDeps, ExecutorLimits, RunHandler, TokioRunExecutor};
use arka_infrastructure::persistence::{Database, Persistence};
use arka_infrastructure::source_control::{
    CliGitReader, ReadOnlyGitReader, SqliteCapabilityStore, SqliteGitRepositoryRepository,
    default_commands, default_engines,
};
use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use tokio_util::sync::CancellationToken;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Ana")
        .env("GIT_AUTHOR_EMAIL", "ana@example.com")
        .env("GIT_COMMITTER_NAME", "Ana")
        .env("GIT_COMMITTER_EMAIL", "ana@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `main`: First → Second → merge(feature) ; a bare `origin` one commit ahead.
fn fixture(root: &Path) -> String {
    let repo = root.join("www").join("shop");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("index.php"), "<?php echo 1;\n").unwrap();
    std::fs::write(repo.join("src/app.php"), "app\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "First"]);
    git(&repo, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(repo.join("feature.txt"), "f\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Feature"]);
    git(&repo, &["checkout", "-q", "main"]);
    std::fs::write(repo.join("index.php"), "<?php echo 2;\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "Second"]);
    git(
        &repo,
        &["merge", "-q", "--no-ff", "-m", "Merge feature", "feature"],
    );
    let origin = root.join("origin.git");
    git(
        root,
        &[
            "clone",
            "-q",
            "--bare",
            repo.to_str().unwrap(),
            origin.to_str().unwrap(),
        ],
    );
    git(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&repo, &["fetch", "-q", "origin"]);
    git(
        &repo,
        &["branch", "-q", "--set-upstream-to=origin/main", "main"],
    );
    let other = root.join("other");
    git(
        root,
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    std::fs::write(other.join("remote.txt"), "r\n").unwrap();
    git(&other, &["add", "."]);
    git(&other, &["commit", "-q", "-m", "Remote change"]);
    git(&other, &["push", "-q", "origin", "main"]);
    // The real path (`/private/var/…` on macOS), without the `\\?\` prefix on Windows, which
    // is not a path a user gives.
    dunce::canonicalize(&repo)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn local(server: ServerId) -> ResolvedAccess {
    ResolvedAccess::new(
        server,
        Host::parse("localhost").unwrap(),
        Access::local(),
        Duration::from_secs(10),
        vec![],
    )
}

fn ctx() -> TransferContext {
    TransferContext::detached(CancellationToken::new())
}

#[tokio::test]
async fn both_readers_agree_on_a_local_repository() {
    let tmp = tempfile::tempdir().unwrap();
    let native = fixture(tmp.path());
    let repo = RemotePath::new(&native).unwrap();
    let conn = local(ServerId::new());
    let cli = CliGitReader::new(default_commands());
    let cache = tempfile::tempdir().unwrap();
    let ro = ReadOnlyGitReader::new(Arc::new(default_registry()), cache.path());
    let page = GraphPage {
        skip: 0,
        limit: 100,
    };

    let a = cli.graph(&conn, &repo, page, &ctx()).await.unwrap();
    let b = ro.graph(&conn, &repo, page, &ctx()).await.unwrap();
    let ids = |g: &arka_application::source_control::dto::GitGraphDto| {
        g.commits.iter().map(|c| c.id.clone()).collect::<Vec<_>>()
    };
    assert_eq!(ids(&a), ids(&b));
    assert_eq!(a.head, b.head);
    assert_eq!(a.commits[0].summary, "Merge feature");
    assert_eq!(a.commits[0].authored_at, b.commits[0].authored_at);
    let mut refs_a: Vec<_> = a
        .refs
        .iter()
        .map(|r| (r.name.clone(), r.target.clone()))
        .collect();
    let mut refs_b: Vec<_> = b
        .refs
        .iter()
        .map(|r| (r.name.clone(), r.target.clone()))
        .collect();
    refs_a.sort();
    refs_b.sort();
    assert_eq!(refs_a, refs_b);

    // A change of the working tree: certain with git, probable from the index.
    std::fs::write(
        Path::new(&native).join("index.php"),
        "<?php echo 'changed';\n",
    )
    .unwrap();
    let sa = cli.status(&conn, &repo, &ctx()).await.unwrap();
    let sb = ro.status(&conn, &repo, &ctx()).await.unwrap();
    assert_eq!(sa.branch.as_deref(), Some("main"));
    assert_eq!(sb.branch, sa.branch);
    assert_eq!(sb.upstream, sa.upstream);
    assert_eq!(sa.head.as_ref().unwrap().id, sb.head.as_ref().unwrap().id);
    assert!(!sa.probable);
    assert!(sb.probable);
    assert_eq!(sa.changes.len(), 1);
    assert_eq!(sb.changes.len(), 1);
    assert_eq!(sb.changes[0].path, "index.php");
    assert_eq!(sb.changes[0].kind, GitChangeKindDto::Modified);

    let merge = arka_domain::source_control::CommitId::new(&a.commits[0].id).unwrap();
    let da = cli.commit(&conn, &repo, &merge, &ctx()).await.unwrap();
    let db = ro.commit(&conn, &repo, &merge, &ctx()).await.unwrap();
    assert_eq!(da.message, db.message);
    assert!(da.files_available && !db.files_available);
    assert!(!da.files.is_empty());

    // The incremental cache: a second read downloads nothing new.
    let mirror = ro.cache_dir(&conn, &repo);
    let manifest = std::fs::read_to_string(mirror.join(".arka-mirror.json")).unwrap();
    assert!(manifest.contains("HEAD"));
    assert!(!manifest.contains("hooks/"), "hooks are never downloaded");

    // Locate and detect with both.
    let inner = RemotePath::new(format!("{}/src", repo.as_str())).unwrap();
    assert_eq!(
        cli.locate(&conn, &inner, &ctx()).await.unwrap(),
        Some(repo.clone())
    );
    assert_eq!(
        ro.locate(&conn, &inner, &ctx()).await.unwrap(),
        Some(repo.clone())
    );
    let root = RemotePath::new(dunce::canonicalize(tmp.path()).unwrap().to_string_lossy()).unwrap();
    let found_cli = cli
        .detect(&conn, std::slice::from_ref(&root), 4, &ctx())
        .await
        .unwrap();
    let found_ro = ro.detect(&conn, &[root], 4, &ctx()).await.unwrap();
    assert!(found_cli.contains(&repo), "{found_cli:?}");
    assert!(found_ro.contains(&repo), "{found_ro:?}");
}

struct NoLauncher;

#[async_trait]
impl BackupLauncher for NoLauncher {
    async fn launch(&self, _plan: PlanId) -> Result<RunId, AppError> {
        Err(AppError::Unavailable("no backups in this test".into()))
    }
}

struct Lab {
    _dir: tempfile::TempDir,
    p: Persistence,
    commands: CommandBus,
    queries: QueryBus,
    server: ServerId,
}

async fn lab() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let clock = Arc::new(FixedClock::at(
        Utc.with_ymd_and_hms(2026, 11, 27, 10, 0, 0).unwrap(),
    ));
    let p = Persistence::new(
        db.clone(),
        dir.path().join("ArkaBackups"),
        Arc::new(NextFireCalculator::utc()),
        clock.clone(),
    );
    let mut server = Server::register(
        ServerId::new(),
        ServerName::new("Este Mac").unwrap(),
        Host::parse("localhost").unwrap(),
        vec![Access::local()],
        vec![],
        Utc::now(),
    )
    .unwrap();
    p.servers.save(&mut server).await.unwrap();
    let commands = default_commands();
    let ctx = SourceControlContext {
        servers: p.servers.clone(),
        plans: p.plans.clone(),
        runs: p.runs.clone(),
        versions: p.versions.clone(),
        repositories: Arc::new(SqliteGitRepositoryRepository::new(db.clone())),
        capabilities: Arc::new(SqliteCapabilityStore::new(db.clone())),
        engines: default_engines(
            &commands,
            Arc::new(default_registry()),
            &dir.path().join("git"),
        ),
        commands,
        secrets: Arc::new(MemorySecretStore::default()),
        slots: Arc::new(FakeServerSlots::default()),
        launcher: Arc::new(NoLauncher),
        sleeper: Arc::new(InstantSleeper::default()),
        clock,
        locks: Arc::new(RepoLocks::default()),
    };
    let commands = register_commands(CommandBus::builder(p.scope.clone()), &ctx).build();
    let queries = register_queries(QueryBus::builder(), &ctx).build();
    Lab {
        _dir: dir,
        p,
        commands,
        queries,
        server: server.id(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_git_view_over_sqlite_and_this_computer() {
    let lab = lab().await;
    let tmp = tempfile::tempdir().unwrap();
    let repo = fixture(tmp.path());

    let capability = lab
        .commands
        .dispatch(ProbeExecCapability {
            server_id: lab.server.to_string(),
            access: AccessKindDto::Local,
        })
        .await
        .unwrap();
    assert!(capability.can_exec);
    assert!(capability.git_version.is_some());

    let id = lab
        .commands
        .dispatch(AddGitRepository {
            server_id: lab.server.to_string(),
            path: format!("{repo}/src"),
            access: None,
        })
        .await
        .unwrap();
    let listed = lab
        .queries
        .ask(ListGitRepositories {
            server_id: Some(lab.server.to_string()),
        })
        .await
        .unwrap();
    assert_eq!(listed.repositories.len(), 1);
    assert_eq!(
        listed.repositories[0].path,
        RemotePath::new(&repo).unwrap().as_str()
    );
    assert_eq!(listed.repositories[0].mode, GitModeDto::Commands);
    assert_eq!(listed.capabilities.len(), 1);

    let status = lab
        .queries
        .ask(GetGitStatus {
            repo_id: id.to_string(),
        })
        .await
        .unwrap();
    assert_eq!(status.branch.as_deref(), Some("main"));
    let graph = lab
        .queries
        .ask(GetGitGraph {
            repo_id: id.to_string(),
            skip: None,
            limit: Some(2),
        })
        .await
        .unwrap();
    assert_eq!(graph.commits.len(), 2);
    assert!(graph.has_more);
    let commit = lab
        .queries
        .ask(GetGitCommit {
            repo_id: id.to_string(),
            commit: graph.commits[0].id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(commit.commit.parents.len(), 2);

    // Fetch, then pull (fast-forward only).
    lab.commands
        .dispatch(RunGitOperation {
            repo_id: id.to_string(),
            operation: GitOperationDto::Fetch,
            confirmation: None,
            safety_backup: true,
        })
        .await
        .unwrap();
    let pulled = lab
        .commands
        .dispatch(RunGitOperation {
            repo_id: id.to_string(),
            operation: GitOperationDto::Pull {
                strategy: PullStrategyDto::FfOnly,
            },
            confirmation: None,
            safety_backup: true,
        })
        .await
        .unwrap();
    assert_ne!(pulled.from, pulled.to);

    // A reset needs the branch typed; with a local change, the stash keeps it.
    std::fs::write(Path::new(&repo).join("index.php"), "<?php echo 'mine';\n").unwrap();
    let reset = GitOperationDto::ResetHard {
        to: "HEAD~1".into(),
    };
    let preview = lab
        .queries
        .ask(PreviewGitOperation {
            repo_id: id.to_string(),
            operation: reset.clone(),
        })
        .await;
    // `HEAD~1` is not a valid ref name: refs are validated before git sees them.
    assert_eq!(preview.unwrap_err().code(), "validation");
    let reset = GitOperationDto::ResetHard {
        to: graph.commits[1].id.clone(),
    };
    let preview = lab
        .queries
        .ask(PreviewGitOperation {
            repo_id: id.to_string(),
            operation: reset.clone(),
        })
        .await
        .unwrap();
    assert!(preview.destructive);
    assert_eq!(preview.confirmation_word.as_deref(), Some("main"));
    assert_eq!(preview.impact.modified, ["index.php"]);
    assert_eq!(preview.safety.kind, SafetyKindDto::Stash);
    let refused = lab
        .commands
        .dispatch(RunGitOperation {
            repo_id: id.to_string(),
            operation: reset.clone(),
            confirmation: None,
            safety_backup: true,
        })
        .await;
    assert_eq!(refused.unwrap_err().code(), "validation");
    let done = lab
        .commands
        .dispatch(RunGitOperation {
            repo_id: id.to_string(),
            operation: reset,
            confirmation: Some("main".into()),
            safety_backup: true,
        })
        .await
        .unwrap();
    assert_eq!(done.safety.kind, SafetyKindDto::Stash);
    assert!(done.safety.stashed);
    let stashes = Command::new("git")
        .args(["stash", "list"])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&stashes.stdout).contains("arka: antes de reset_hard"));

    // The audit: every change and operation in the activity (category `git`).
    lab.p.projections.catch_up().await.unwrap();
    let page = lab
        .p
        .activity
        .list_activity(
            &ActivityFilter {
                categories: vec![ActivityCategory::Git],
                ..ActivityFilter::default()
            },
            PageRequest {
                page: 0,
                page_size: 50,
            },
        )
        .await
        .unwrap();
    let messages: Vec<_> = page.items.iter().map(|a| a.message.clone()).collect();
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("Repositorio Git añadido en Este Mac")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains(": fetch")),
        "{messages:?}"
    );
    assert!(
        page.items
            .iter()
            .any(|a| a.level == ActivityLevel::Warn && a.message.contains("reset --hard")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("cambios guardados con git stash"))
    );

    lab.commands
        .dispatch(RemoveGitRepository {
            repo_id: id.to_string(),
        })
        .await
        .unwrap();
    lab.p.projections.catch_up().await.unwrap();
    let after = lab
        .queries
        .ask(ListGitRepositories::default())
        .await
        .unwrap();
    assert!(after.repositories.is_empty());
}

#[tokio::test]
async fn repositories_and_capabilities_persist() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let p = Persistence::new(
        db.clone(),
        dir.path().join("ArkaBackups"),
        Arc::new(NextFireCalculator::utc()),
        Arc::new(FixedClock::default()),
    );
    let mut server = Server::register(
        ServerId::new(),
        ServerName::new("web-01").unwrap(),
        Host::parse("10.0.0.12").unwrap(),
        vec![Access::local()],
        vec![],
        Utc::now(),
    )
    .unwrap();
    p.servers.save(&mut server).await.unwrap();
    let repos = SqliteGitRepositoryRepository::new(db.clone());
    let path = RemotePath::new("/var/www/shop").unwrap();
    let mut repo = GitRepository::detect(
        server.id(),
        AccessKind::Local,
        path.clone(),
        GitMode::ReadOnly,
        Utc::now(),
    )
    .unwrap();
    repos.save(&mut repo).await.unwrap();
    assert_eq!(repo.version(), 1);
    let stale = repos.get(repo.id()).await.unwrap().unwrap();
    assert!(
        repo.reach_through(AccessKind::Local, GitMode::Commands)
            .unwrap()
    );
    assert!(repo.pin());
    repos.save(&mut repo).await.unwrap();
    let loaded = repos.find(server.id(), &path).await.unwrap().unwrap();
    assert_eq!(loaded.mode(), GitMode::Commands);
    assert!(loaded.is_pinned());
    // Optimistic concurrency and one repository per path.
    let mut stale = stale;
    assert!(stale.pin());
    assert!(repos.save(&mut stale).await.is_err());
    let mut twin = GitRepository::detect(
        server.id(),
        AccessKind::Local,
        path.clone(),
        GitMode::ReadOnly,
        Utc::now(),
    )
    .unwrap();
    assert!(repos.save(&mut twin).await.is_err());
    assert_eq!(repos.list(None).await.unwrap().len(), 1);
    assert_eq!(repos.list(Some(ServerId::new())).await.unwrap().len(), 0);

    let caps = SqliteCapabilityStore::new(db.clone());
    let cap = ExecCapability {
        server: server.id(),
        access: AccessKind::Local,
        can_exec: true,
        git_version: Some("2.43.0".into()),
        checked_at: Utc.with_ymd_and_hms(2026, 11, 27, 10, 0, 0).unwrap(),
    };
    caps.put(&cap).await.unwrap();
    caps.put(&ExecCapability {
        git_version: None,
        ..cap.clone()
    })
    .await
    .unwrap();
    let stored = caps
        .get(server.id(), AccessKind::Local)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.git_version, None, "overwritten by the last probe");
    assert_eq!(caps.list(Some(server.id())).await.unwrap().len(), 1);
    assert_eq!(caps.list(None).await.unwrap().len(), 1);

    // The events roundtrip through the outbox and reach the activity.
    p.projections.catch_up().await.unwrap();
    let page = p
        .activity
        .list_activity(
            &ActivityFilter {
                categories: vec![ActivityCategory::Git],
                ..ActivityFilter::default()
            },
            PageRequest {
                page: 0,
                page_size: 10,
            },
        )
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(
        page.items[0].message,
        "Repositorio Git detectado en web-01: /var/www/shop (solo lectura)"
    );

    // Removing the server forgets its repositories and capabilities.
    let mut server = p.servers.get(server.id()).await.unwrap().unwrap();
    server.remove(0, Utc::now()).unwrap();
    p.servers.delete(&mut server).await.unwrap();
    assert!(repos.list(None).await.unwrap().is_empty());
    assert!(caps.list(None).await.unwrap().is_empty());
}

/// Holds the server slot like a backup: a run that waits until the gate opens.
struct Gate {
    open: tokio::sync::Semaphore,
    started: Mutex<bool>,
}

#[async_trait]
impl RunHandler for Gate {
    async fn execute(
        &self,
        _run: RunId,
        _cancel: CancellationToken,
    ) -> Result<arka_application::execution::RunOutcome, AppError> {
        *self.started.lock().unwrap() = true;
        self.open.acquire().await.unwrap().forget();
        Ok(arka_application::execution::RunOutcome::Cancelled)
    }
}

/// An operation never overlaps a backup of the same server: it waits for its slot.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_operation_waits_for_the_backup_of_its_server() {
    let mut env = GitEnv::new();
    let executor = TokioRunExecutor::new(
        ExecutorDeps {
            runs: env.base.runs.clone(),
            staging: env.base.store.clone(),
            destination: env.base.store.clone(),
            clock: env.base.clock.clone(),
        },
        ExecutorLimits {
            max_concurrent_runs: 4,
            max_runs_per_server: 1,
            ..ExecutorLimits::default()
        },
    );
    let gate = Arc::new(Gate {
        open: tokio::sync::Semaphore::new(0),
        started: Mutex::new(false),
    });
    executor.bind(gate.clone()).unwrap();
    // The slots of the real executor: the ones its backups take.
    env.ctx.slots = Arc::new(executor.clone());
    let env = Arc::new(env);
    let server = env.sftp_server("web-01");
    let plan = env.base.seed_files_plan(&server, "/var/www");
    let run = env.base.queue_run(&plan);
    executor.submit(run).unwrap();
    for _ in 0..200 {
        if *gate.started.lock().unwrap() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(*gate.started.lock().unwrap(), "the backup is running");

    let repo = env.seed_repo(&server, "/var/www/shop", GitMode::Commands);
    let task = {
        let env = env.clone();
        tokio::spawn(async move {
            env.commands()
                .dispatch(RunGitOperation {
                    repo_id: repo.to_string(),
                    operation: GitOperationDto::Fetch,
                    confirmation: None,
                    safety_backup: true,
                })
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(env.operator.applied().is_empty(), "waits for the backup");
    assert!(!task.is_finished());
    // Another repository of the same server is busy too; the lock is per repository.
    assert!(env.ctx.locks.is_locked(repo));

    gate.open.add_permits(1);
    let out = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(out.safety.kind, SafetyKindDto::None);
    assert_eq!(env.operator.applied().len(), 1);
    assert!(executor.shutdown(Duration::from_secs(2)).await);
}
