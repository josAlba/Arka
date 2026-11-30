//! Restore drills (SDD §10.11) end to end with the REAL adapters against Docker (MySQL 8.4):
//! a real backup (dump, zip, index) → a drill through the SQLite conversion of the data
//! explorer → a drill on a test server (a second server entity on the same MySQL) that
//! restores into `arka_drill_<id>`, counts and drops it, never touching `shop`. Both pass
//! and leave nothing in the staging area.
//!
//! Requires Docker: `cargo test -p arka-infrastructure --test drill_e2e -- --ignored`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_application::bus::CommandBus;
use arka_application::commands::{RunPlanNow, register_all};
use arka_application::drill::pipeline::{DrillDeps, DrillPipeline};
use arka_application::drill::ports::{DrillJob, DrillSettings, DrillStore};
use arka_application::drill::testing::DrillFakes;
use arka_application::execution::{
    BackoffPolicy, BackupPipeline, MemoryProgressRegistry, PipelineDeps,
};
use arka_application::ports::ServerRepository;
use arka_application::testing::TestEnv;
use arka_domain::catalog::BackupVersion;
use arka_domain::drill::{DrillMethod, DrillOutcome, DrillTrigger};
use arka_domain::execution::RunState;
use arka_domain::inventory::{
    Access, Host, Port, SecretRef, Server, ServerName, TlsMode, Username,
};
use arka_domain::shared::{DrillId, ServerId};
use arka_domain::tasks::BackupPlan;
use arka_infrastructure::compression::ZipArchiver;
use arka_infrastructure::connectors::{
    ZipArchiveReader, default_registry, default_restore_registry,
};
use arka_infrastructure::drill::Sha256FileDigester;
use arka_infrastructure::execution::{ExecutorDeps, ExecutorLimits, TokioRunExecutor};
use arka_infrastructure::repository::{LocalStaging, LocalStorage, StoreConfig, VolumeDestination};
use arka_infrastructure::system::{HostPowerGuard, TokioSleeper};
use arka_infrastructure::version_index::{SqliteIndexReader, SqliteIndexWriter};
use mysql_async::prelude::Queryable;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{GenericImage, ImageExt};
use tokio_util::sync::CancellationToken;

const ROOT_PW: &str = "rootpw-Arka1";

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

async fn databases(port: u16) -> Vec<String> {
    let mut c = mysql_async::Conn::new(admin(port)).await.unwrap();
    let out: Vec<String> = c.query("SHOW DATABASES").await.unwrap();
    c.disconnect().await.unwrap();
    out
}

fn mysql_access(port: u16) -> Access {
    Access::MySql {
        port: Port::new(port).unwrap(),
        user: Username::new("root").unwrap(),
        secret: SecretRef::new("arka/test/mysql").unwrap(),
        tls: TlsMode::Preferred,
        tunnel: None,
        certificate: None,
    }
}

async fn server(env: &TestEnv, name: &str, port: u16) -> Server {
    let mut server = Server::register(
        ServerId::new(),
        ServerName::new(name).unwrap(),
        Host::parse("127.0.0.1").unwrap(),
        vec![mysql_access(port)],
        vec![],
        env.clock.now(),
    )
    .unwrap();
    server.pull_events();
    env.servers.save(&mut server).await.unwrap();
    server
}

struct Lab {
    env: TestEnv,
    _dir: tempfile::TempDir,
    staging: PathBuf,
    bus: Arc<CommandBus>,
    executor: TokioRunExecutor,
    destination: Arc<VolumeDestination>,
    local_staging: Arc<LocalStaging>,
}

fn lab() -> Lab {
    let env = TestEnv::new();
    let dir = tempfile::tempdir().unwrap();
    let staging = dir.path().join("staging");
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(dir.path().join("ArkaBackups")).with_staging(&staging),
    ));
    let local_staging = Arc::new(LocalStaging::new(storage.clone()));
    let destination = Arc::new(VolumeDestination::new(storage));
    let registry = Arc::new(default_registry());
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
                archiver: Arc::new(ZipArchiver::new()),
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
                Arc::new(SqliteIndexWriter::new()),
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
    let bus = Arc::new(register_all(CommandBus::builder_without_transactions(), &ctx).build());
    Lab {
        env,
        _dir: dir,
        staging,
        bus,
        executor,
        destination,
        local_staging,
    }
}

impl Lab {
    async fn backup(&self, plan: &BackupPlan) -> BackupVersion {
        let id = self
            .bus
            .dispatch(RunPlanNow::manual(plan.id()))
            .await
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(600);
        loop {
            let run = self.env.run(id);
            if run.state().is_terminal() {
                assert_eq!(run.state(), RunState::Succeeded, "{:?}", run.error());
                return self.env.version(run.produced_version().unwrap());
            }
            assert!(Instant::now() < deadline, "backup stuck");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn pipeline(&self, fakes: &DrillFakes) -> DrillPipeline {
        let base = fakes.deps(&self.env);
        DrillPipeline::new(DrillDeps {
            destination: self.destination.clone(),
            staging: self.local_staging.clone(),
            archives: Arc::new(ZipArchiveReader::new()),
            index: Arc::new(SqliteIndexReader::new(self.destination.clone())),
            converters: Arc::new(arka_infrastructure::explorer::default_converters()),
            restorers: Arc::new(default_restore_registry()),
            slots: Arc::new(self.executor.clone()),
            digester: Arc::new(Sha256FileDigester),
            sleeper: Arc::new(TokioSleeper),
            ..base
        })
    }

    fn staging_is_empty(&self) -> bool {
        std::fs::read_dir(&self.staging).map_or(true, |mut d| d.next().is_none())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (mysql:8.4)"]
async fn mysql_drills_through_sqlite_and_on_a_test_server() {
    let container = GenericImage::new("mysql", "8.4")
        .with_exposed_port(3306.tcp())
        .with_wait_for(WaitFor::Nothing)
        .with_env_var("MYSQL_ROOT_PASSWORD", ROOT_PW)
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .expect("start mysql");
    let port = container.get_host_port_ipv4(3306).await.unwrap();
    // A loaded machine can take minutes to initialise MySQL's data directory.
    let deadline = Instant::now() + Duration::from_secs(600);
    loop {
        match mysql_async::Conn::new(admin(port)).await {
            Ok(c) => {
                let _ = c.disconnect().await;
                break;
            }
            Err(_) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(e) => panic!("mysql never became ready: {e}"),
        }
    }
    sql(
        port,
        &[
            "CREATE DATABASE shop",
            "CREATE TABLE shop.customers (id INT PRIMARY KEY, name VARCHAR(100))",
            "CREATE TABLE shop.orders (id INT PRIMARY KEY, customer INT, total DECIMAL(12,2))",
            "INSERT INTO shop.customers VALUES (1, 'Ana ñ'), (2, 'Luis')",
            "INSERT INTO shop.orders VALUES (10, 1, 12.50), (11, 2, 7.25), (12, 1, 3.00)",
        ],
    )
    .await;

    let lab = lab();
    lab.env.secrets.insert("arka/test/mysql", ROOT_PW);
    let prod = server(&lab.env, "prod", port).await;
    let test = server(&lab.env, "test-db", port).await;
    let plan = lab.env.seed_db_plan(&prod, "shop");
    let version = lab.backup(&plan).await;
    let fakes = DrillFakes::new(&lab.env);

    // 1. SQLite conversion (no test server).
    let drill = lab
        .pipeline(&fakes)
        .run(
            DrillJob {
                id: DrillId::new(),
                version: version.id(),
                trigger: DrillTrigger::Manual,
            },
            CancellationToken::new(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        drill.outcome(),
        &DrillOutcome::Passed,
        "{:?}",
        drill.findings()
    );
    assert_eq!(drill.method(), DrillMethod::Sqlite);
    assert_eq!(drill.checked(), 2);
    assert!(!drill.is_reduced());
    assert!(lab.staging_is_empty(), "the temporary SQLite is gone");

    // 2. A real restore on the test server.
    fakes
        .store
        .save_settings(&DrillSettings {
            test_server: Some(test.id()),
            ..DrillSettings::default()
        })
        .await
        .unwrap();
    let before = databases(port).await;
    let drill = lab
        .pipeline(&fakes)
        .run(
            DrillJob {
                id: DrillId::new(),
                version: version.id(),
                trigger: DrillTrigger::Manual,
            },
            CancellationToken::new(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        drill.outcome(),
        &DrillOutcome::Passed,
        "{:?}",
        drill.findings()
    );
    assert_eq!(drill.method(), DrillMethod::TestServer);
    assert_eq!(drill.checked(), 2);
    let after = databases(port).await;
    assert_eq!(
        before, after,
        "arka_drill_… was dropped and nothing else changed"
    );
    assert!(after.iter().all(|d| !d.starts_with("arka_drill_")));
    assert!(lab.staging_is_empty());
    assert!(fakes.journal.entries().is_empty());
    assert!(lab.executor.shutdown(Duration::from_secs(10)).await);
    drop(container);
}
