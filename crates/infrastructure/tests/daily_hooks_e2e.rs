//! Scripts before and after a copy on a real SSH server (SDD §10.12): a run of a task with
//! scripts writes marker files on the server through SSH exec — the one before with the
//! variables of the run, the one after with its outcome — and "Probar" runs a script there.
//!
//! `cargo test -p arka-infrastructure --test daily_hooks_e2e -- --include-ignored` (Docker).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use arka_application::daily::hooks::HookRunner;
use arka_application::execution::RunOutcome;
use arka_application::ports::ServerRepository;
use arka_application::testing::{TestEnv, mysql_access};
use arka_domain::inventory::{
    Access, Host, HostKeyFingerprint, Port, SecretRef, Server, ServerName, SshAuth, Username,
};
use arka_domain::shared::ServerId;
use arka_domain::tasks::{
    BackupOptions, HookCommand, HookFailurePolicy, HookStage, HookVariables, PlanHooks,
    RetentionPolicy,
};
use arka_engines::sftp::SftpAuth;
use arka_engines::ssh_tunnel::SshTunnelInfo;
use arka_infrastructure::source_control::default_commands;
use secrecy::SecretString;
use testcontainers::core::{CmdWaitFor, ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio_util::sync::CancellationToken;

const USER: &str = "deploy";
const PASSWORD: &str = "hooks-Arka1";

async fn sshd() -> (ContainerAsync<GenericImage>, u16, String) {
    let ssh = GenericImage::new("linuxserver/openssh-server", "latest")
        .with_exposed_port(2222.tcp())
        .with_wait_for(WaitFor::message_on_stdout("[ls.io-init] done."))
        .with_env_var("PUID", "1000")
        .with_env_var("PGID", "1000")
        .with_env_var("USER_NAME", USER)
        .with_env_var("USER_PASSWORD", PASSWORD)
        .with_env_var("PASSWORD_ACCESS", "true")
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .expect("start sshd");
    let port = ssh.get_host_port_ipv4(2222).await.unwrap();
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
            user: USER.into(),
            auth: SftpAuth::Password(SecretString::from(PASSWORD)),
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

async fn read(container: &ContainerAsync<GenericImage>, path: &str) -> Option<String> {
    let mut res = container
        .exec(ExecCommand::new(["cat", path]).with_cmd_ready_condition(CmdWaitFor::exit()))
        .await
        .ok()?;
    let out = String::from_utf8_lossy(&res.stdout_to_vec().await.ok()?).into_owned();
    (res.exit_code().await.ok()? == Some(0)).then_some(out)
}

fn hook(stage: HookStage, args: &[&str]) -> HookCommand {
    HookCommand::new(
        stage,
        "sh",
        args.iter().map(|s| (*s).to_owned()).collect(),
        Duration::from_secs(30),
        HookFailurePolicy::AbortRun,
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs Docker"]
async fn a_run_writes_its_markers_through_ssh() {
    let (ssh, port, fingerprint) = sshd().await;
    let env = TestEnv::new();
    // The container listens on this machine (`seed_server` uses a host of the test network).
    let mut server = Server::register(
        ServerId::new(),
        ServerName::new("web-01").unwrap(),
        Host::parse("127.0.0.1").unwrap(),
        vec![
            mysql_access(),
            Access::Sftp {
                port: Port::new(port).unwrap(),
                user: Username::new(USER).unwrap(),
                auth: SshAuth::Password(SecretRef::new("arka/web-01/sftp").unwrap()),
                host_key: Some(HostKeyFingerprint::new(&fingerprint).unwrap()),
                jump: None,
            },
        ],
        vec![],
        env.clock.now(),
    )
    .unwrap();
    server.pull_events();
    env.servers.save(&mut server).await.unwrap();
    env.secrets.insert("arka/web-01/mysql", "pw");
    env.secrets.insert("arka/web-01/sftp", PASSWORD);
    let hooks = PlanHooks {
        before: Some(hook(
            HookStage::Before,
            &[
                "-c",
                "echo \"$1 $2 $3\" > /config/before.txt",
                "arka",
                "{plan}",
                "{server}",
                "{run_id}",
            ],
        )),
        after: Some(hook(
            HookStage::After,
            &["-c", "echo \"$1\" > /config/after.txt", "arka", "{outcome}"],
        )),
    };
    let plan = env.seed_db_plan_with(
        &server,
        "shop",
        RetentionPolicy::basic(),
        BackupOptions::default().with_hooks(hooks),
    );
    let runner = HookRunner::new(default_commands(), env.servers.clone(), env.secrets.clone());
    let run = env.queue_run(&plan);
    let outcome = env
        .pipeline()
        .with_hooks(runner.clone())
        .execute(run, CancellationToken::new())
        .await
        .unwrap();
    assert!(
        matches!(outcome, RunOutcome::Succeeded { .. }),
        "{outcome:?}"
    );
    let before = read(&ssh, "/config/before.txt")
        .await
        .expect("before marker");
    assert_eq!(before.trim(), format!("shop web-01 {run}"));
    let after = read(&ssh, "/config/after.txt").await.expect("after marker");
    assert_eq!(after.trim(), "succeeded");

    // "Probar": the same runner, sample variables.
    let probe = hook(
        HookStage::After,
        &["-c", "echo \"$1\"; exit 3", "arka", "{outcome}"],
    );
    let vars = HookVariables {
        plan: "shop".into(),
        server: "web-01".into(),
        run_id: "test".into(),
        outcome: Some(arka_domain::tasks::HookOutcome::Succeeded),
    };
    let result = runner
        .run(server.id(), &probe, &vars, CancellationToken::new())
        .await;
    assert_eq!(result.exit_code, Some(3), "{result:?}");
    assert_eq!(result.output.trim(), "succeeded");
}
