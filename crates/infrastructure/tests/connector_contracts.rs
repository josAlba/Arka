//! The same contract battery (`tests/contract`) for every connector of every port:
//! local (always), and SFTP, FTP, FTPS, MySQL and PostgreSQL against Docker.
//!
//! `cargo test -p arka-infrastructure --test connector_contracts -- --include-ignored`
//! (PostgreSQL needs `pg_dump`/`psql` on this computer, e.g. `brew install libpq`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod contract;
mod phase2;

use std::time::Duration;

use arka_application::ports::{AccessTestReport, AccessTester, FileSource, ResolvedAccess};
use arka_domain::inventory::{
    Access, FtpSecurity, Host, HostKeyFingerprint, Port, SecretRef, SshAuth, TlsMode, Username,
};
use arka_domain::shared::ServerId;
use arka_infrastructure::connectors::{
    FtpConnector, LocalConnector, MySqlConnector, PostgresConnector, SftpConnector,
};
use phase2::{MYSQL_ROOT_PW, PG_PASSWORD, PG_SEED, exec_ok, exec_until_ok, psql};
use secrecy::SecretString;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

fn resolved(host: &str, access: Access, secrets: Vec<(&str, &str)>) -> ResolvedAccess {
    ResolvedAccess::new(
        ServerId::new(),
        Host::parse(host).unwrap(),
        access,
        Duration::from_secs(30),
        secrets
            .into_iter()
            .map(|(r, s)| (SecretRef::new(r).unwrap(), SecretString::from(s)))
            .collect(),
    )
}

/// The rules of a pinned database certificate (SDD §16): another certificate is refused before
/// logging in (`HostKeyMismatch`); with none pinned, the access test only reports it, even with
/// a wrong password (nothing was sent); and the operations of an access pinned before this
/// version keep connecting as they did.
async fn pinning_rules<T>(
    connector: &T,
    with: &dyn Fn(Option<HostKeyFingerprint>) -> ResolvedAccess,
    wrong_password: &dyn Fn(Option<HostKeyFingerprint>) -> ResolvedAccess,
) where
    T: AccessTester + arka_application::ports::DatabaseDumper,
{
    use arka_application::ports::ConnectorErrorKind;
    let other =
        HostKeyFingerprint::new("SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s").unwrap();
    let err = connector
        .list_databases(&with(Some(other.clone())))
        .await
        .unwrap_err();
    assert_eq!(err.kind, ConnectorErrorKind::HostKeyMismatch, "{err:?}");
    let err = connector.test(&with(Some(other))).await.unwrap_err();
    assert_eq!(err.kind, ConnectorErrorKind::HostKeyMismatch, "{err:?}");
    let report = AccessTestReport::settle(connector.test(&wrong_password(None)).await).unwrap();
    assert!(!report.authenticated, "{report:?}");
    assert!(connector.list_databases(&with(None)).await.is_ok());
}

/// TOFU of a database certificate: the first test stops before logging in and reports it.
async fn pin_first(tester: &dyn AccessTester, conn: &ResolvedAccess) -> HostKeyFingerprint {
    let report = AccessTestReport::settle(tester.test(conn).await).unwrap();
    assert!(!report.authenticated, "{report:?}");
    report.host_key.expect("the certificate is reported")
}

#[tokio::test]
async fn local_follows_the_file_contracts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("site");
    std::fs::create_dir_all(root.join("src/app")).unwrap();
    std::fs::write(root.join("index.php"), "<?php echo 1;").unwrap();
    std::fs::write(root.join("src/app/a.php"), "a").unwrap();
    let conn = resolved("localhost", Access::local(), vec![]);
    let local = LocalConnector::new();
    let root = root.to_str().unwrap().replace('\\', "/");
    contract::file_source(&local, &conn, &root).await;
    let ignored = dir.path().join("ignore-site");
    contract::write_ignore_tree(&ignored);
    contract::ignore_files(&local, &conn, &ignored.to_str().unwrap().replace('\\', "/")).await;
    contract::file_writer(
        &local,
        &conn,
        &format!("{}/out", dir.path().to_str().unwrap().replace('\\', "/")),
    )
    .await;
    contract::tester(&local, &conn).await;
}

// --- FTP / FTPS --------------------------------------------------------------------------

async fn start_ftp(pasv: u16, tls: bool) -> ContainerAsync<GenericImage> {
    let mut image = GenericImage::new("delfer/alpine-ftp-server", "latest")
        .with_mapped_port(pasv + 10, 21.tcp())
        .with_env_var("USERS", "arka|ftp-Arka1|/home/arka|1000")
        .with_env_var("MIN_PORT", pasv.to_string())
        .with_env_var("MAX_PORT", (pasv + 9).to_string())
        .with_startup_timeout(Duration::from_secs(120));
    for p in pasv..pasv + 10 {
        image = image.with_mapped_port(p, p.tcp());
    }
    if tls {
        let (key, cert) = self_signed();
        image = image
            .with_copy_to("/etc/ssl/arka/key.pem", key)
            .with_copy_to("/etc/ssl/arka/cert.pem", cert)
            .with_env_var("TLS_KEY", "/etc/ssl/arka/key.pem")
            .with_env_var("TLS_CERT", "/etc/ssl/arka/cert.pem");
    }
    let container = image.start().await.expect("start vsftpd");
    phase2::wait_banner(pasv + 10, "220").await;
    exec_ok(
        &container,
        &format!(
            "set -e; R=/home/arka/site; mkdir -p $R/src/app; printf '<?php echo 1;' > $R/index.php; \
             printf 'a' > $R/src/app/a.php; {} chown -R 1000:1000 /home/arka",
            contract::ignore_tree_script("/home/arka/ignore-site")
        ),
    )
    .await;
    container
}

pub fn self_signed() -> (Vec<u8>, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("key.pem");
    let cert = dir.path().join("cert.pem");
    let status = std::process::Command::new("openssl")
        .args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "2",
            "-subj",
            "/CN=localhost",
            "-keyout",
        ])
        .arg(&key)
        .arg("-out")
        .arg(&cert)
        .stderr(std::process::Stdio::null())
        .status()
        .expect("openssl must be installed");
    assert!(status.success());
    (std::fs::read(key).unwrap(), std::fs::read(cert).unwrap())
}

fn ftp_access(port: u16, security: FtpSecurity, certificate: Option<HostKeyFingerprint>) -> Access {
    Access::Ftp {
        port: Port::new(port).unwrap(),
        user: Username::new("arka").unwrap(),
        secret: SecretRef::new("arka/test/ftp").unwrap(),
        security,
        certificate,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (delfer/alpine-ftp-server) and openssl"]
async fn ftp_and_ftps_follow_the_file_contracts() {
    let plain = start_ftp(21200, false).await;
    let tls = start_ftp(21230, true).await;
    let secrets = vec![("arka/test/ftp", "ftp-Arka1")];
    let ftp = FtpConnector::new();

    let conn = resolved(
        "127.0.0.1",
        ftp_access(21210, FtpSecurity::Plain, None),
        secrets.clone(),
    );
    contract::tester(&ftp, &conn).await;
    contract::file_source(&ftp, &conn, "/home/arka/site").await;
    contract::ignore_files(&ftp, &conn, "/home/arka/ignore-site").await;
    contract::file_writer(&ftp, &conn, "/home/arka/out").await;

    // FTPS: TOFU of the self-signed certificate, then the same battery.
    let unknown = resolved(
        "127.0.0.1",
        ftp_access(21240, FtpSecurity::ExplicitTls, None),
        secrets.clone(),
    );
    // TOFU: refused before `USER`/`PASS`, and reported to be confirmed.
    let report = AccessTestReport::settle(ftp.test(&unknown).await).unwrap();
    assert!(!report.authenticated);
    let cert = report
        .host_key
        .expect("a self-signed certificate is reported");
    let err = ftp
        .open(&unknown, "/home/arka/site/index.php")
        .await
        .err()
        .unwrap();
    assert_eq!(
        err.kind,
        arka_application::ports::ConnectorErrorKind::HostKeyUnknown,
        "{err:?}"
    );
    let conn = resolved(
        "127.0.0.1",
        ftp_access(21240, FtpSecurity::ExplicitTls, Some(cert)),
        secrets.clone(),
    );
    contract::tester(&ftp, &conn).await;
    contract::file_source(&ftp, &conn, "/home/arka/site").await;
    contract::file_writer(&ftp, &conn, "/home/arka/out").await;
    let changed = resolved(
        "127.0.0.1",
        ftp_access(
            21240,
            FtpSecurity::ExplicitTls,
            Some(
                HostKeyFingerprint::new("SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s")
                    .unwrap(),
            ),
        ),
        secrets,
    );
    let err = ftp
        .open(&changed, "/home/arka/site/index.php")
        .await
        .err()
        .unwrap();
    assert_eq!(
        err.kind,
        arka_application::ports::ConnectorErrorKind::HostKeyMismatch,
        "{err:?}"
    );
    drop((plain, tls));
}

// --- SFTP --------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (atmoz/sftp)"]
async fn sftp_follows_the_file_contracts() {
    let container = GenericImage::new("atmoz/sftp", "latest")
        .with_exposed_port(22.tcp())
        .with_wait_for(WaitFor::message_on_stderr("Server listening on"))
        .with_cmd(["foo:pass-Arka1:1001:100:upload"])
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .unwrap();
    let port = container.get_host_port_ipv4(22).await.unwrap();
    exec_ok(
        &container,
        &format!(
            "set -e; R=/home/foo/upload/site; mkdir -p $R/src/app; printf '<?php echo 1;' > $R/index.php; \
             printf 'a' > $R/src/app/a.php; {} chown -R 1001:100 /home/foo/upload",
            contract::ignore_tree_script("/home/foo/upload/ignore-site")
        ),
    )
    .await;
    let access = |host_key| Access::Sftp {
        port: Port::new(port).unwrap(),
        user: Username::new("foo").unwrap(),
        auth: SshAuth::Password(SecretRef::new("arka/test/sftp").unwrap()),
        host_key,
        jump: None,
    };
    let secrets = vec![("arka/test/sftp", "pass-Arka1")];
    let sftp = SftpConnector::new();
    // TOFU: the first test stops before authenticating and reports the key.
    let first = AccessTestReport::settle(
        sftp.test(&resolved("127.0.0.1", access(None), secrets.clone()))
            .await,
    )
    .unwrap();
    assert!(!first.authenticated);
    let key = first.host_key;
    let conn = resolved("127.0.0.1", access(key), secrets);
    contract::tester(&sftp, &conn).await;
    contract::file_source(&sftp, &conn, "/upload/site").await;
    contract::ignore_files(&sftp, &conn, "/upload/ignore-site").await;
    contract::file_writer(&sftp, &conn, "/upload/out").await;
}

// --- Databases ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (postgres:16) and pg_dump/psql"]
async fn postgres_follows_the_database_contracts() {
    // TLS with the image's self-signed certificate: pinned on first use (SDD §16).
    let container = GenericImage::new("postgres", "16")
        .with_exposed_port(5432.tcp())
        .with_wait_for(WaitFor::Nothing)
        .with_env_var("POSTGRES_PASSWORD", PG_PASSWORD)
        .with_cmd([
            "postgres",
            "-c",
            "ssl=on",
            "-c",
            "ssl_cert_file=/etc/ssl/certs/ssl-cert-snakeoil.pem",
            "-c",
            "ssl_key_file=/etc/ssl/private/ssl-cert-snakeoil.key",
        ])
        .start()
        .await
        .unwrap();
    let port = container.get_host_port_ipv4(5432).await.unwrap();
    exec_until_ok(
        &container,
        "pg_isready -U postgres -h 127.0.0.1 && psql -U postgres -h 127.0.0.1 -c 'select 1'",
    )
    .await;
    psql(&container, "postgres", "CREATE DATABASE shop").await;
    psql(&container, "shop", PG_SEED).await;
    let access = |certificate| Access::Postgres {
        port: Port::new(port).unwrap(),
        user: Username::new("postgres").unwrap(),
        secret: SecretRef::new("arka/test/pg").unwrap(),
        tls: TlsMode::Preferred,
        tunnel: None,
        certificate,
    };
    let pg = PostgresConnector::new();
    let cert = pin_first(
        &pg,
        &resolved(
            "127.0.0.1",
            access(None),
            vec![("arka/test/pg", PG_PASSWORD)],
        ),
    )
    .await;
    let conn = resolved(
        "127.0.0.1",
        access(Some(cert)),
        vec![("arka/test/pg", PG_PASSWORD)],
    );
    contract::tester(&pg, &conn).await;
    let sql = contract::dumper(&pg, &conn, "shop").await;
    contract::restorer(&pg, &conn, &sql, "shop_copy").await;
    pinning_rules(
        &pg,
        &|c| resolved("127.0.0.1", access(c), vec![("arka/test/pg", PG_PASSWORD)]),
        &|c| resolved("127.0.0.1", access(c), vec![("arka/test/pg", "nope")]),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (mysql:8.4)"]
async fn mysql_follows_the_database_contracts() {
    let container = GenericImage::new("mysql", "8.4")
        .with_exposed_port(3306.tcp())
        .with_wait_for(WaitFor::Nothing)
        .with_env_var("MYSQL_ROOT_PASSWORD", MYSQL_ROOT_PW)
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .unwrap();
    let port = container.get_host_port_ipv4(3306).await.unwrap();
    exec_until_ok(
        &container,
        &format!("mysql -h127.0.0.1 -uroot -p'{MYSQL_ROOT_PW}' -e 'select 1'"),
    )
    .await;
    phase2::mysql_exec(
        &container,
        "CREATE DATABASE shop; CREATE TABLE shop.customers (id INT PRIMARY KEY, name VARCHAR(50)); \
         INSERT INTO shop.customers VALUES (1, 'Ana'), (2, 'Luis');",
    )
    .await;
    let access = |certificate| Access::MySql {
        port: Port::new(port).unwrap(),
        user: Username::new("root").unwrap(),
        secret: SecretRef::new("arka/test/mysql").unwrap(),
        tls: TlsMode::Preferred,
        tunnel: None,
        certificate,
    };
    let mysql = MySqlConnector::new();
    // MySQL 8.4 generates a self-signed certificate: pinned on first use, then every
    // operation (dump, restore) goes through the pinning proxy.
    let cert = pin_first(
        &mysql,
        &resolved(
            "127.0.0.1",
            access(None),
            vec![("arka/test/mysql", MYSQL_ROOT_PW)],
        ),
    )
    .await;
    let conn = resolved(
        "127.0.0.1",
        access(Some(cert)),
        vec![("arka/test/mysql", MYSQL_ROOT_PW)],
    );
    contract::tester(&mysql, &conn).await;
    let sql = contract::dumper(&mysql, &conn, "shop").await;
    contract::restorer(&mysql, &conn, &sql, "shop_copy").await;
    pinning_rules(
        &mysql,
        &|c| {
            resolved(
                "127.0.0.1",
                access(c),
                vec![("arka/test/mysql", MYSQL_ROOT_PW)],
            )
        },
        &|c| resolved("127.0.0.1", access(c), vec![("arka/test/mysql", "nope")]),
    )
    .await;
}
