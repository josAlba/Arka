//! Git on real servers (SDD §6.14) with Docker:
//!
//! - an SSH server with `git` (`linuxserver/openssh-server` + `apk add git`) and a repository
//!   with branches, a merge, a tag and a remote one commit ahead: the capability probe, the
//!   detection (task roots, typical roots and `~`), status, graph, commit, fetch, pull and a
//!   confirmed `reset --hard` with its stash, all through `SSH exec`;
//! - an FTP server (`delfer/alpine-ftp-server`) with the *same* repository (fixed dates, so
//!   the same commit ids): the read-only mode mirrors `.git` and reads it with `gix`, giving
//!   the same graph as `git` on the SSH server, probable changes and no operations.
//!
//! `cargo test -p arka-infrastructure --test git_e2e -- --include-ignored` (Docker, network
//! for `apk add git`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

use std::sync::Arc;
use std::time::Duration;

use arka_application::AppError;
use arka_application::bus::{CommandBus, QueryBus};
use arka_application::dto::AccessKindDto;
use arka_application::ports::{BackupLauncher, ServerRepository};
use arka_application::source_control::commands::{
    AddGitRepository, DetectGitRepositories, ProbeExecCapability, RunGitOperation,
};
use arka_application::source_control::dto::{
    GitModeDto, GitOperationDto, PullStrategyDto, SafetyKindDto,
};
use arka_application::source_control::queries::{
    GetGitCommit, GetGitGraph, GetGitStatus, PreviewGitOperation,
};
use arka_application::source_control::{
    RepoLocks, SourceControlContext, register_commands, register_queries,
};
use arka_application::testing::{FakeServerSlots, FixedClock, InstantSleeper, MemorySecretStore};
use arka_domain::inventory::{
    Access, FtpSecurity, Host, HostKeyFingerprint, Port, SecretRef, Server, ServerName, SshAuth,
    Username,
};
use arka_domain::services::NextFireCalculator;
use arka_domain::shared::{PlanId, RunId, ServerId};
use arka_engines::sftp::SftpAuth;
use arka_engines::ssh_tunnel::SshTunnelInfo;
use arka_infrastructure::connectors::default_registry;
use arka_infrastructure::persistence::{Database, Persistence};
use arka_infrastructure::source_control::{
    SqliteCapabilityStore, SqliteGitRepositoryRepository, default_commands, default_engines,
};
use arka_time::Timestamp;
use async_trait::async_trait;
use secrecy::SecretString;
use testcontainers::core::{CmdWaitFor, ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

const SSH_USER: &str = "deploy";
const SSH_PASSWORD: &str = "git-Arka1";
const FTP_PASSWORD: &str = "ftp-Arka1";

async fn exec_ok(container: &ContainerAsync<GenericImage>, script: &str) -> String {
    let mut res = container
        .exec(ExecCommand::new(["sh", "-c", script]).with_cmd_ready_condition(CmdWaitFor::exit()))
        .await
        .unwrap();
    let out = String::from_utf8_lossy(&res.stdout_to_vec().await.unwrap()).into_owned();
    let err = String::from_utf8_lossy(&res.stderr_to_vec().await.unwrap()).into_owned();
    assert_eq!(
        res.exit_code().await.unwrap(),
        Some(0),
        "{script}\n{out}\n{err}"
    );
    out
}

/// The same history in both containers (fixed names and dates: the same commit ids).
fn repo_script(root: &str, owner: &str) -> String {
    format!(
        r#"set -e
apk add --no-cache git >/dev/null
export GIT_AUTHOR_NAME=Ana GIT_AUTHOR_EMAIL=ana@acme.es GIT_COMMITTER_NAME=Ana GIT_COMMITTER_EMAIL=ana@acme.es
at() {{ export GIT_AUTHOR_DATE="2026-01-$1T10:00:00Z" GIT_COMMITTER_DATE="2026-01-$1T10:00:00Z"; }}
R={root}
mkdir -p $R/www/shop && cd $R/www/shop
git init -q -b main
printf '<?php echo 1;\n' > index.php; git add .; at 01; git commit -q -m "Primera versión"
git checkout -q -b feature/pay; printf 'pay\n' > pay.php; git add .; at 02; git commit -q -m "Pasarela de pago"
git checkout -q main; printf '<?php echo 2;\n' > index.php; at 03; git commit -q -am "Segunda"
at 04; git merge -q --no-ff -m "Merge feature/pay" feature/pay
at 04; git tag -a v1.0 -m "release"
cd $R && git clone -q --bare www/shop origin.git
cd $R/www/shop && git remote add origin $R/origin.git && git fetch -q origin && git branch -q --set-upstream-to=origin/main main
git clone -q $R/origin.git $R/other && cd $R/other && printf 'r\n' > remote.txt && git add . && at 05 && git commit -q -m "Cambio remoto" && git push -q origin main
chown -R {owner} $R
"#
    )
}

struct NoLauncher;

#[async_trait]
impl BackupLauncher for NoLauncher {
    async fn launch(&self, _plan: PlanId) -> Result<RunId, AppError> {
        Err(AppError::Unavailable("no backups here".into()))
    }
}

struct Lab {
    _dir: tempfile::TempDir,
    p: Persistence,
    secrets: Arc<MemorySecretStore>,
    commands: CommandBus,
    queries: QueryBus,
}

async fn lab() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let clock = Arc::new(FixedClock::default());
    let p = Persistence::new(
        db.clone(),
        dir.path().join("ArkaBackups"),
        Arc::new(NextFireCalculator::utc()),
        clock.clone(),
    );
    let secrets = Arc::new(MemorySecretStore::default());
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
        secrets: secrets.clone(),
        slots: Arc::new(FakeServerSlots::default()),
        launcher: Arc::new(NoLauncher),
        sleeper: Arc::new(InstantSleeper::default()),
        clock,
        locks: Arc::new(RepoLocks::default()),
    };
    Lab {
        commands: register_commands(CommandBus::builder(p.scope.clone()), &ctx).build(),
        queries: register_queries(QueryBus::builder(), &ctx).build(),
        _dir: dir,
        p,
        secrets,
    }
}

async fn register(p: &Persistence, name: &str, access: Access) -> ServerId {
    let mut server = Server::register(
        ServerId::new(),
        ServerName::new(name).unwrap(),
        Host::parse("127.0.0.1").unwrap(),
        vec![access],
        vec![],
        Timestamp::now(),
    )
    .unwrap();
    p.servers.save(&mut server).await.unwrap();
    server.id()
}

async fn ssh_server() -> (ContainerAsync<GenericImage>, u16, String) {
    let ssh = GenericImage::new("linuxserver/openssh-server", "latest")
        .with_exposed_port(2222.tcp())
        .with_wait_for(WaitFor::message_on_stdout("[ls.io-init] done."))
        .with_env_var("PUID", "1000")
        .with_env_var("PGID", "1000")
        .with_env_var("USER_NAME", SSH_USER)
        .with_env_var("USER_PASSWORD", SSH_PASSWORD)
        .with_env_var("PASSWORD_ACCESS", "true")
        .with_startup_timeout(Duration::from_secs(120))
        .start()
        .await
        .expect("start sshd");
    let port = ssh.get_host_port_ipv4(2222).await.unwrap();
    exec_ok(&ssh, &repo_script("/config", "1000:1000")).await;
    let mut last = String::new();
    for _ in 0..60 {
        // The key is confirmed first (TOFU): an unknown one is never logged into.
        let key = match arka_engines::ssh_tunnel::scan_host_key("127.0.0.1", port).await {
            Ok(key) => key,
            Err(e) => {
                last = e.to_string();
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
        };
        let info = SshTunnelInfo {
            host: "127.0.0.1".into(),
            port,
            user: SSH_USER.into(),
            auth: SftpAuth::Password(SecretString::from(SSH_PASSWORD)),
            expected_host_key: Some(key),
            jump: None,
        };
        match arka_engines::ssh_exec::connect(&info).await {
            Ok(session) => {
                let fp = session.host_key_fingerprint().to_owned();
                session.close().await;
                return (ssh, port, fp);
            }
            Err(e) => last = e.to_string(),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("sshd never accepted the login: {last}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs Docker"]
async fn commands_over_ssh_and_read_only_over_ftp_agree() {
    let lab = lab().await;

    // --- SSH with git: Commands mode -------------------------------------------------------
    let (ssh, port, fingerprint) = ssh_server().await;
    lab.secrets.insert("arka/web/sftp", SSH_PASSWORD);
    let web = register(
        &lab.p,
        "web",
        Access::Sftp {
            port: Port::new(port).unwrap(),
            user: Username::new(SSH_USER).unwrap(),
            auth: SshAuth::Password(SecretRef::new("arka/web/sftp").unwrap()),
            host_key: Some(HostKeyFingerprint::new(&fingerprint).unwrap()),
            jump: None,
        },
    )
    .await;
    let cap = lab
        .commands
        .dispatch(ProbeExecCapability {
            server_id: web.to_string(),
            access: AccessKindDto::Sftp,
        })
        .await
        .unwrap();
    assert!(cap.can_exec);
    assert!(
        cap.git_version
            .as_deref()
            .is_some_and(|v| v.starts_with('2')),
        "{cap:?}"
    );
    // `~` is /config: the repository at /config/www/shop is found without any task.
    let found = lab
        .commands
        .dispatch(DetectGitRepositories {
            server_id: web.to_string(),
        })
        .await
        .unwrap();
    assert_eq!(found.mode, GitModeDto::Commands);
    let shop = found
        .repositories
        .iter()
        .find(|r| r.path == "/config/www/shop")
        .unwrap_or_else(|| panic!("{found:?}"))
        .id
        .clone();
    let status = lab
        .queries
        .ask(GetGitStatus {
            repo_id: shop.clone(),
        })
        .await
        .unwrap();
    assert_eq!(status.branch.as_deref(), Some("main"));
    assert_eq!(status.upstream.as_deref(), Some("origin/main"));
    assert!(status.changes.is_empty());
    let graph = lab
        .queries
        .ask(GetGitGraph {
            repo_id: shop.clone(),
            skip: None,
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(graph.commits.len(), 4);
    assert_eq!(graph.commits[0].parents.len(), 2, "the merge first");
    let commit = lab
        .queries
        .ask(GetGitCommit {
            repo_id: shop.clone(),
            commit: graph.commits[1].id.clone(),
        })
        .await
        .unwrap();
    assert!(!commit.files.is_empty());

    // Fetch + pull bring "Cambio remoto"; a reset needs "main" and stashes a local change.
    for op in [
        GitOperationDto::Fetch,
        GitOperationDto::Pull {
            strategy: PullStrategyDto::FfOnly,
        },
    ] {
        lab.commands
            .dispatch(RunGitOperation {
                repo_id: shop.clone(),
                operation: op,
                confirmation: None,
                safety_backup: true,
            })
            .await
            .unwrap();
    }
    let after = lab
        .queries
        .ask(GetGitStatus {
            repo_id: shop.clone(),
        })
        .await
        .unwrap();
    assert_eq!(after.head.as_ref().unwrap().summary, "Cambio remoto");
    exec_ok(&ssh, "printf 'local' >> /config/www/shop/index.php").await;
    let reset = GitOperationDto::ResetHard { to: "v1.0".into() };
    let preview = lab
        .queries
        .ask(PreviewGitOperation {
            repo_id: shop.clone(),
            operation: reset.clone(),
        })
        .await
        .unwrap();
    assert_eq!(preview.confirmation_word.as_deref(), Some("main"));
    assert_eq!(preview.impact.modified, ["index.php"]);
    assert_eq!(preview.impact.lost_commits_total, 1);
    let done = lab
        .commands
        .dispatch(RunGitOperation {
            repo_id: shop.clone(),
            operation: reset,
            confirmation: Some("main".into()),
            safety_backup: true,
        })
        .await
        .unwrap();
    assert_eq!(done.safety.kind, SafetyKindDto::Stash);
    assert!(done.safety.stashed);
    let stash = exec_ok(
        &ssh,
        "git -c safe.directory=* -C /config/www/shop stash list",
    )
    .await;
    assert!(stash.contains("arka: antes de reset_hard"), "{stash}");

    // --- FTP: the same repository, read-only -------------------------------------------------
    let pasv = 31_460;
    let mut image = GenericImage::new("delfer/alpine-ftp-server", "latest")
        .with_mapped_port(pasv + 10, 21.tcp())
        .with_env_var("USERS", format!("arka|{FTP_PASSWORD}|/home/arka|1000"))
        .with_env_var("MIN_PORT", pasv.to_string())
        .with_env_var("MAX_PORT", (pasv + 9).to_string())
        .with_env_var("CONF_force_dot_files", "YES")
        .with_startup_timeout(Duration::from_secs(120));
    for p in pasv..pasv + 10 {
        image = image.with_mapped_port(p, p.tcp());
    }
    let ftp = image.start().await.expect("start vsftpd");
    exec_ok(&ftp, &repo_script("/home/arka", "1000:1000")).await;
    exec_ok(&ftp, "printf 'changed!' >> /home/arka/www/shop/index.php").await;
    lab.secrets.insert("arka/files/ftp", FTP_PASSWORD);
    let files = register(
        &lab.p,
        "files",
        Access::Ftp {
            port: Port::new(pasv + 10).unwrap(),
            user: Username::new("arka").unwrap(),
            secret: SecretRef::new("arka/files/ftp").unwrap(),
            security: FtpSecurity::Plain,
            certificate: None,
        },
    )
    .await;
    // vsftpd needs a moment.
    let mut added = None;
    for _ in 0..40 {
        match lab
            .commands
            .dispatch(AddGitRepository {
                server_id: files.to_string(),
                path: "/home/arka/www/shop/".into(),
                access: None,
            })
            .await
        {
            Ok(id) => {
                added = Some(id);
                break;
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(300)).await,
        }
    }
    let ro = added.expect("the FTP repository").to_string();
    let ro_graph = lab
        .queries
        .ask(GetGitGraph {
            repo_id: ro.clone(),
            skip: None,
            limit: None,
        })
        .await
        .unwrap();
    let ids = |g: &arka_application::source_control::dto::GitGraphDto| {
        g.commits.iter().map(|c| c.id.clone()).collect::<Vec<_>>()
    };
    assert_eq!(
        ids(&ro_graph),
        ids(&graph),
        "gix over FTP reads what git reads over SSH"
    );
    let ro_status = lab
        .queries
        .ask(GetGitStatus {
            repo_id: ro.clone(),
        })
        .await
        .unwrap();
    assert_eq!(ro_status.mode, GitModeDto::ReadOnly);
    assert!(ro_status.probable);
    assert_eq!(ro_status.branch.as_deref(), Some("main"));
    assert_eq!(ro_status.changes.len(), 1, "{ro_status:?}");
    assert_eq!(ro_status.changes[0].path, "index.php");
    let refused = lab
        .commands
        .dispatch(RunGitOperation {
            repo_id: ro.clone(),
            operation: GitOperationDto::Fetch,
            confirmation: None,
            safety_backup: true,
        })
        .await;
    assert_eq!(
        refused.unwrap_err().message_key(),
        "errors.validation.gitReadOnly"
    );
    // A second read only downloads what changed (a new ref).
    exec_ok(&ftp, "git -c safe.directory=* -C /home/arka/www/shop branch nueva && chown -R 1000:1000 /home/arka/www/shop/.git").await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    let again = lab
        .queries
        .ask(GetGitGraph {
            repo_id: ro,
            skip: None,
            limit: None,
        })
        .await
        .unwrap();
    assert!(again.refs.iter().any(|r| r.name == "nueva"));
}
