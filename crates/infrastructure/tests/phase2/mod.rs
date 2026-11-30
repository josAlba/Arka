//! Shared harness of the phase-2 connector tests (FTP, PostgreSQL, SSH tunnels): the REAL
//! backup and restore pipelines over the in-memory repositories of `arka-application`, plus
//! the Docker fixtures (vsftpd, postgres:16, mysql:8.4, an SSH bastion).
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_application::bus::CommandBus;
use arka_application::commands::{
    RestoreItemInput, RunPlanNow, StartRestore, register_all, register_restore,
};
use arka_application::execution::{
    BackoffPolicy, BackupPipeline, MemoryProgressRegistry, PipelineDeps, RestoreContext,
    RestoreDeps, RestorePipeline, RestoreProgress,
};
use arka_application::ports::{ConnectorRegistry, RestoreRegistry, ServerRepository};
use arka_application::testing::TestEnv;
use arka_domain::catalog::BackupVersion;
use arka_domain::execution::{BackupRun, RunState};
use arka_domain::inventory::{Access, Host, Server, ServerName};
use arka_domain::restore::{RestoreJob, RestoreState};
use arka_domain::shared::{RestoreId, RunId, ServerId};
use arka_domain::tasks::BackupPlan;
use arka_infrastructure::compression::ZipArchiver;
use arka_infrastructure::connectors::ZipArchiveReader;
use arka_infrastructure::execution::{ExecutorDeps, ExecutorLimits, TokioRunExecutor};
use arka_infrastructure::repository::{LocalStaging, LocalStorage, StoreConfig, VolumeDestination};
use arka_infrastructure::system::{HostPowerGuard, TokioSleeper};
use testcontainers::core::{CmdWaitFor, ExecCommand};
use testcontainers::{ContainerAsync, GenericImage};

pub struct Harness {
    pub env: TestEnv,
    pub dir: tempfile::TempDir,
    pub staging: PathBuf,
    pub bus: Arc<CommandBus>,
    pub executor: TokioRunExecutor,
}

pub fn harness(registry: ConnectorRegistry, restore: RestoreRegistry) -> Harness {
    let env = TestEnv::new();
    let dir = tempfile::tempdir().unwrap();
    let staging = dir.path().join("staging");
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(dir.path().join("ArkaBackups")).with_staging(&staging),
    ));
    let local_staging = Arc::new(LocalStaging::new(storage.clone()));
    let destination = Arc::new(VolumeDestination::new(storage));
    let registry = Arc::new(registry);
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
        registry: Arc::new(restore),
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
    pub async fn server(&self, name: &str, host: &str, accesses: Vec<Access>) -> Server {
        let mut server = Server::register(
            ServerId::new(),
            ServerName::new(name).unwrap(),
            Host::parse(host).unwrap(),
            accesses,
            vec![],
            self.env.clock.now(),
        )
        .unwrap();
        server.pull_events();
        self.env.servers.save(&mut server).await.unwrap();
        server
    }

    pub async fn wait_run(&self, id: RunId) -> BackupRun {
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

    /// Runs a plan to its end (any outcome).
    pub async fn run(&self, plan: &BackupPlan) -> BackupRun {
        let id = self
            .bus
            .dispatch(RunPlanNow::manual(plan.id()))
            .await
            .unwrap();
        self.wait_run(id).await
    }

    pub async fn backup(&self, plan: &BackupPlan) -> BackupVersion {
        let run = self.run(plan).await;
        assert_eq!(run.state(), RunState::Succeeded, "{:?}", run.error());
        self.env.version(run.produced_version().unwrap())
    }

    pub async fn restore(&self, items: Vec<RestoreItemInput>, safety: bool) -> RestoreJob {
        let id: RestoreId = self
            .bus
            .dispatch(StartRestore {
                items,
                point_in_time: None,
                safety_backup: safety,
            })
            .await
            .unwrap();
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

    pub fn staging_is_empty(&self) -> bool {
        std::fs::read_dir(&self.staging).map_or(true, |mut d| d.next().is_none())
    }
}

pub fn assert_succeeded(job: &RestoreJob) {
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

/// Runs a shell script in a container; panics on a non-zero exit.
pub async fn exec_ok(container: &ContainerAsync<GenericImage>, script: &str) -> String {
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

/// Retries `script` until it succeeds (a server that is still starting).
pub async fn exec_until_ok(container: &ContainerAsync<GenericImage>, script: &str) {
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        let mut res = container
            .exec(
                ExecCommand::new(["sh", "-c", script]).with_cmd_ready_condition(CmdWaitFor::exit()),
            )
            .await
            .unwrap();
        let _ = res.stdout_to_vec().await;
        if res.exit_code().await.unwrap() == Some(0) {
            return;
        }
        assert!(Instant::now() < deadline, "never ready: {script}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

// --- PostgreSQL ------------------------------------------------------------------------------

pub const PG_PASSWORD: &str = "pg-Arka1";

/// `psql` inside the container (`-At`: bare values).
pub async fn psql(container: &ContainerAsync<GenericImage>, db: &str, sql: &str) -> String {
    let escaped = sql.replace('\'', r"'\''");
    exec_ok(
        container,
        &format!("psql -v ON_ERROR_STOP=1 -U postgres -d {db} -At -c '{escaped}'"),
    )
    .await
    .trim()
    .to_owned()
}

pub const PG_SEED: &str = "CREATE TABLE customers (id serial PRIMARY KEY, name text NOT NULL); \
     CREATE TABLE orders (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, \
       customer_id int REFERENCES customers(id), total numeric(12,2), note text, payload bytea); \
     CREATE INDEX orders_customer_idx ON orders (customer_id); \
     CREATE VIEW order_totals AS SELECT customer_id, sum(total) AS total FROM orders GROUP BY customer_id; \
     CREATE TABLE logs (id serial PRIMARY KEY, line text); \
     INSERT INTO customers (name) SELECT 'cliente ñ ' || g FROM generate_series(1, 40) g; \
     INSERT INTO orders (customer_id, total, note, payload) \
       SELECT (g % 40) + 1, g * 1.5, E'nota\\t' || g, decode(md5(g::text), 'hex') FROM generate_series(1, 3000) g; \
     INSERT INTO logs (line) SELECT 'log ' || g FROM generate_series(1, 200) g;";

pub const PG_TABLES: [&str; 3] = ["customers", "orders", "logs"];

/// `count|md5` of every table, through `psql` in the container.
pub async fn pg_checksums(container: &ContainerAsync<GenericImage>, db: &str) -> Vec<String> {
    let mut out = Vec::new();
    for t in PG_TABLES {
        out.push(
            psql(
                container,
                db,
                &format!(
                    "SELECT count(*) || '|' || coalesce(md5(string_agg(x::text, ',' ORDER BY x::text)), '') FROM {t} x"
                ),
            )
            .await,
        );
    }
    out
}

// --- MySQL -----------------------------------------------------------------------------------

pub const MYSQL_ROOT_PW: &str = "rootpw-Arka1";

pub async fn mysql_exec(container: &ContainerAsync<GenericImage>, sql: &str) -> String {
    let escaped = sql.replace('"', "\\\"");
    exec_ok(
        container,
        &format!("mysql -uroot -p'{MYSQL_ROOT_PW}' -N -B -e \"{escaped}\" 2>/dev/null"),
    )
    .await
    .trim()
    .to_owned()
}

/// Waits until `127.0.0.1:port` answers with a greeting that starts with `prefix`.
pub async fn wait_banner(port: u16, prefix: &str) {
    use tokio::io::AsyncReadExt;
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Ok(Ok(mut s)) = tokio::time::timeout(
            Duration::from_secs(2),
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await
        {
            let mut buf = [0u8; 64];
            if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(2), s.read(&mut buf)).await
                && buf
                    .get(..n)
                    .is_some_and(|b| b.starts_with(prefix.as_bytes()))
            {
                return;
            }
        }
        assert!(Instant::now() < deadline, "nothing answers on {port}");
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}
