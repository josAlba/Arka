//! End-to-end restores (SDD §10.7) with the REAL pipelines and adapters (MySQL restorer,
//! SFTP and local writers, zip reader, executor and its server slots) against Docker, with
//! the in-memory repositories of `arka-application`:
//!
//! - Databases (MySQL 8.4 and MariaDB 11): backup → `CreateNew` and `ReplaceExisting` with
//!   identical `CHECKSUM TABLE`, routines, triggers, events and views; `Only(tables)`; a
//!   `CreateNew` that fails drops the database it created; a cancellation while restoring
//!   leaves nothing behind.
//! - Files to a local folder and over SFTP (`atmoz/sftp`) with the three conflict policies,
//!   keeping dates and permissions.
//! - Database + files in one job with a safety backup, then "Deshacer" (restoring the safety
//!   versions) brings back the state before the restore.
//! - Concurrency on the multi-threaded runtime: restores of two servers run in parallel; a
//!   restore and a backup of the same server wait for each other (server slot).
//!
//! Requires Docker: `cargo test -p arka-infrastructure -- --include-ignored`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

mod tofu;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_application::bus::CommandBus;
use arka_application::commands::{
    CancelRestore, RestoreItemInput, RestoreTargetInput, RunPlanNow, StartRestore, register_all,
    register_restore,
};
use arka_application::dto::{AccessKindDto, ConflictPolicyDto, DbRestoreModeDto};
use arka_application::execution::{
    BackoffPolicy, BackupPipeline, MemoryProgressRegistry, PipelineDeps, RestoreContext,
    RestoreDeps, RestorePipeline, RestoreProgress,
};
use arka_application::ports::{ResolvedAccess, ServerRepository};
use arka_application::testing::TestEnv;
use arka_domain::catalog::BackupVersion;
use arka_domain::execution::{BackupRun, RunState};
use arka_domain::inventory::{
    Access, Host, HostKeyFingerprint, Port, SecretRef, Server, ServerName, SshAuth, TlsMode,
    Username,
};
use arka_domain::restore::{ItemState, RestoreJob, RestorePhase, RestoreState};
use arka_domain::shared::{RestoreId, RunId, ServerId};
use arka_domain::tasks::BackupPlan;
use arka_infrastructure::compression::ZipArchiver;
use arka_infrastructure::connectors::{
    SftpConnector, ZipArchiveReader, default_registry, default_restore_registry,
};
use arka_infrastructure::execution::{ExecutorDeps, ExecutorLimits, TokioRunExecutor};
use arka_infrastructure::repository::{LocalStaging, LocalStorage, StoreConfig, VolumeDestination};
use arka_infrastructure::system::{HostPowerGuard, TokioSleeper};
use mysql_async::prelude::Queryable;
use secrecy::SecretString;
use testcontainers::core::{CmdWaitFor, ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

// --- Harness -------------------------------------------------------------------------------

struct Harness {
    env: TestEnv,
    dir: tempfile::TempDir,
    staging: PathBuf,
    bus: Arc<CommandBus>,
    executor: TokioRunExecutor,
}

fn harness() -> Harness {
    let env = TestEnv::new();
    let dir = tempfile::tempdir().unwrap();
    let staging = dir.path().join("staging");
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(dir.path().join("ArkaBackups")).with_staging(&staging),
    ));
    let local_staging = Arc::new(LocalStaging::new(storage.clone()));
    let destination = Arc::new(VolumeDestination::new(storage));
    let registry = Arc::new(default_registry());
    let archiver = Arc::new(ZipArchiver::new());
    let executor = TokioRunExecutor::new(
        ExecutorDeps {
            runs: env.runs.clone(),
            staging: local_staging.clone(),
            destination: destination.clone(),
            clock: env.clock.clone(),
        },
        ExecutorLimits::default(),
    );
    executor
        .bind(Arc::new(
            BackupPipeline::new(PipelineDeps {
                runs: env.runs.clone(),
                versions: env.versions.clone(),
                outbox: env.outbox.clone(),
                secrets: env.secrets.clone(),
                connectors: registry.clone(),
                archiver: archiver.clone(),
                staging: local_staging.clone(),
                destination: destination.clone(),
                clock: env.clock.clone(),
                sleeper: Arc::new(TokioSleeper),
                calendar: env.ctx.calendar.clone(),
                progress: Arc::new(MemoryProgressRegistry::new(env.clock.clone())),
                power: Arc::new(HostPowerGuard::new()),
                backoff: BackoffPolicy::default(),
            })
            .with_index(
                Arc::new(arka_infrastructure::version_index::SqliteIndexWriter::new()),
                arka_application::ports::IndexHost {
                    name: "test".into(),
                    os: std::env::consts::OS.into(),
                    ..arka_application::ports::IndexHost::default()
                },
            ),
        ))
        .unwrap();
    let mut ctx = env.ctx.clone();
    ctx.executor = Arc::new(executor.clone());
    ctx.connectors = registry;
    ctx.staging = local_staging.clone();
    ctx.destination = destination.clone();
    let restore_ctx = RestoreContext {
        space: None,
        executor: Arc::new(executor.clone()),
        registry: Arc::new(default_restore_registry()),
        archives: Arc::new(ZipArchiveReader::new()),
        reader: env.restore.reader.clone(),
        index: Arc::new(arka_infrastructure::version_index::SqliteIndexReader::new(
            destination.clone(),
        )),
    };
    let bus = Arc::new(
        register_restore(
            register_all(CommandBus::builder_without_transactions(), &ctx),
            &ctx,
            &restore_ctx,
        )
        .build(),
    );
    executor
        .bind_restore(Arc::new(RestorePipeline::new(RestoreDeps {
            space: None,
            restores: env.restores.clone(),
            versions: env.versions.clone(),
            servers: env.servers.clone(),
            runs: env.runs.clone(),
            secrets: env.secrets.clone(),
            registry: restore_ctx.registry.clone(),
            archives: restore_ctx.archives.clone(),
            archiver,
            destination,
            staging: local_staging,
            clock: env.clock.clone(),
            sleeper: Arc::new(TokioSleeper),
            slots: Arc::new(executor.clone()),
            launcher: bus.clone(),
            run_executor: Arc::new(executor.clone()),
            progress: Arc::new(RestoreProgress::new(env.clock.clone())),
            power: Arc::new(HostPowerGuard::new()),
            reader: None,
        })))
        .unwrap();
    Harness {
        env,
        dir,
        staging,
        bus,
        executor,
    }
}

const DEADLINE: Duration = Duration::from_secs(300);

impl Harness {
    async fn server(&self, name: &str, accesses: Vec<Access>) -> Server {
        let mut server = Server::register(
            ServerId::new(),
            ServerName::new(name).unwrap(),
            Host::parse("127.0.0.1").unwrap(),
            accesses,
            vec![],
            self.env.clock.now(),
        )
        .unwrap();
        server.pull_events();
        self.env.servers.save(&mut server).await.unwrap();
        server
    }

    async fn wait_run(&self, id: RunId) -> BackupRun {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let run = self.env.run(id);
            if run.state().is_terminal() {
                return run;
            }
            assert!(
                Instant::now() < deadline,
                "run {id} stuck in {:?}",
                run.state()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn backup(&self, plan: &BackupPlan) -> BackupVersion {
        let id = self
            .bus
            .dispatch(RunPlanNow::manual(plan.id()))
            .await
            .unwrap();
        let run = self.wait_run(id).await;
        assert_eq!(run.state(), RunState::Succeeded, "{:?}", run.error());
        self.env.version(run.produced_version().unwrap())
    }

    async fn start(&self, items: Vec<RestoreItemInput>, safety: bool) -> RestoreId {
        self.bus
            .dispatch(StartRestore {
                items,
                point_in_time: None,
                safety_backup: safety,
            })
            .await
            .unwrap()
    }

    async fn wait(&self, id: RestoreId) -> RestoreJob {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let job = self.env.restore_job(id);
            if job.state().is_terminal() {
                while self.executor.active_restores().contains(&id) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                return job;
            }
            assert!(Instant::now() < deadline, "restore {id} stuck");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn restore(&self, items: Vec<RestoreItemInput>, safety: bool) -> RestoreJob {
        let id = self.start(items, safety).await;
        self.wait(id).await
    }

    fn staging_is_empty(&self) -> bool {
        std::fs::read_dir(&self.staging).map_or(true, |mut d| d.next().is_none())
    }
}

fn assert_succeeded(job: &RestoreJob) {
    assert_eq!(
        job.state(),
        RestoreState::Succeeded,
        "{:?}",
        job.items()
            .iter()
            .map(|i| (i.state(), i.error()))
            .collect::<Vec<_>>()
    );
}

fn db_item(
    server: &Server,
    version: &BackupVersion,
    db: &str,
    replace: bool,
    tables: Option<Vec<&str>>,
) -> RestoreItemInput {
    RestoreItemInput {
        version_id: version.id().to_string(),
        target: RestoreTargetInput::Database {
            server_id: server.id().to_string(),
            access: None,
            database: db.into(),
            mode: if replace {
                DbRestoreModeDto::ReplaceExisting
            } else {
                DbRestoreModeDto::CreateNew
            },
            confirmed_name: replace.then(|| db.to_owned()),
            tables: tables.map(|t| t.into_iter().map(str::to_owned).collect()),
            file: None,
        },
    }
}

fn files_item(
    server: &Server,
    version: &BackupVersion,
    root: &str,
    conflict: ConflictPolicyDto,
) -> RestoreItemInput {
    RestoreItemInput {
        version_id: version.id().to_string(),
        target: RestoreTargetInput::ServerFiles {
            server_id: server.id().to_string(),
            access: AccessKindDto::Sftp,
            root: root.into(),
            conflict,
            subset: vec![],
        },
    }
}

async fn exec_ok(container: &ContainerAsync<GenericImage>, script: &str) -> String {
    let mut res = container
        .exec(ExecCommand::new(["sh", "-c", script]).with_cmd_ready_condition(CmdWaitFor::exit()))
        .await
        .unwrap();
    let stdout = String::from_utf8_lossy(&res.stdout_to_vec().await.unwrap()).into_owned();
    let stderr = String::from_utf8_lossy(&res.stderr_to_vec().await.unwrap()).into_owned();
    assert_eq!(
        res.exit_code().await.unwrap(),
        Some(0),
        "{script}\n{stdout}\n{stderr}"
    );
    stdout
}

// --- MySQL / MariaDB -----------------------------------------------------------------------

const ROOT_PW: &str = "rootpw-Arka1";
const LIMITED_PW: &str = "limited-Arka1";

#[derive(Clone, Copy, Debug)]
enum Flavor {
    MySql84,
    MariaDb11,
}

async fn start_db(flavor: Flavor) -> (ContainerAsync<GenericImage>, u16) {
    let (name, tag, env) = match flavor {
        Flavor::MySql84 => ("mysql", "8.4", "MYSQL_ROOT_PASSWORD"),
        Flavor::MariaDb11 => ("mariadb", "11", "MARIADB_ROOT_PASSWORD"),
    };
    let container = GenericImage::new(name, tag)
        .with_exposed_port(3306.tcp())
        .with_wait_for(WaitFor::Nothing)
        .with_env_var(env, ROOT_PW)
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .expect("start database");
    let port = container.get_host_port_ipv4(3306).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        match mysql_async::Conn::new(admin(port)).await {
            Ok(c) => {
                let _ = c.disconnect().await;
                break;
            }
            Err(e) => {
                assert!(
                    Instant::now() < deadline,
                    "{flavor:?} never became ready: {e}"
                );
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
    (container, port)
}

fn admin(port: u16) -> mysql_async::OptsBuilder {
    mysql_async::OptsBuilder::default()
        .ip_or_hostname("127.0.0.1")
        .tcp_port(port)
        .user(Some("root"))
        .pass(Some(ROOT_PW))
        .prefer_socket(false)
}

async fn sql(port: u16, statements: &[&str]) {
    let mut c = mysql_async::Conn::new(admin(port)).await.unwrap();
    for s in statements {
        c.query_drop(*s)
            .await
            .unwrap_or_else(|e| panic!("{e}\n{s}"));
    }
    c.disconnect().await.unwrap();
}

async fn scalar(port: u16, query: &str) -> u64 {
    let mut c = mysql_async::Conn::new(admin(port)).await.unwrap();
    let v: Option<u64> = c.query_first(query).await.unwrap();
    c.disconnect().await.unwrap();
    v.unwrap_or(0)
}

/// `shop` with a foreign key, JSON, a function used by a view, a trigger, an event and a
/// procedure, plus `bulk` (`rows` rows) to make restores last.
async fn seed_shop(port: u16, rows: u32) {
    sql(
        port,
        &[
            "SET GLOBAL event_scheduler = OFF",
            "CREATE DATABASE shop CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci",
            "CREATE TABLE shop.customers (id INT PRIMARY KEY, name VARCHAR(100), photo BLOB)",
            "CREATE TABLE shop.orders (id INT PRIMARY KEY, customer INT, total DECIMAL(12,2), \
             note TEXT NULL, FOREIGN KEY (customer) REFERENCES shop.customers(id))",
            "CREATE TABLE shop.tags (name VARCHAR(20) PRIMARY KEY, data JSON)",
            "CREATE TABLE shop.bulk (id INT PRIMARY KEY, payload VARCHAR(250))",
            "INSERT INTO shop.customers VALUES (1, 'Ana ñ 🎉', UNHEX('00FF10')), (2, 'Luis; it''s', NULL)",
            "INSERT INTO shop.orders VALUES (10, 1, 12.50, 'a;b -- c'), (11, 2, 7.25, NULL)",
            r#"INSERT INTO shop.tags VALUES ('a', '{"k": [1, 2.5, null]}')"#,
            "USE shop",
            "CREATE FUNCTION f_gross(x DECIMAL(12,2)) RETURNS DECIMAL(12,2) DETERMINISTIC NO SQL RETURN x * 1.21",
            "CREATE VIEW v_gross AS SELECT id, f_gross(total) AS gross FROM orders",
            "CREATE TRIGGER trg_tags_bi BEFORE INSERT ON tags FOR EACH ROW SET NEW.data = IFNULL(NEW.data, JSON_OBJECT())",
            "CREATE PROCEDURE p_count(OUT n INT) BEGIN SELECT COUNT(*) INTO n FROM orders; END",
            "CREATE EVENT ev_tags ON SCHEDULE EVERY 1 DAY DISABLE DO DELETE FROM tags WHERE name = 'zzz'",
        ],
    )
    .await;
    let mut c = mysql_async::Conn::new(admin(port)).await.unwrap();
    for chunk in 0..rows.div_ceil(2000) {
        let values: Vec<String> = (0..2000)
            .map(|i| chunk * 2000 + i)
            .filter(|id| *id < rows)
            .map(|id| format!("({id}, REPEAT('x{id};', 20))"))
            .collect();
        if values.is_empty() {
            break;
        }
        c.query_drop(format!("INSERT INTO shop.bulk VALUES {}", values.join(",")))
            .await
            .unwrap();
    }
    c.disconnect().await.unwrap();
}

const TABLES: [&str; 4] = ["customers", "orders", "tags", "bulk"];

async fn checksums(port: u16, db: &str) -> Vec<(String, Option<u64>)> {
    let mut c = mysql_async::Conn::new(admin(port)).await.unwrap();
    let mut out = Vec::new();
    for t in TABLES {
        let row: Option<(String, Option<u64>)> = c
            .query_first(format!("CHECKSUM TABLE `{db}`.`{t}`"))
            .await
            .unwrap();
        out.push((t.to_owned(), row.and_then(|r| r.1)));
    }
    c.disconnect().await.unwrap();
    out
}

async fn exists(port: u16, db: &str) -> bool {
    scalar(
        port,
        &format!("SELECT COUNT(*) FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = '{db}'"),
    )
    .await
        > 0
}

async fn programmables(port: u16, db: &str) -> (u64, u64, u64, u64) {
    let count = |table: &str, column: &str| {
        format!("SELECT COUNT(*) FROM information_schema.{table} WHERE {column} = '{db}'")
    };
    (
        scalar(port, &count("ROUTINES", "ROUTINE_SCHEMA")).await,
        scalar(port, &count("TRIGGERS", "TRIGGER_SCHEMA")).await,
        scalar(port, &count("EVENTS", "EVENT_SCHEMA")).await,
        scalar(port, &count("VIEWS", "TABLE_SCHEMA")).await,
    )
}

fn mysql_access(port: u16, user: &str, secret: &str) -> Access {
    Access::MySql {
        port: Port::new(port).unwrap(),
        user: Username::new(user).unwrap(),
        secret: SecretRef::new(secret).unwrap(),
        tls: TlsMode::Preferred,
        tunnel: None,
        certificate: None,
    }
}

async fn database_restores(flavor: Flavor) {
    let (_container, port) = start_db(flavor).await;
    seed_shop(port, 60_000).await;
    let h = harness();
    h.env.secrets.insert("arka/test/mysql", ROOT_PW);
    let web = h
        .server(
            "web-01",
            vec![mysql_access(port, "root", "arka/test/mysql")],
        )
        .await;
    let plan = h.env.seed_db_plan(&web, "shop");
    let v1 = h.backup(&plan).await;
    let original = checksums(port, "shop").await;
    assert!(original.iter().all(|(_, c)| c.is_some()));

    // CreateNew: an identical copy with every programmable object.
    let job = h
        .restore(vec![db_item(&web, &v1, "shop_copy", false, None)], true)
        .await;
    assert_succeeded(&job);
    assert!(
        !job.safety_backup().is_on(),
        "a new database replaces nothing"
    );
    assert_eq!(checksums(port, "shop_copy").await, original, "{flavor:?}");
    assert_eq!(
        programmables(port, "shop_copy").await,
        (2, 1, 1, 1),
        "{flavor:?}"
    );
    assert_eq!(
        scalar(port, "SELECT COUNT(*) FROM shop_copy.v_gross").await,
        2
    );
    assert_eq!(
        job.items()[0].outcome().items,
        60_000 + 2 + 2 + 1,
        "rows counted"
    );
    assert_eq!(job.items()[0].warnings(), 0);

    // ReplaceExisting with a safety backup, then "Deshacer" with the safety version.
    sql(
        port,
        &[
            "DELETE FROM shop.bulk WHERE id % 2 = 0",
            "UPDATE shop.customers SET name = 'cambiado'",
            "DROP TRIGGER shop.trg_tags_bi",
        ],
    )
    .await;
    let modified = checksums(port, "shop").await;
    assert_ne!(modified, original);
    let job = h
        .restore(vec![db_item(&web, &v1, "shop", true, None)], true)
        .await;
    assert_succeeded(&job);
    assert_eq!(checksums(port, "shop").await, original, "{flavor:?}");
    assert_eq!(programmables(port, "shop").await, (2, 1, 1, 1));
    let safety = job.safety_backup().versions().to_vec();
    assert_eq!(safety.len(), 1);
    let safety_version = h.env.version(safety[0]);
    assert!(
        safety_version.is_pinned(),
        "the safety version is protected"
    );
    let undo = h
        .restore(
            vec![db_item(&web, &safety_version, "shop", true, None)],
            false,
        )
        .await;
    assert_succeeded(&undo);
    assert_eq!(checksums(port, "shop").await, modified, "{flavor:?}: undo");
    assert_eq!(
        programmables(port, "shop").await.1,
        0,
        "the dropped trigger stays dropped"
    );

    // Only(tables) into a new database.
    let job = h
        .restore(
            vec![db_item(
                &web,
                &v1,
                "shop_part",
                false,
                Some(vec!["customers", "tags"]),
            )],
            false,
        )
        .await;
    assert_succeeded(&job);
    assert_eq!(
        scalar(
            port,
            "SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA = 'shop_part'"
        )
        .await,
        2
    );
    assert_eq!(
        programmables(port, "shop_part").await,
        (0, 1, 0, 0),
        "only the trigger of tags"
    );

    // A CreateNew that fails drops the database Arka created (a user that may create and drop
    // `faildb` but not insert into it).
    sql(
        port,
        &[
            &format!("CREATE USER 'limited'@'%' IDENTIFIED BY '{LIMITED_PW}'"),
            "GRANT CREATE, DROP, ALTER, INDEX, REFERENCES ON faildb.* TO 'limited'@'%'",
        ],
    )
    .await;
    h.env.secrets.insert("arka/test/limited", LIMITED_PW);
    let limited = h
        .server(
            "limited",
            vec![mysql_access(port, "limited", "arka/test/limited")],
        )
        .await;
    let job = h
        .restore(vec![db_item(&limited, &v1, "faildb", false, None)], false)
        .await;
    assert_eq!(job.state(), RestoreState::Failed);
    let error = job.items()[0].error().unwrap();
    assert_eq!(error.code().as_str(), "PermissionDenied", "{error}");
    assert!(
        !exists(port, "faildb").await,
        "{flavor:?}: the created database is dropped"
    );

    // Cancelled while restoring: the database it created is dropped, nothing is staged.
    let id = h
        .start(vec![db_item(&web, &v1, "shop_cancel", false, None)], false)
        .await;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let job = h.env.restore_job(id);
        if job.items()[0].current_phase() == Some(RestorePhase::Restoring) {
            break;
        }
        assert!(
            !job.state().is_terminal(),
            "finished before it could be cancelled"
        );
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    h.bus
        .dispatch(CancelRestore {
            restore_id: id.to_string(),
        })
        .await
        .unwrap();
    let job = h.wait(id).await;
    assert_eq!(job.state(), RestoreState::Cancelled, "{flavor:?}");
    assert_eq!(job.items()[0].state(), &ItemState::Cancelled);
    assert!(
        !exists(port, "shop_cancel").await,
        "{flavor:?}: cancelled database dropped"
    );
    assert!(h.staging_is_empty());
    assert!(
        exists(port, "shop").await && exists(port, "shop_copy").await,
        "others untouched"
    );
    assert!(h.executor.shutdown(Duration::from_secs(10)).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (mysql:8.4)"]
async fn mysql_84_database_restores() {
    database_restores(Flavor::MySql84).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (mariadb:11)"]
async fn mariadb_11_database_restores() {
    database_restores(Flavor::MariaDb11).await;
}

// --- SFTP ----------------------------------------------------------------------------------

const SFTP_USER: &str = "foo";
const SFTP_PASSWORD: &str = "pass-Arka1";
const HOME: &str = "/home/foo";

async fn start_sftp() -> (ContainerAsync<GenericImage>, u16) {
    let container = GenericImage::new("atmoz/sftp", "latest")
        .with_exposed_port(22.tcp())
        .with_wait_for(WaitFor::message_on_stderr("Server listening on"))
        .with_cmd([format!("{SFTP_USER}:{SFTP_PASSWORD}:1001:100:upload")])
        .with_startup_timeout(Duration::from_secs(120))
        .start()
        .await
        .expect("start atmoz/sftp");
    let port = container.get_host_port_ipv4(22).await.unwrap();
    exec_ok(
        &container,
        &format!(
            "set -e; R={HOME}/upload/site; mkdir -p $R/src/app $R/empty; \
             printf '<?php echo 1;' > $R/index.php; printf 'a' > $R/src/app/a.php; \
             printf 'h\\303\\251llo' > \"$R/üñí.txt\"; printf 'pdf' > $R/informe.pdf; \
             dd if=/dev/urandom of=$R/big.bin bs=1024 count=1024 2>/dev/null; \
             chmod 640 $R/src/app/a.php; touch -d '2024-02-29 12:00:00' $R/index.php; \
             chown -R 1001:100 {HOME}/upload"
        ),
    )
    .await;
    (container, port)
}

/// An SFTP access whose host key is already trusted.
async fn sftp_access(port: u16) -> Access {
    let secret = SecretRef::new("arka/test/sftp").unwrap();
    let access = |host_key: Option<HostKeyFingerprint>| Access::Sftp {
        port: Port::new(port).unwrap(),
        user: Username::new(SFTP_USER).unwrap(),
        auth: SshAuth::Password(secret.clone()),
        host_key,
        jump: None,
    };
    let conn = |key| {
        ResolvedAccess::new(
            ServerId::new(),
            Host::parse("127.0.0.1").unwrap(),
            access(key),
            Duration::from_secs(20),
            vec![(secret.clone(), SecretString::from(SFTP_PASSWORD))],
        )
    };
    let (key, _) = tofu::trust_on_first_use(&SftpConnector::new(), conn).await;
    access(Some(key))
}

async fn remote(container: &ContainerAsync<GenericImage>, path: &str) -> String {
    exec_ok(container, &format!("cat \"{HOME}{path}\"")).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (atmoz/sftp)"]
async fn files_restores_to_a_local_folder_and_over_sftp() {
    let (container, port) = start_sftp().await;
    let h = harness();
    h.env.secrets.insert("arka/test/sftp", SFTP_PASSWORD);
    let web = h.server("web-01", vec![sftp_access(port).await]).await;
    let plan = h.env.seed_files_plan(&web, "/upload/site");
    let v = h.backup(&plan).await;

    // A local folder with KeepBoth: the existing file stays, the restored one is renamed.
    let out = h.dir.path().join("restaurado");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("index.php"), "local").unwrap();
    let job = h
        .restore(
            vec![RestoreItemInput {
                version_id: v.id().to_string(),
                target: RestoreTargetInput::LocalFolder {
                    path: out.to_str().unwrap().into(),
                    conflict: ConflictPolicyDto::KeepBoth,
                    subset: vec![],
                },
            }],
            true,
        )
        .await;
    assert_succeeded(&job);
    assert_eq!(
        std::fs::read_to_string(out.join("index.php")).unwrap(),
        "local"
    );
    assert_eq!(
        std::fs::read_to_string(out.join("index (restaurado 2026-11-26).php")).unwrap(),
        "<?php echo 1;"
    );
    assert_eq!(
        std::fs::read_to_string(out.join("src/app/a.php")).unwrap(),
        "a"
    );
    assert_eq!(
        std::fs::read(out.join("üñí.txt")).unwrap(),
        "héllo".as_bytes()
    );
    assert_eq!(
        std::fs::metadata(out.join("big.bin")).unwrap().len(),
        1024 * 1024
    );
    let mtime = std::fs::metadata(out.join("index (restaurado 2026-11-26).php"))
        .unwrap()
        .modified()
        .unwrap();
    let expected = std::time::UNIX_EPOCH + Duration::from_secs(1_709_208_000); // 2024-02-29T12:00Z
    assert_eq!(mtime, expected, "the date of the file is kept");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(out.join("src/app/a.php"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o640, "permissions are kept");
    }

    // Over SFTP, to another path: Skip keeps the existing file.
    exec_ok(
        &container,
        &format!(
            "mkdir -p {HOME}/upload/restored && printf 'remote' > {HOME}/upload/restored/index.php \
             && chown -R 1001:100 {HOME}/upload/restored"
        ),
    )
    .await;
    let job = h
        .restore(
            vec![files_item(
                &web,
                &v,
                "/upload/restored",
                ConflictPolicyDto::Skip,
            )],
            true,
        )
        .await;
    assert_succeeded(&job);
    assert!(!job.safety_backup().is_on(), "Skip overwrites nothing");
    assert_eq!(job.items()[0].outcome().skipped, 1);
    assert_eq!(
        remote(&container, "/upload/restored/index.php").await,
        "remote"
    );
    assert_eq!(
        remote(&container, "/upload/restored/src/app/a.php").await,
        "a"
    );
    let mode = exec_ok(
        &container,
        &format!("stat -c %a {HOME}/upload/restored/src/app/a.php"),
    )
    .await;
    assert_eq!(mode.trim(), "640");
    // KeepBoth over SFTP.
    let job = h
        .restore(
            vec![files_item(
                &web,
                &v,
                "/upload/restored",
                ConflictPolicyDto::KeepBoth,
            )],
            false,
        )
        .await;
    assert_succeeded(&job);
    assert_eq!(
        remote(&container, "/upload/restored/index.php").await,
        "remote"
    );
    assert_eq!(
        remote(
            &container,
            "/upload/restored/index (restaurado 2026-11-26).php"
        )
        .await,
        "<?php echo 1;"
    );
    // Overwrite replaces it, with its original date.
    let job = h
        .restore(
            vec![files_item(
                &web,
                &v,
                "/upload/restored",
                ConflictPolicyDto::Overwrite,
            )],
            false,
        )
        .await;
    assert_succeeded(&job);
    assert_eq!(
        remote(&container, "/upload/restored/index.php").await,
        "<?php echo 1;"
    );
    let mtime = exec_ok(
        &container,
        &format!("stat -c %Y {HOME}/upload/restored/index.php"),
    )
    .await;
    assert_eq!(mtime.trim(), "1709208000");
    // No temporary file anywhere.
    let partials = exec_ok(&container, &format!("find {HOME}/upload -name '*.partial'")).await;
    assert!(partials.trim().is_empty(), "{partials}");
    assert!(h.staging_is_empty());
    assert!(h.executor.shutdown(Duration::from_secs(10)).await);
}

// --- Database + files at once ------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (mysql:8.4, atmoz/sftp)"]
async fn database_and_files_at_once_with_a_safety_backup_and_undo() {
    let ((_db, db_port), (sftp, sftp_port)) = tokio::join!(start_db(Flavor::MySql84), start_sftp());
    seed_shop(db_port, 2_000).await;
    let h = harness();
    h.env.secrets.insert("arka/test/mysql", ROOT_PW);
    h.env.secrets.insert("arka/test/sftp", SFTP_PASSWORD);
    let web = h
        .server(
            "web-01",
            vec![
                mysql_access(db_port, "root", "arka/test/mysql"),
                sftp_access(sftp_port).await,
            ],
        )
        .await;
    let db_plan = h.env.seed_db_plan(&web, "shop");
    let files_plan = h.env.seed_files_plan(&web, "/upload/site");
    let (db_v, files_v) = (h.backup(&db_plan).await, h.backup(&files_plan).await);
    let original = checksums(db_port, "shop").await;

    // Something goes wrong on the server.
    sql(
        db_port,
        &["DELETE FROM shop.bulk", "UPDATE shop.orders SET total = 0"],
    )
    .await;
    exec_ok(
        &sftp,
        &format!(
            "printf 'roto' > {HOME}/upload/site/index.php && rm {HOME}/upload/site/src/app/a.php"
        ),
    )
    .await;
    let broken = checksums(db_port, "shop").await;

    // Restore both at once (the database first), after a backup of the current state.
    let job = h
        .restore(
            vec![
                files_item(&web, &files_v, "/upload/site", ConflictPolicyDto::Overwrite),
                db_item(&web, &db_v, "shop", true, None),
            ],
            true,
        )
        .await;
    assert_succeeded(&job);
    assert_eq!(job.items().len(), 2);
    assert_eq!(checksums(db_port, "shop").await, original);
    assert_eq!(
        remote(&sftp, "/upload/site/index.php").await,
        "<?php echo 1;"
    );
    assert_eq!(remote(&sftp, "/upload/site/src/app/a.php").await, "a");
    let db_item_state = job
        .items()
        .iter()
        .find(|i| i.version() == db_v.id())
        .unwrap();
    let files_item_state = job
        .items()
        .iter()
        .find(|i| i.version() == files_v.id())
        .unwrap();
    let ended = |i: &arka_domain::restore::RestoreItem| {
        i.phases()
            .iter()
            .filter_map(|p| p.finished_at())
            .max()
            .unwrap()
    };
    let started = |i: &arka_domain::restore::RestoreItem| {
        i.phases()
            .iter()
            .find(|p| p.phase() == RestorePhase::Fetching)
            .unwrap()
            .started_at()
    };
    assert!(
        ended(db_item_state) <= started(files_item_state),
        "database before files"
    );
    let safety: Vec<BackupVersion> = job
        .safety_backup()
        .versions()
        .iter()
        .map(|v| h.env.version(*v))
        .collect();
    assert_eq!(safety.len(), 2);
    assert!(safety.iter().all(BackupVersion::is_pinned));

    // "Deshacer": restoring the safety versions brings back the state before the restore.
    let undo_items = safety
        .iter()
        .map(|v| {
            if v.plan_id() == db_plan.id() {
                db_item(&web, v, "shop", true, None)
            } else {
                files_item(&web, v, "/upload/site", ConflictPolicyDto::Overwrite)
            }
        })
        .collect();
    let undo = h.restore(undo_items, false).await;
    assert_succeeded(&undo);
    assert_eq!(checksums(db_port, "shop").await, broken);
    assert_eq!(remote(&sftp, "/upload/site/index.php").await, "roto");
    assert!(h.staging_is_empty());
    assert!(h.executor.shutdown(Duration::from_secs(10)).await);
}

// --- Concurrency -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (mysql:8.4)"]
async fn restores_of_two_servers_run_in_parallel_and_wait_for_backups_of_the_same_server() {
    let (_container, port) = start_db(Flavor::MySql84).await;
    seed_shop(port, 120_000).await;
    let h = harness();
    h.env.secrets.insert("arka/test/mysql", ROOT_PW);
    // Two servers of the inventory (they happen to be the same container).
    let a = h
        .server("srv-a", vec![mysql_access(port, "root", "arka/test/mysql")])
        .await;
    let b = h
        .server("srv-b", vec![mysql_access(port, "root", "arka/test/mysql")])
        .await;
    let plan_a = h.env.seed_db_plan(&a, "shop");
    let v = h.backup(&plan_a).await;
    let restoring = |id: RestoreId| {
        h.env.restore_job(id).items()[0].current_phase() == Some(RestorePhase::Restoring)
            && h.env.restore_job(id).items()[0].is_running()
    };

    // 1. Two restores of different servers overlap in time.
    let ra = h
        .start(vec![db_item(&a, &v, "par_a", false, None)], false)
        .await;
    let rb = h
        .start(vec![db_item(&b, &v, "par_b", false, None)], false)
        .await;
    let mut overlapped = false;
    let deadline = Instant::now() + DEADLINE;
    while !(h.env.restore_job(ra).state().is_terminal()
        && h.env.restore_job(rb).state().is_terminal())
    {
        overlapped |= restoring(ra) && restoring(rb);
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_succeeded(&h.wait(ra).await);
    assert_succeeded(&h.wait(rb).await);
    assert!(
        overlapped,
        "the restores of two servers run at the same time"
    );

    // 2. A backup of server A holds its slot: a restore to A waits for it.
    let run = h
        .bus
        .dispatch(RunPlanNow::manual(plan_a.id()))
        .await
        .unwrap();
    while h.env.run(run).state() == RunState::Queued {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let r = h
        .start(vec![db_item(&a, &v, "seq_a", false, None)], false)
        .await;
    let mut violated = false;
    while !h.env.run(run).state().is_terminal() {
        violated |= !h.env.restore_job(r).items()[0].phases().is_empty();
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(h.wait_run(run).await.state(), RunState::Succeeded);
    assert_succeeded(&h.wait(r).await);
    assert!(
        !violated,
        "the restore started while a backup of the same server ran"
    );

    // 3. And the other way round: a restore to A holds the slot, the backup stays queued.
    let r = h
        .start(vec![db_item(&a, &v, "seq_b", false, None)], false)
        .await;
    let deadline = Instant::now() + DEADLINE;
    while !restoring(r) {
        assert!(
            !h.env.restore_job(r).state().is_terminal(),
            "finished too fast to observe"
        );
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let run = h
        .bus
        .dispatch(RunPlanNow::manual(plan_a.id()))
        .await
        .unwrap();
    let mut started_early = false;
    while !h.env.restore_job(r).state().is_terminal() {
        started_early |= h.env.run(run).state() != RunState::Queued
            && h.env.restore_job(r).items()[0].is_running();
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_succeeded(&h.wait(r).await);
    assert_eq!(h.wait_run(run).await.state(), RunState::Succeeded);
    assert!(
        !started_early,
        "the backup ran while a restore of the same server wrote"
    );
    assert!(h.staging_is_empty());
    assert!(h.executor.shutdown(Duration::from_secs(10)).await);
}
