//! The space probes against real servers (SDD §10.9), with Docker:
//!
//! - SSH that may run commands (`linuxserver/openssh-server`): `df -Pk` through exec and the
//!   `statvfs@openssh.com` extension agree; a missing folder is `NotFound`; and
//!   `CheckSpaceNow` measures the task root and `~` end to end over SQLite.
//! - SFTP without exec (`atmoz/sftp`, `internal-sftp`): `df` is refused (`Unsupported`), the
//!   extension answers, and `CheckSpaceNow` falls back to it even with a stale capability.
//! - FTP (`delfer/alpine-ftp-server`, vsftpd): it does not announce `AVBL`, so the path is
//!   "no disponible" (`ftpNotReported`).
//!
//! `cargo test -p arka-infrastructure --test space_probes -- --include-ignored`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

use arka_time::Timestamp;
use std::sync::Arc;
use std::time::Duration;

use arka_application::bus::CommandBus;
use arka_application::ports::{
    AccessTestReport, AccessTester, ConnectorErrorKind, ResolvedAccess, ServerRepository,
    TransferContext,
};
use arka_application::resolve_access;
use arka_application::source_control::ports::{ExecCapability, ExecCapabilityStore};
use arka_application::space::commands::CheckSpaceNow;
use arka_application::space::dto::{SpaceSubjectDto, SpaceSubjectRefDto};
use arka_application::space::ports::{SpaceMethod, SpaceProbe};
use arka_application::space::{SpaceContext, register_commands};
use arka_application::testing::{FakeServerSlots, FixedClock, InstantSleeper, MemorySecretStore};
use arka_domain::inventory::{
    Access, AccessKind, FtpSecurity, Host, HostKeyFingerprint, Port, SecretRef, Server, ServerName,
    SshAuth, Username,
};
use arka_domain::ops::{SpacePath, SpaceSubject};
use arka_domain::services::NextFireCalculator;
use arka_domain::shared::ServerId;
use arka_infrastructure::connectors::SftpConnector;
use arka_infrastructure::persistence::{Database, Persistence};
use arka_infrastructure::source_control::{SqliteCapabilityStore, default_commands};
use arka_infrastructure::space::{
    DbDataDirProbe, DfSpaceProbe, FtpAvblProbe, SftpStatvfsProbe, SqliteSpaceRepository,
    default_probes,
};
use testcontainers::core::{CmdWaitFor, ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio_util::sync::CancellationToken;

const SSH_USER: &str = "deploy";
const SSH_PASSWORD: &str = "space-Arka1";

async fn exec_ok(container: &ContainerAsync<GenericImage>, script: &str) {
    let res = container
        .exec(ExecCommand::new(["sh", "-c", script]).with_cmd_ready_condition(CmdWaitFor::exit()))
        .await
        .unwrap();
    assert_eq!(res.exit_code().await.unwrap(), Some(0), "{script}");
}

fn ctx() -> TransferContext {
    TransferContext::detached(CancellationToken::new())
}

fn path(p: &str) -> SpacePath {
    SpacePath::new(p).unwrap()
}

async fn resolved(secrets: &MemorySecretStore, access: &Access) -> ResolvedAccess {
    resolve_access(
        secrets,
        ServerId::new(),
        &Host::parse("127.0.0.1").unwrap(),
        access,
        Duration::from_secs(20),
    )
    .await
    .unwrap()
}

fn sftp_access(port: u16, user: &str, secret: &str, key: Option<HostKeyFingerprint>) -> Access {
    Access::Sftp {
        port: Port::new(port).unwrap(),
        user: Username::new(user).unwrap(),
        auth: SshAuth::Password(SecretRef::new(secret).unwrap()),
        host_key: key,
        jump: None,
    }
}

/// The host key of an SFTP server (TOFU, as `TestAccess` does).
async fn trusted_key(
    secrets: &MemorySecretStore,
    port: u16,
    user: &str,
    secret: &str,
) -> HostKeyFingerprint {
    let sftp = SftpConnector::new();
    let mut last = String::new();
    for _ in 0..240 {
        // The first test only presents the key (it never logs in to an unconfirmed one);
        // the server is ready once the trusted key logs in.
        let conn = resolved(secrets, &sftp_access(port, user, secret, None)).await;
        match AccessTestReport::settle(sftp.test(&conn).await) {
            Ok(first) => {
                assert!(!first.authenticated, "{first:?}");
                let key = first.host_key.unwrap();
                let trusted =
                    resolved(secrets, &sftp_access(port, user, secret, Some(key.clone()))).await;
                match sftp.test(&trusted).await {
                    Ok(report) if report.authenticated => return key,
                    Ok(report) => last = format!("{report:?}"),
                    Err(e) => last = e.to_string(),
                }
            }
            Err(e) => last = e.to_string(),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("the SFTP server never accepted the login: {last}");
}

/// The space context over SQLite with the real probes; slots are free.
struct Lab {
    _dir: tempfile::TempDir,
    p: Persistence,
    secrets: Arc<MemorySecretStore>,
    capabilities: Arc<SqliteCapabilityStore>,
    commands: CommandBus,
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
    let capabilities = Arc::new(SqliteCapabilityStore::new(db.clone()));
    let repo = Arc::new(SqliteSpaceRepository::new(db));
    let space = SpaceContext {
        servers: p.servers.clone(),
        plans: p.plans.clone(),
        schematic: p.schematic.clone(),
        settings: p.settings.clone(),
        watches: repo.clone(),
        reader: repo,
        probes: default_probes(default_commands()),
        data_dirs: vec![Arc::new(DbDataDirProbe)],
        capabilities: capabilities.clone(),
        secrets: secrets.clone(),
        destination: Arc::new(arka_application::testing::MemoryStorage::default()),
        slots: Arc::new(FakeServerSlots::default()),
        sleeper: Arc::new(InstantSleeper::default()),
        clock,
        storage: None,
    };
    Lab {
        commands: register_commands(CommandBus::builder(p.scope.clone()), &space).build(),
        _dir: dir,
        p,
        secrets,
        capabilities,
    }
}

impl Lab {
    async fn register(&self, access: Access) -> ServerId {
        let mut server = Server::register(
            ServerId::new(),
            ServerName::new("lab").unwrap(),
            Host::parse("127.0.0.1").unwrap(),
            vec![access],
            vec![],
            Timestamp::now(),
        )
        .unwrap();
        self.p.servers.save(&mut server).await.unwrap();
        server.id()
    }

    async fn can_exec(&self, server: ServerId, can: bool) {
        self.capabilities
            .put(&ExecCapability {
                server,
                access: AccessKind::Sftp,
                can_exec: can,
                git_version: None,
                checked_at: Timestamp::now(),
            })
            .await
            .unwrap();
    }

    async fn check(&self, server: ServerId) -> SpaceSubjectDto {
        self.commands
            .dispatch(CheckSpaceNow {
                subject: SpaceSubjectRefDto::of(SpaceSubject::Server(server)),
            })
            .await
            .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs Docker (linuxserver/openssh-server)"]
async fn ssh_with_exec_measures_with_df_and_the_extension() {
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
    exec_ok(
        &ssh,
        "mkdir -p /config/www && chown -R 1000:1000 /config/www",
    )
    .await;
    let lab = lab().await;
    lab.secrets.insert("arka/lab/sftp", SSH_PASSWORD);
    let key = trusted_key(&lab.secrets, port, SSH_USER, "arka/lab/sftp").await;
    let access = sftp_access(port, SSH_USER, "arka/lab/sftp", Some(key));
    let conn = resolved(&lab.secrets, &access).await;

    let df = DfSpaceProbe::new(default_commands());
    assert_eq!(df.method(), SpaceMethod::Df);
    let statvfs = SftpStatvfsProbe::new(Arc::new(SftpConnector::new()));
    let by_df = df
        .measure(&conn, &path("/config/www"), &ctx())
        .await
        .unwrap();
    let by_ext = statvfs
        .measure(&conn, &path("/config/www"), &ctx())
        .await
        .unwrap();
    let total = by_df.total().unwrap().bytes();
    assert!(total > 0);
    // Same file system, measured a moment apart: the same size, about the same free space.
    assert_eq!(
        by_ext.total().unwrap().bytes() / (1 << 20),
        total / (1 << 20)
    );
    let drift = by_df.free().bytes().abs_diff(by_ext.free().bytes());
    assert!(drift < total / 50, "df {by_df:?} vs statvfs {by_ext:?}");
    let home = df.measure(&conn, &path("~"), &ctx()).await.unwrap();
    assert!(home.free() <= home.total().unwrap());
    let missing = df
        .measure(&conn, &path("/no/such/folder"), &ctx())
        .await
        .unwrap_err();
    assert_eq!(missing.kind, ConnectorErrorKind::NotFound, "{missing:?}");

    // End to end: `CheckSpaceNow` with `df` (the access may run commands).
    let server = lab.register(access).await;
    lab.can_exec(server, true).await;
    let dto = lab.check(server).await;
    let paths: Vec<_> = dto.paths.iter().map(|p| p.path.as_str()).collect();
    assert_eq!(paths, ["~"]);
    assert!(dto.paths[0].free.is_some(), "{dto:?}");
    assert!(dto.paths[0].unavailable.is_none(), "{dto:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs Docker (atmoz/sftp)"]
async fn sftp_without_exec_falls_back_to_the_extension() {
    let sftp = GenericImage::new("atmoz/sftp", "latest")
        .with_exposed_port(22.tcp())
        .with_wait_for(WaitFor::message_on_stderr("Server listening on"))
        .with_cmd(["foo:pass-Arka1:1001:100:upload"])
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .unwrap();
    let port = sftp.get_host_port_ipv4(22).await.unwrap();
    let lab = lab().await;
    lab.secrets.insert("arka/lab/sftp", "pass-Arka1");
    let key = trusted_key(&lab.secrets, port, "foo", "arka/lab/sftp").await;
    let access = sftp_access(port, "foo", "arka/lab/sftp", Some(key));
    let conn = resolved(&lab.secrets, &access).await;

    let refused = DfSpaceProbe::new(default_commands())
        .measure(&conn, &path("/upload"), &ctx())
        .await
        .unwrap_err();
    assert_eq!(refused.kind, ConnectorErrorKind::Unsupported, "{refused:?}");
    let reading = SftpStatvfsProbe::new(Arc::new(SftpConnector::new()))
        .measure(&conn, &path("/upload"), &ctx())
        .await
        .unwrap();
    assert!(reading.total().unwrap().bytes() > 0);

    // A stale capability (`can_exec`) still ends on the extension.
    let server = lab.register(access).await;
    lab.can_exec(server, true).await;
    let dto = lab.check(server).await;
    assert!(dto.paths[0].free.is_some(), "{dto:?}");
    assert!(dto.paths[0].total.is_some(), "{dto:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs Docker (delfer/alpine-ftp-server)"]
async fn ftp_without_avbl_is_not_available() {
    let pasv = 31_560;
    let mut image = GenericImage::new("delfer/alpine-ftp-server", "latest")
        .with_mapped_port(pasv + 10, 21.tcp())
        .with_env_var("USERS", "arka|ftp-Arka1|/home/arka|1000")
        .with_env_var("MIN_PORT", pasv.to_string())
        .with_env_var("MAX_PORT", (pasv + 9).to_string())
        .with_startup_timeout(Duration::from_secs(120));
    for p in pasv..pasv + 10 {
        image = image.with_mapped_port(p, p.tcp());
    }
    let _ftp = image.start().await.expect("start vsftpd");
    let lab = lab().await;
    lab.secrets.insert("arka/lab/ftp", "ftp-Arka1");
    let access = Access::Ftp {
        port: Port::new(pasv + 10).unwrap(),
        user: Username::new("arka").unwrap(),
        secret: SecretRef::new("arka/lab/ftp").unwrap(),
        security: FtpSecurity::Plain,
        certificate: None,
    };
    let conn = resolved(&lab.secrets, &access).await;
    let probe = FtpAvblProbe::new(Arc::new(
        arka_infrastructure::connectors::FtpConnector::new(),
    ));
    let mut answer = None;
    for _ in 0..60 {
        match probe.measure(&conn, &path("~"), &ctx()).await {
            Err(e) if e.kind == ConnectorErrorKind::Unsupported => {
                answer = Some(e);
                break;
            }
            Err(e) if e.is_transient() => tokio::time::sleep(Duration::from_millis(500)).await,
            other => panic!("vsftpd announced AVBL? {other:?}"),
        }
    }
    assert!(answer.is_some(), "vsftpd never answered");
    let server = lab.register(access).await;
    let dto = lab.check(server).await;
    let reason = dto.paths[0].unavailable.as_ref().unwrap();
    assert_eq!(reason.code, "ftpNotReported");
    assert!(dto.paths[0].free.is_none());
}
