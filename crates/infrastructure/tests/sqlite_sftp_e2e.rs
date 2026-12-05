//! SQLite databases of a server over SFTP (ADR-007, SDD §11.2) with Docker
//! (`linuxserver/openssh-server`):
//!
//! 1. Without `sqlite3` on the server: the file and its WAL are downloaded as they are, the
//!    rows still in the WAL are in the copy, and the dump carries the "maybe inconsistent"
//!    warning.
//! 2. With `sqlite3` (`apk add sqlite`): `sqlite3 .backup` on the server makes the copy, no
//!    warning, and its temporary file never stays (next to the database or in `/tmp`).
//! 3. Restores: a new file, then some tables replaced in the original (its WAL removed), with
//!    the rows counted on the server — the same rows and checksums as the source.
//!
//! `cargo test -p arka-infrastructure --test sqlite_sftp_e2e -- --include-ignored` (Docker,
//! network for `apk add sqlite`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

use std::time::Duration;

use arka_application::ports::{DatabaseDumper, DatabaseRestorer, ResolvedAccess, TransferContext};
use arka_domain::inventory::{
    Access, Host, HostKeyFingerprint, Port, SecretRef, SshAuth, Username,
};
use arka_domain::restore::DbRestoreMode;
use arka_domain::shared::ServerId;
use arka_domain::tasks::{DbName, RemotePath, TableFilter, TableName, TableSelection};
use arka_engines::local_write::WriteMeta;
use arka_engines::sftp::{SftpAuth, SftpClient, SftpConnInfo};
use arka_infrastructure::connectors::SqliteConnector;
use secrecy::SecretString;
use testcontainers::core::{CmdWaitFor, ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio_util::sync::CancellationToken;

const USER: &str = "deploy";
const PASSWORD: &str = "sqlite-Arka1";
const DB: &str = "/config/data/app.db";

async fn exec(container: &ContainerAsync<GenericImage>, script: &str) -> (i64, String) {
    let mut res = container
        .exec(ExecCommand::new(["sh", "-c", script]).with_cmd_ready_condition(CmdWaitFor::exit()))
        .await
        .unwrap();
    let out = String::from_utf8_lossy(&res.stdout_to_vec().await.unwrap()).into_owned();
    (res.exit_code().await.unwrap().unwrap_or(-1), out)
}

fn info(port: u16, fingerprint: Option<String>) -> SftpConnInfo {
    SftpConnInfo {
        host: "127.0.0.1".into(),
        port,
        user: USER.into(),
        auth: SftpAuth::Password(SecretString::from(PASSWORD)),
        expected_host_key: fingerprint,
        jump: None,
    }
}

fn access(port: u16, fingerprint: &str, file: &str) -> ResolvedAccess {
    let secret = SecretRef::new("arka/test/sftp-password").unwrap();
    ResolvedAccess::new(
        ServerId::new(),
        Host::parse("127.0.0.1").unwrap(),
        Access::Sftp {
            port: Port::new(port).unwrap(),
            user: Username::new(USER).unwrap(),
            auth: SshAuth::Password(secret.clone()),
            host_key: Some(HostKeyFingerprint::new(fingerprint).unwrap()),
            jump: None,
        },
        Duration::from_secs(20),
        vec![(secret, SecretString::from(PASSWORD))],
    )
    .with_sqlite_file(RemotePath::new(file).unwrap())
}

fn ctx() -> TransferContext {
    TransferContext::detached(CancellationToken::new())
}

/// A WAL database whose last rows live only in the WAL (the writer never checkpoints).
fn seed(dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let path = dir.join("app.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE orders (id INTEGER PRIMARY KEY, total REAL, note TEXT);
         CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT);",
    )
    .unwrap();
    for i in 0..300 {
        conn.execute(
            "INSERT INTO orders (total, note) VALUES (?1, ?2)",
            rusqlite::params![f64::from(i) * 1.5, format!("pedido {i} ñ")],
        )
        .unwrap();
    }
    conn.execute_batch("INSERT INTO customers (name) VALUES ('Ana'), ('Luis'), ('Eva');")
        .unwrap();
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA wal_autocheckpoint = 0;")
        .unwrap();
    // Only in the WAL.
    conn.execute_batch("INSERT INTO customers (name) VALUES ('Solo en el WAL');")
        .unwrap();
    let main = dir.join("main.copy");
    let wal = dir.join("wal.copy");
    std::fs::copy(&path, &main).unwrap();
    std::fs::copy(dir.join("app.db-wal"), &wal).unwrap();
    drop(conn);
    (main, wal)
}

fn checksum(path: &std::path::Path, table: &str) -> (u64, String) {
    let d = arka_engines::sqlite::describe(
        path,
        true,
        Some(&[table.to_owned()]),
        &CancellationToken::new(),
    )
    .unwrap();
    (
        d.tables[0].rows.unwrap(),
        d.tables[0].sha256.clone().unwrap(),
    )
}

async fn upload(client: &SftpClient, local: &std::path::Path, remote: &str) {
    let file = tokio::fs::File::open(local).await.unwrap();
    client
        .write_atomic(
            remote,
            WriteMeta {
                mtime: None,
                mode: Some(0o644),
            },
            file,
            &|_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs Docker"]
async fn sqlite_over_sftp_with_and_without_sqlite3() {
    let ssh = GenericImage::new("linuxserver/openssh-server", "latest")
        .with_exposed_port(2222.tcp())
        .with_wait_for(WaitFor::message_on_stdout("[ls.io-init] done."))
        .with_env_var("PUID", "1000")
        .with_env_var("PGID", "1000")
        .with_env_var("USER_NAME", USER)
        .with_env_var("USER_PASSWORD", PASSWORD)
        .with_env_var("PASSWORD_ACCESS", "true")
        .with_startup_timeout(Duration::from_secs(120))
        .start()
        .await
        .expect("start sshd");
    let port = ssh.get_host_port_ipv4(2222).await.unwrap();
    let (code, _) = exec(
        &ssh,
        "mkdir -p /config/data && chown 1000:1000 /config/data",
    )
    .await;
    assert_eq!(code, 0);
    let mut fingerprint = None;
    for _ in 0..240 {
        // Learn the host key without logging in (TOFU), then wait for the login to work.
        if let Ok(key) = arka_engines::ssh_tunnel::scan_host_key("127.0.0.1", port).await
            && let Ok(client) = SftpClient::connect(&info(port, Some(key.clone()))).await
        {
            client.close().await;
            fingerprint = Some(key);
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let fingerprint = fingerprint.expect("sshd never accepted the login");
    let dir = tempfile::tempdir().unwrap();
    let (main, wal) = seed(dir.path());
    let client = SftpClient::connect(&info(port, Some(fingerprint.clone())))
        .await
        .unwrap();
    upload(&client, &main, DB).await;
    upload(&client, &wal, &format!("{DB}-wal")).await;

    let connector = SqliteConnector::with_work_root(dir.path().join("work"));
    let conn = access(port, &fingerprint, DB);
    let db = DbName::new("app.db").unwrap();

    // 1. No sqlite3 on the server: downloaded with its WAL, and a warning.
    let (code, _) = exec(&ssh, "command -v sqlite3").await;
    assert_ne!(code, 0, "the image must start without sqlite3");
    let mut first: Vec<u8> = Vec::new();
    let stats = connector
        .dump(
            &conn,
            &db,
            &TableSelection::all(),
            &mut futures::io::Cursor::new(&mut first),
            &ctx(),
        )
        .await
        .unwrap();
    assert_eq!(stats.warnings.len(), 1, "{:?}", stats.warnings);
    assert_eq!(stats.warnings[0].code, "SqliteCopyNotConsistent");
    let customers = stats
        .per_table
        .iter()
        .find(|t| t.name == "customers")
        .unwrap();
    assert_eq!(customers.rows, 4, "the row of the WAL is in the copy");
    let catalog = connector.inspect(&conn, &db).await.unwrap();
    assert_eq!(catalog.tables.len(), 2);

    // 2. With sqlite3: a consistent online backup, its temporary file removed.
    let (code, out) = exec(
        &ssh,
        "apk add --no-cache sqlite >/dev/null 2>&1; command -v sqlite3",
    )
    .await;
    assert_eq!(code, 0, "apk add sqlite: {out}");
    let mut second: Vec<u8> = Vec::new();
    let stats = connector
        .dump(
            &conn,
            &db,
            &TableSelection::all(),
            &mut futures::io::Cursor::new(&mut second),
            &ctx(),
        )
        .await
        .unwrap();
    assert!(stats.warnings.is_empty(), "{:?}", stats.warnings);
    assert_eq!(stats.rows, 304);
    let (_, leftovers) = exec(&ssh, "ls -a /config/data /tmp | grep -c arka || true").await;
    assert_eq!(
        leftovers.trim(),
        "0",
        "no temporary copy stays on the server"
    );
    let version = dir.path().join("version.sqlite");
    std::fs::write(&version, &second).unwrap();

    // 3a. Restore as a new file on the server.
    let new_path = "/config/data/restored/app.db";
    let target = access(port, &fingerprint, new_path);
    assert!(!connector.database_exists(&target, &db).await.unwrap());
    connector
        .restore(
            &target,
            &db,
            &DbRestoreMode::CreateNew,
            &TableFilter::All,
            Box::new(futures::io::Cursor::new(second.clone())),
            &ctx(),
        )
        .await
        .unwrap();
    assert_eq!(
        connector
            .count_rows(&target, &db, &["orders".to_owned(), "customers".to_owned()])
            .await
            .unwrap(),
        vec![("orders".to_owned(), 300), ("customers".to_owned(), 4)]
    );
    let back = dir.path().join("back.sqlite");
    arka_engines::sqlite::remote::download(
        &client,
        new_path,
        &back,
        &|_| {},
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(checksum(&version, "orders"), checksum(&back, "orders"));

    // 3b. The application lost its customers; only that table comes back from the version.
    let (code, out) = exec(
        &ssh,
        &format!("sqlite3 {DB} \"DELETE FROM customers; INSERT INTO orders (total) VALUES (1);\""),
    )
    .await;
    assert_eq!(code, 0, "{out}");
    connector
        .restore(
            &conn,
            &db,
            &DbRestoreMode::ReplaceExisting {
                confirmed_name: db.clone(),
            },
            &TableFilter::Only(vec![TableName::new("customers").unwrap()]),
            Box::new(futures::io::Cursor::new(second.clone())),
            &ctx(),
        )
        .await
        .unwrap();
    assert_eq!(
        connector
            .count_rows(&conn, &db, &["customers".to_owned(), "orders".to_owned()])
            .await
            .unwrap(),
        vec![("customers".to_owned(), 4), ("orders".to_owned(), 301)]
    );
    let (_, wal_left) = exec(&ssh, &format!("test -e {DB}-wal && echo yes || echo no")).await;
    assert_eq!(
        wal_left.trim(),
        "no",
        "the stale WAL of the old file is gone"
    );
    client.close().await;
    // Undo of the CreateNew removes the new file.
    connector.drop_database(&target, &db).await.unwrap();
    assert!(!connector.database_exists(&target, &db).await.unwrap());
}
