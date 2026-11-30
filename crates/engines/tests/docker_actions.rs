//! Phase 3 of containers against a real engine (`docker:dind`) reachable only through SSH:
//! the actions of the user (restart, stop, start) and the logs (tail and a cancelled
//! follow) over the API and over the CLI fallback, and the round trip of a MySQL and a
//! PostgreSQL database inside containers (`docker exec`: dump → restore into a new database
//! → same rows and checksums).
//!
//! `cargo test -p arka-engines --test docker_actions -- --include-ignored` (Docker; the DB
//! test copies `mysql:8.4` and `postgres:16` from the host into dind).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod docker_lab;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use arka_engines::docker::db_exec::{self, DbDumpOptions, DbExecEngine, DbExecTarget};
use arka_engines::docker::{
    ActionDone, ContainerOp, DockerActionClient, DockerClient, DockerTarget, LogsOptions, Transport,
};
use arka_engines::sftp::SftpAuth;
use arka_engines::ssh_tunnel::SshTunnelInfo;
use docker_lab::{DockerLab, SOCKET, SSH_PASSWORD, SSH_USER};
use secrecy::SecretString;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

async fn target(lab: &DockerLab) -> DockerTarget {
    // Learn the host key once (TOFU), then require it.
    let open = DockerTarget::Ssh {
        ssh: info(lab, None),
        socket: SOCKET.into(),
    };
    let client = DockerClient::connect(&open).await.unwrap();
    let key = client.host_key_fingerprint().unwrap().to_owned();
    client.close().await;
    DockerTarget::Ssh {
        ssh: info(lab, Some(key)),
        socket: SOCKET.into(),
    }
}

fn info(lab: &DockerLab, key: Option<String>) -> SshTunnelInfo {
    SshTunnelInfo {
        host: "127.0.0.1".into(),
        port: lab.ssh_port,
        user: SSH_USER.into(),
        auth: SftpAuth::Password(SecretString::from(SSH_PASSWORD.to_owned())),
        expected_host_key: key,
    }
}

async fn state_of(lab: &DockerLab, name: &str) -> String {
    lab.docker(&format!("inspect -f '{{{{.State.Status}}}}' {name}"))
        .await
        .trim()
        .to_owned()
}

async fn id_of(lab: &DockerLab, name: &str) -> String {
    lab.docker(&format!("inspect -f '{{{{.Id}}}}' {name}"))
        .await
        .trim()
        .to_owned()
}

async fn collect(rx: &mut mpsc::Receiver<arka_engines::docker::LogChunk>) -> (String, String) {
    let (mut out, mut err) = (String::new(), String::new());
    while let Some(c) = rx.recv().await {
        let text = String::from_utf8_lossy(&c.data).into_owned();
        if c.stderr {
            err.push_str(&text);
        } else {
            out.push_str(&text);
        }
    }
    (out, err)
}

/// Restart, stop, start and logs with one client.
async fn exercise(lab: &DockerLab, client: &DockerActionClient) {
    let id = id_of(lab, "talker").await;
    assert_eq!(state_of(lab, "talker").await, "running");

    // Logs: the last lines, both streams.
    let (tx, mut rx) = mpsc::channel(64);
    let cancel = CancellationToken::new();
    let options = LogsOptions {
        tail: 3,
        follow: false,
        timestamps: false,
    };
    client.logs(&id, options, &tx, &cancel).await.unwrap();
    drop(tx);
    let (out, err) = collect(&mut rx).await;
    assert!(out.contains("tick"), "stdout: {out:?}");
    assert!(
        err.contains("warn") || client.transport() == Transport::Cli,
        "stderr: {err:?}"
    );
    assert!(out.lines().count() <= 3);

    // Follow, then cancel: it ends promptly.
    let (tx, mut rx) = mpsc::channel(64);
    let cancel = CancellationToken::new();
    let follow = LogsOptions {
        tail: 1,
        follow: true,
        timestamps: true,
    };
    let stopper = {
        let cancel = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(2_500)).await;
            cancel.cancel();
        })
    };
    let started = std::time::Instant::now();
    tokio::time::timeout(
        Duration::from_secs(20),
        client.logs(&id, follow, &tx, &cancel),
    )
    .await
    .expect("a cancelled follow ends")
    .unwrap();
    stopper.await.unwrap();
    drop(tx);
    let (out, _) = collect(&mut rx).await;
    assert!(started.elapsed() >= Duration::from_secs(2));
    assert!(
        out.matches("tick").count() >= 2,
        "new lines arrived while following: {out:?}"
    );
    assert!(out.starts_with("20"), "timestamps: {out:?}");

    // Restart, stop (twice: the second has nothing to do), start.
    assert_eq!(
        client.act(ContainerOp::Restart, &id).await.unwrap(),
        ActionDone::Done
    );
    assert_eq!(state_of(lab, "talker").await, "running");
    assert_eq!(
        client.act(ContainerOp::Stop, &id).await.unwrap(),
        ActionDone::Done
    );
    assert_eq!(state_of(lab, "talker").await, "exited");
    let again = client.act(ContainerOp::Stop, &id).await.unwrap();
    if client.transport() == Transport::Api {
        assert_eq!(again, ActionDone::AlreadyInState);
    }
    assert_eq!(
        client.act(ContainerOp::Start, &id).await.unwrap(),
        ActionDone::Done
    );
    assert_eq!(state_of(lab, "talker").await, "running");
    // An unknown container is an error, not a panic.
    assert!(
        client
            .act(ContainerOp::Start, &"f".repeat(64))
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn actions_and_logs_over_the_api_and_the_cli() {
    let lab = DockerLab::start(true).await;
    lab.docker(
        "run -d --name talker arka/mini:1 sh -c \
         'while true; do echo tick; echo warn >&2; sleep 0.5; done'",
    )
    .await;
    let target = target(&lab).await;

    let client = DockerActionClient::connect(&target).await.unwrap();
    assert_eq!(client.transport(), Transport::Api);
    exercise(&lab, &client).await;
    client.close().await;

    // Without socket forwarding: the CLI over exec.
    lab.set_forwarding(false).await;
    let client = DockerActionClient::connect(&target).await.unwrap();
    assert_eq!(client.transport(), Transport::Cli);
    exercise(&lab, &client).await;
    client.close().await;
    lab.stop().await;
}

/// Copies an image of the host into dind (no registry needed inside).
async fn load_image(lab: &DockerLab, image: &str) {
    let host = std::process::Command::new("docker")
        .args(["image", "inspect", image])
        .output()
        .unwrap();
    if !host.status.success() {
        let pull = std::process::Command::new("docker")
            .args(["pull", image])
            .output()
            .unwrap();
        assert!(pull.status.success(), "docker pull {image}");
    }
    let id = lab.dind.id().to_owned();
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            "docker save {image} | docker exec -i {id} docker load"
        ))
        .status()
        .unwrap();
    assert!(status.success(), "load {image} into dind");
}

/// Waits until the server answers three times in a row: the images first start a temporary
/// server (socket only) to initialise the database, stop it and start the real one. On a slow
/// runner (dind on a shared disk) the initialisation can take minutes: the wait is bounded by
/// the clock, stops early if the container exits, and the panic carries the container's state
/// and the tail of its log.
async fn wait_ready(lab: &DockerLab, target: &DbExecTarget) {
    let name = &target.container;
    let deadline = std::time::Instant::now() + Duration::from_secs(15 * 60);
    let mut last = String::new();
    let mut streak = 0;
    loop {
        match db_exec::query(target, Some("shop"), "SELECT 1").await {
            Ok(_) => {
                streak += 1;
                if streak >= 3 {
                    return;
                }
            }
            Err(e) => {
                streak = 0;
                last = e.to_string();
            }
        }
        let state = state_of(lab, name).await;
        let exited = state != "running" && state != "created" && state != "restarting";
        if exited || std::time::Instant::now() >= deadline {
            let logs = lab.docker(&format!("logs --tail 60 {name} 2>&1")).await;
            panic!(
                "the database in {name} never answered (container {state}): {last}\n--- docker logs {name} ---\n{logs}"
            );
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn round_trip(target: &DbExecTarget, seed: &[&str], checksum: &str) {
    for sql in seed {
        db_exec::query(target, Some("shop"), sql).await.unwrap();
    }
    let dbs = db_exec::list_databases(target).await.unwrap();
    assert!(dbs.iter().any(|d| d.name == "shop"), "{dbs:?}");
    assert!(db_exec::database_exists(target, "shop").await.unwrap());
    assert!(
        !db_exec::database_exists(target, "shop_restored")
            .await
            .unwrap()
    );

    // Dump to this Mac.
    let mut sql = Vec::new();
    let stats = db_exec::dump(
        target,
        "shop",
        &DbDumpOptions::default(),
        &mut sql,
        &|_| {},
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(stats.bytes, sql.len() as u64);
    let rows: u64 = stats.tables.iter().map(|t| t.rows).sum();
    assert_eq!(rows, 4, "{:?}", stats.tables);
    let text = String::from_utf8_lossy(&sql);
    assert!(
        !text.contains("hunter2-db"),
        "the password never reaches the dump"
    );

    // Restore into a new database of the same container and compare.
    let created = AtomicBool::new(false);
    let restored = db_exec::restore(
        target,
        "shop_restored",
        true,
        &mut &sql[..],
        &|_| {},
        &CancellationToken::new(),
        &created,
    )
    .await
    .unwrap();
    assert_eq!(restored, sql.len() as u64);
    assert!(created.load(Ordering::SeqCst));
    // A second new database with the same name is refused and not reported as created.
    let again = AtomicBool::new(false);
    db_exec::restore(
        target,
        "shop_restored",
        true,
        &mut &sql[..],
        &|_| {},
        &CancellationToken::new(),
        &again,
    )
    .await
    .unwrap_err();
    assert!(!again.load(Ordering::SeqCst));
    let tables = db_exec::tables(target, "shop_restored").await.unwrap();
    assert_eq!(tables.len(), 2, "{tables:?}");
    let a = db_exec::query(target, Some("shop"), checksum)
        .await
        .unwrap();
    let b = db_exec::query(target, Some("shop_restored"), checksum)
        .await
        .unwrap();
    assert_eq!(a, b, "same content");
    let counts = db_exec::count_rows(target, "shop_restored", &tables)
        .await
        .unwrap();
    assert_eq!(counts.iter().map(|(_, n)| n).sum::<u64>(), 4);
    // Replace the original in place (the dump drops and recreates its objects).
    db_exec::restore(
        target,
        "shop",
        false,
        &mut &sql[..],
        &|_| {},
        &CancellationToken::new(),
        &AtomicBool::new(false),
    )
    .await
    .unwrap();
    assert_eq!(
        db_exec::query(target, Some("shop"), checksum)
            .await
            .unwrap(),
        a
    );
    db_exec::drop_database(target, "shop_restored")
        .await
        .unwrap();
    assert!(
        !db_exec::database_exists(target, "shop_restored")
            .await
            .unwrap()
    );

    // A wrong password is an authentication error (MySQL; the PostgreSQL image trusts its
    // local socket, so any password works there).
    if target.engine == DbExecEngine::MySql {
        let mut wrong = target.clone();
        wrong.password = SecretString::from("nope".to_owned());
        let err = db_exec::query(&wrong, None, "SELECT 1").await.unwrap_err();
        assert!(matches!(err, arka_engines::EngineError::Auth(_)), "{err:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn a_database_in_a_container_round_trips_through_docker_exec() {
    let lab = DockerLab::start(true).await;
    load_image(&lab, "mysql:8.4").await;
    load_image(&lab, "postgres:16").await;
    // A bounded open-files limit: under an engine whose limit is "infinity" (containerd's
    // default on some hosts, inherited by dind) mysqld can hang while it initialises.
    lab.docker(
        "run -d --name shop-mysql --ulimit nofile=65536:65536 -e MYSQL_ROOT_PASSWORD=hunter2-db -e MYSQL_DATABASE=shop mysql:8.4",
    )
    .await;
    lab.docker(
        "run -d --name shop-pg --ulimit nofile=65536:65536 -e POSTGRES_PASSWORD=hunter2-db -e POSTGRES_DB=shop postgres:16",
    )
    .await;
    let docker = target(&lab).await;
    let mysql = DbExecTarget {
        docker: docker.clone(),
        container: "shop-mysql".into(),
        engine: DbExecEngine::MySql,
        user: "root".into(),
        password: SecretString::from("hunter2-db".to_owned()),
    };
    let pg = DbExecTarget {
        docker,
        container: "shop-pg".into(),
        engine: DbExecEngine::Postgres,
        user: "postgres".into(),
        password: SecretString::from("hunter2-db".to_owned()),
    };
    wait_ready(&lab, &mysql).await;
    wait_ready(&lab, &pg).await;

    round_trip(
        &mysql,
        &[
            "CREATE TABLE orders (id INT PRIMARY KEY, note TEXT, data BLOB, at DATETIME NULL)",
            "INSERT INTO orders VALUES (1, 'it''s ; (tricky)', 0x00FF, NOW()), (2, '😀 emoji', NULL, NULL), (3, NULL, '', '2026-01-01 00:00:00')",
            "CREATE TABLE notes (id INT PRIMARY KEY, body JSON)",
            "INSERT INTO notes VALUES (1, '{\"a\": [1, 2]}')",
        ],
        "SELECT CONCAT((SELECT COUNT(*) FROM orders), ':', (SELECT COALESCE(SUM(CRC32(CONCAT_WS('|', id, note, HEX(data), at))), 0) FROM orders), ':', (SELECT COUNT(*) FROM notes))",
    )
    .await;
    round_trip(
        &pg,
        &[
            "CREATE TABLE orders (id INT PRIMARY KEY, note TEXT, data BYTEA, at TIMESTAMP NULL)",
            "INSERT INTO orders VALUES (1, 'it''s ; (tricky)', '\\x00ff', now()), (2, '😀 emoji', NULL, NULL), (3, NULL, '', '2026-01-01')",
            "CREATE TABLE notes (id INT PRIMARY KEY, body JSONB)",
            "INSERT INTO notes VALUES (1, '{\"a\": [1, 2]}')",
        ],
        "SELECT md5(string_agg(t::text, ',' ORDER BY id)) || ':' || (SELECT count(*) FROM notes) FROM orders t",
    )
    .await;
    lab.stop().await;
}
