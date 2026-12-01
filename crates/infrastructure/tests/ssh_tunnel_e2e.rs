//! SSH tunnels to databases that only listen on an internal Docker network, reachable only
//! through a bastion (`linuxserver/openssh-server`): TOFU of the bastion and a changed key
//! refused; dump and restore of MySQL 8.4 and PostgreSQL 16 through the tunnel (contract
//! battery and the REAL pipelines); concurrency (several dumps at once, each with its own
//! ephemeral port) and a cancelled dump that closes its tunnel.
//!
//! `cargo test -p arka-infrastructure --test ssh_tunnel_e2e -- --include-ignored`
//! (Docker; PostgreSQL needs `pg_dump`/`psql` on this computer).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

mod contract;
mod phase2;
mod tofu;

use std::time::{Duration, Instant};

use arka_application::commands::{RestoreItemInput, RestoreTargetInput};
use arka_application::dto::{AccessKindDto, DbRestoreModeDto};
use arka_application::ports::{
    AccessTestReport, AccessTester, ConnectorErrorKind, DatabaseDumper, HealthProbe,
    ResolvedAccess, TransferContext,
};
use arka_domain::inventory::{
    Access, AccessKind, Host, HostKeyFingerprint, Port, SecretRef, ServerHealth, SshAuth,
    SshTunnel, TlsMode, Username,
};
use arka_domain::shared::ServerId;
use arka_domain::tasks::{DbName, Source, TableSelection};
use arka_engines::sftp::SftpAuth;
use arka_engines::ssh_tunnel::{self, SshTunnelInfo};
use arka_infrastructure::connectors::{
    CompositeHealthProbe, MySqlConnector, PostgresConnector, default_registry,
    default_restore_registry,
};
use phase2::{
    MYSQL_ROOT_PW, PG_PASSWORD, PG_SEED, assert_succeeded, exec_ok, exec_until_ok, harness,
    mysql_exec, pg_checksums, psql,
};
use secrecy::SecretString;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio_util::sync::CancellationToken;

const JUMP_PW: &str = "jump-Arka1";
const OTHER_KEY: &str = "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s";

struct Lab {
    mysql: ContainerAsync<GenericImage>,
    pg: ContainerAsync<GenericImage>,
    mysql_host: String,
    pg_host: String,
    bastion: ContainerAsync<GenericImage>,
    bastion_port: u16,
}

async fn lab() -> Lab {
    let tag = std::process::id();
    let network = format!("arka-tunnel-{tag}");
    let mysql_host = format!("arka-mysql-{tag}");
    let pg_host = format!("arka-pg-{tag}");
    // Neither database publishes a port: only the bastion can reach them.
    let mysql = GenericImage::new("mysql", "8.4")
        .with_wait_for(WaitFor::Nothing)
        .with_network(&network)
        .with_container_name(&mysql_host)
        .with_env_var("MYSQL_ROOT_PASSWORD", MYSQL_ROOT_PW)
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .expect("start mysql");
    let pg = GenericImage::new("postgres", "16")
        .with_wait_for(WaitFor::Nothing)
        .with_network(&network)
        .with_container_name(&pg_host)
        .with_env_var("POSTGRES_PASSWORD", PG_PASSWORD)
        .start()
        .await
        .expect("start postgres");
    let bastion = GenericImage::new("linuxserver/openssh-server", "latest")
        .with_exposed_port(2222.tcp())
        .with_wait_for(WaitFor::message_on_stdout("[ls.io-init] done."))
        .with_network(&network)
        .with_env_var("PUID", "1000")
        .with_env_var("PGID", "1000")
        .with_env_var("USER_NAME", "jump")
        .with_env_var("USER_PASSWORD", JUMP_PW)
        .with_env_var("PASSWORD_ACCESS", "true")
        .with_startup_timeout(Duration::from_secs(120))
        .start()
        .await
        .expect("start the bastion");
    let bastion_port = bastion.get_host_port_ipv4(2222).await.unwrap();
    // The image forbids forwarding by default: allow it and reload sshd.
    exec_ok(
        &bastion,
        "sed -i 's/^AllowTcpForwarding no/AllowTcpForwarding yes/' /config/sshd/sshd_config && \
         kill -HUP $(cat /config/sshd.pid)",
    )
    .await;
    exec_until_ok(
        &mysql,
        &format!("mysql -h127.0.0.1 -uroot -p'{MYSQL_ROOT_PW}' -e 'select 1'"),
    )
    .await;
    exec_until_ok(&pg, "psql -U postgres -h 127.0.0.1 -c 'select 1'").await;
    mysql_exec(
        &mysql,
        "CREATE DATABASE shop; CREATE TABLE shop.customers (id INT PRIMARY KEY, name VARCHAR(50)); \
         INSERT INTO shop.customers VALUES (1, 'Ana'), (2, 'Luis'); \
         CREATE TABLE shop.bulk (id INT PRIMARY KEY, payload VARCHAR(250)); \
         SET SESSION cte_max_recursion_depth = 100000; \
         INSERT INTO shop.bulk WITH RECURSIVE s(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM s WHERE n < 60000) \
           SELECT n, REPEAT('x', 200) FROM s;",
    )
    .await;
    psql(&pg, "postgres", "CREATE DATABASE shop").await;
    psql(&pg, "shop", PG_SEED).await;
    Lab {
        mysql,
        pg,
        mysql_host,
        pg_host,
        bastion,
        bastion_port,
    }
}

fn tunnel(port: u16, host_key: Option<&str>) -> SshTunnel {
    SshTunnel::new(
        Host::parse("127.0.0.1").unwrap(),
        Port::new(port).unwrap(),
        Username::new("jump").unwrap(),
        SshAuth::Password(SecretRef::new("arka/test/jump").unwrap()),
        host_key.map(|k| HostKeyFingerprint::new(k).unwrap()),
    )
}

fn mysql_access(lab: &Lab, host_key: Option<&str>) -> Access {
    Access::MySql {
        port: Port::MYSQL,
        user: Username::new("root").unwrap(),
        secret: SecretRef::new("arka/test/mysql").unwrap(),
        // TLS inside the tunnel too (the image's certificate is self-signed).
        tls: TlsMode::Required,
        tunnel: Some(tunnel(lab.bastion_port, host_key)),
        certificate: None,
    }
}

fn pg_access(lab: &Lab, host_key: Option<&str>) -> Access {
    Access::Postgres {
        port: Port::POSTGRES,
        user: Username::new("postgres").unwrap(),
        secret: SecretRef::new("arka/test/pg").unwrap(),
        tls: TlsMode::Preferred,
        tunnel: Some(tunnel(lab.bastion_port, host_key)),
        certificate: None,
    }
}

fn secrets() -> Vec<(SecretRef, SecretString)> {
    [
        ("arka/test/jump", JUMP_PW),
        ("arka/test/mysql", MYSQL_ROOT_PW),
        ("arka/test/pg", PG_PASSWORD),
    ]
    .into_iter()
    .map(|(r, s)| (SecretRef::new(r).unwrap(), SecretString::from(s)))
    .collect()
}

fn resolved(host: &str, access: Access) -> ResolvedAccess {
    ResolvedAccess::new(
        ServerId::new(),
        Host::parse(host).unwrap(),
        access,
        Duration::from_secs(30),
        secrets(),
    )
}

async fn no_tunnel_left() {
    let deadline = Instant::now() + Duration::from_secs(10);
    while ssh_tunnel::open_tunnels() > 0 {
        assert!(
            Instant::now() < deadline,
            "{} tunnels still open",
            ssh_tunnel::open_tunnels()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[ignore = "requires Docker (mysql:8.4, postgres:16, linuxserver/openssh-server) and pg_dump/psql"]
async fn databases_through_an_ssh_tunnel() {
    let lab = lab().await;
    let mysql = MySqlConnector::new();
    let pg = PostgresConnector::new();

    // --- TOFU: the test reports the bastion's key; backups refuse it until it is trusted.
    let unknown = resolved(&lab.mysql_host, mysql_access(&lab, None));
    let (key, report) = tofu::trust_on_first_use(&mysql, |key| {
        let key = key.map(|k| k.to_string());
        resolved(&lab.mysql_host, mysql_access(&lab, key.as_deref()))
    })
    .await;
    let key = key.to_string();
    assert!(report.server_version.unwrap().starts_with("8.4"));
    let err = mysql.list_databases(&unknown).await.unwrap_err();
    assert_eq!(err.kind, ConnectorErrorKind::HostKeyUnknown);
    let changed = resolved(&lab.mysql_host, mysql_access(&lab, Some(OTHER_KEY)));
    let err = mysql.list_databases(&changed).await.unwrap_err();
    assert_eq!(err.kind, ConnectorErrorKind::HostKeyMismatch, "{err:?}");
    let err = pg
        .test(&resolved(&lab.pg_host, pg_access(&lab, Some(OTHER_KEY))))
        .await
        .unwrap_err();
    assert_eq!(err.kind, ConnectorErrorKind::HostKeyMismatch, "{err:?}");
    let pg_report = AccessTestReport::settle(
        pg.test(&resolved(&lab.pg_host, pg_access(&lab, None)))
            .await,
    )
    .unwrap();
    assert!(!pg_report.authenticated, "{pg_report:?}");
    assert_eq!(pg_report.host_key.map(|k| k.to_string()), Some(key.clone()));
    no_tunnel_left().await;

    // --- The contract battery, through the tunnel.
    let my_conn = resolved(&lab.mysql_host, mysql_access(&lab, Some(&key)));
    let pg_conn = resolved(&lab.pg_host, pg_access(&lab, Some(&key)));
    let sql = contract::dumper(&mysql, &my_conn, "shop").await;
    contract::restorer(&mysql, &my_conn, &sql, "shop_contract").await;
    let sql = contract::dumper(&pg, &pg_conn, "shop").await;
    contract::restorer(&pg, &pg_conn, &sql, "shop_contract").await;
    no_tunnel_left().await;

    // --- Concurrency: four dumps at once, each through its own tunnel.
    let dump = |dumper: &'static (dyn DatabaseDumper + Sync), conn: ResolvedAccess| async move {
        let mut out: Vec<u8> = Vec::new();
        let stats = dumper
            .dump(
                &conn,
                &DbName::new("shop").unwrap(),
                &TableSelection::all(),
                &mut futures::io::Cursor::new(&mut out),
                &TransferContext::detached(CancellationToken::new()),
            )
            .await
            .unwrap();
        (stats.rows, out.len())
    };
    static MYSQL: MySqlConnector = MySqlConnector::new();
    static PG: PostgresConnector = PostgresConnector::new();
    let (a, b, c, d) = tokio::join!(
        tokio::spawn(dump(&MYSQL, my_conn.clone())),
        tokio::spawn(dump(&MYSQL, my_conn.clone())),
        tokio::spawn(dump(&PG, pg_conn.clone())),
        tokio::spawn(dump(&PG, pg_conn.clone())),
    );
    let (a, b, c, d) = (a.unwrap(), b.unwrap(), c.unwrap(), d.unwrap());
    assert_eq!(a, b, "both MySQL dumps saw the same data");
    assert_eq!(a.0, 60_002);
    assert_eq!(c.0, d.0, "both PostgreSQL dumps saw the same data");
    assert_eq!(c.0, 3_240);
    no_tunnel_left().await;
    // Two tunnels at once never share a port, and a closed one stops listening.
    let info = SshTunnelInfo {
        host: "127.0.0.1".into(),
        port: lab.bastion_port,
        user: "jump".into(),
        auth: SftpAuth::Password(SecretString::from(JUMP_PW)),
        expected_host_key: Some(key.clone()),
    };
    let (t1, t2) = tokio::join!(
        ssh_tunnel::open(&info, &lab.pg_host, 5432),
        ssh_tunnel::open(&info, &lab.mysql_host, 3306)
    );
    let (t1, t2) = (t1.unwrap(), t2.unwrap());
    assert_ne!(t1.local_port(), t2.local_port());
    let closed = t1.local_port();
    t1.close().await;
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", closed))
            .await
            .is_err(),
        "closed tunnel still listens"
    );
    drop(t2);
    no_tunnel_left().await;

    // --- A cancelled dump closes its tunnel.
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let ctx = TransferContext::new(cancel, move |t| {
        if t.bytes > 512 * 1024 {
            trigger.cancel();
        }
    });
    let mut sink: Vec<u8> = Vec::new();
    let err = mysql
        .dump(
            &my_conn,
            &DbName::new("shop").unwrap(),
            &TableSelection::all(),
            &mut futures::io::Cursor::new(&mut sink),
            &ctx,
        )
        .await
        .unwrap_err();
    assert!(err.is_cancelled(), "{err:?}");
    no_tunnel_left().await;

    // --- The REAL pipelines: backup and restore of both databases through the tunnel.
    let h = harness(default_registry(), default_restore_registry());
    for (r, s) in [
        ("arka/test/jump", JUMP_PW),
        ("arka/test/mysql", MYSQL_ROOT_PW),
        ("arka/test/pg", PG_PASSWORD),
    ] {
        h.env.secrets.insert(r, s);
    }
    let my_server = h
        .server(
            "mysql-interna",
            &lab.mysql_host,
            vec![mysql_access(&lab, Some(&key))],
        )
        .await;
    let pg_server = h
        .server(
            "pg-interna",
            &lab.pg_host,
            vec![pg_access(&lab, Some(&key))],
        )
        .await;
    let source = |access| Source::Database {
        access,
        database: DbName::new("shop").unwrap(),
        selection: TableSelection::all(),
        container: None,
        file: None,
    };
    let my_version = h
        .backup(
            &h.env
                .seed_source_plan(&my_server, "shop", source(AccessKind::MySql)),
        )
        .await;
    let pg_version = h
        .backup(
            &h.env
                .seed_source_plan(&pg_server, "shop", source(AccessKind::Postgres)),
        )
        .await;
    let item = |server: &arka_domain::inventory::Server,
                version: &arka_domain::catalog::BackupVersion,
                access| RestoreItemInput {
        version_id: version.id().to_string(),
        target: RestoreTargetInput::Database {
            server_id: server.id().to_string(),
            access: Some(access),
            database: "shop_tunnel".into(),
            mode: DbRestoreModeDto::CreateNew,
            confirmed_name: None,
            tables: None,
            file: None,
        },
    };
    let job = h
        .restore(
            vec![
                item(&my_server, &my_version, AccessKindDto::Mysql),
                item(&pg_server, &pg_version, AccessKindDto::Postgres),
            ],
            false,
        )
        .await;
    assert_succeeded(&job);
    assert_eq!(
        mysql_exec(&lab.mysql, "SELECT COUNT(*) FROM shop_tunnel.bulk").await,
        "60000"
    );
    assert_eq!(
        pg_checksums(&lab.pg, "shop_tunnel").await,
        pg_checksums(&lab.pg, "shop").await
    );
    assert!(h.staging_is_empty());
    no_tunnel_left().await;

    // --- Health: through the tunnel when trusted, only TCP to the bastion otherwise.
    let secrets: std::sync::Arc<dyn arka_application::ports::SecretStore> = h.env.secrets.clone();
    let probe = CompositeHealthProbe::standard(&secrets);
    assert_eq!(probe.probe(&pg_server).await.health, ServerHealth::Online);
    let untrusted = h
        .server("pg-sin-huella", &lab.pg_host, vec![pg_access(&lab, None)])
        .await;
    assert_eq!(probe.probe(&untrusted).await.health, ServerHealth::Degraded);
    no_tunnel_left().await;
    drop(lab.bastion);
}
