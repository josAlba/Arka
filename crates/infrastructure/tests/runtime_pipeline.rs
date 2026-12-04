//! End-to-end runtime tests: the REAL application pipeline with the real adapters of this
//! crate (connectors, zip archiver, local version store, executor) against Docker, using the
//! in-memory repositories of `arka-application` for persistence.
//!
//! - MySQL 8.4 → `RunPlanNow` → executor → pipeline → zip in a temporary repository →
//!   verification → sidecar; the `.sql` inside restores to identical checksums; retention
//!   (`keep_last = 2`) deletes the old files from disk.
//! - SFTP (`atmoz/sftp`) → files streamed into the zip; a file that vanishes during the run is
//!   a warning of the version.
//!
//! Requires Docker: `cargo test -p arka-infrastructure -- --include-ignored`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Read;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_application::bus::CommandBus;
use arka_application::commands::{RunPlanNow, register_all};
use arka_application::execution::{
    BackoffPolicy, BackupPipeline, MemoryProgressRegistry, PipelineDeps,
};
use arka_application::ports::{
    AccessTester, ConnectorError, ConnectorRegistry, FileFilter, FileListing, FileSource,
    RemoteEntry, ResolvedAccess, ServerRepository,
};
use arka_application::testing::TestEnv;
use arka_domain::catalog::VersionStatus;
use arka_domain::execution::{BackupRun, RunState};
use arka_domain::inventory::{
    Access, AccessKind, Host, HostKeyFingerprint, Port, SecretRef, Server, ServerName, SshAuth,
    TlsMode, Username,
};
use arka_domain::shared::ServerId;
use arka_domain::tasks::{BackupOptions, BackupPlan, RemotePath, RetentionPolicy};
use arka_infrastructure::compression::ZipArchiver;
use arka_infrastructure::connectors::{MySqlConnector, SftpConnector, default_registry};
use arka_infrastructure::execution::{ExecutorDeps, ExecutorLimits, TokioRunExecutor};
use arka_infrastructure::repository::{LocalStaging, LocalStorage, StoreConfig, VolumeDestination};
use arka_infrastructure::system::{MacPowerGuard, TokioSleeper};
use async_trait::async_trait;
use chrono::TimeDelta;
use futures::io::AsyncRead;
use mysql_async::prelude::Queryable;
use secrecy::SecretString;
use sha2::Digest;
use testcontainers::core::{CmdWaitFor, ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio_util::sync::CancellationToken;

// --- Harness -------------------------------------------------------------------------------

struct Harness {
    env: TestEnv,
    _dir: tempfile::TempDir,
    root: PathBuf,
    staging: PathBuf,
    bus: CommandBus,
    executor: TokioRunExecutor,
}

fn harness(registry: ConnectorRegistry) -> Harness {
    let env = TestEnv::new();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ArkaBackups");
    let staging = dir.path().join("staging");
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(&root).with_staging(&staging),
    ));
    let local_staging = Arc::new(LocalStaging::new(storage.clone()));
    let destination = Arc::new(VolumeDestination::new(storage));
    let registry = Arc::new(registry);
    let pipeline = BackupPipeline::new(PipelineDeps {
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
        power: Arc::new(MacPowerGuard::new()),
        backoff: BackoffPolicy::default(),
    })
    .with_index(
        Arc::new(arka_infrastructure::version_index::SqliteIndexWriter::new()),
        arka_application::ports::IndexHost {
            name: "runtime".into(),
            os: std::env::consts::OS.into(),
            ..arka_application::ports::IndexHost::default()
        },
    );
    let executor = TokioRunExecutor::new(
        ExecutorDeps {
            runs: env.runs.clone(),
            staging: local_staging.clone(),
            destination: destination.clone(),
            clock: env.clock.clone(),
        },
        ExecutorLimits::default(),
    );
    executor.bind(Arc::new(pipeline)).unwrap();
    let mut ctx = env.ctx.clone();
    ctx.executor = Arc::new(executor.clone());
    ctx.connectors = registry;
    ctx.staging = local_staging;
    ctx.destination = destination;
    let bus = register_all(CommandBus::builder_without_transactions(), &ctx).build();
    Harness {
        env,
        _dir: dir,
        root,
        staging,
        bus,
        executor,
    }
}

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

    /// `RunPlanNow` through the bus and the executor, until the run ends.
    async fn run(&self, plan: &BackupPlan) -> BackupRun {
        self.run_with_limit(plan, Duration::from_secs(180)).await
    }

    async fn run_with_limit(&self, plan: &BackupPlan, limit: Duration) -> BackupRun {
        let id = self
            .bus
            .dispatch(RunPlanNow::manual(plan.id()))
            .await
            .unwrap();
        let deadline = Instant::now() + limit;
        loop {
            let run = self.env.run(id);
            if run.state().is_terminal() {
                // The executor forgets the run right after the pipeline returns.
                while !self.executor.active_runs().is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                return run;
            }
            assert!(
                Instant::now() < deadline,
                "run {id} stuck in {:?}",
                run.state()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn files_in(&self, subdir: &str) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.root.join(subdir))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn staging_is_empty(&self) -> bool {
        std::fs::read_dir(&self.staging).map_or(true, |mut d| d.next().is_none())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Checks the sidecar against the file and returns the zip.
fn open_version(path: &Path, expected_sha: &str) -> zip::ZipArchive<std::fs::File> {
    let bytes = std::fs::read(path).unwrap();
    let actual = hex(&sha2::Sha256::digest(&bytes));
    assert_eq!(actual, expected_sha, "catalogued sha256");
    let sidecar = std::fs::read_to_string(format!("{}.sha256", path.display())).unwrap();
    let name = path.file_name().unwrap().to_str().unwrap();
    assert_eq!(sidecar, format!("{actual}  {name}\n"), "sidecar");
    zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap()
}

/// The sidecar index of a version (SDD §12.3), read-only.
async fn index_of(zip_path: &Path) -> sqlx::SqliteConnection {
    use sqlx::Connection;
    let name = zip_path.file_name().unwrap().to_str().unwrap();
    let sidecar = zip_path.with_file_name(arka_application::ports::index_sidecar_name(name, false));
    assert!(sidecar.is_file(), "sidecar index of {name}");
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&sidecar)
        .read_only(true);
    sqlx::SqliteConnection::connect_with(&options)
        .await
        .unwrap()
}

fn read_entry(zip: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    zip.by_name(name).unwrap().read_to_end(&mut out).unwrap();
    out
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

// --- MySQL ---------------------------------------------------------------------------------

const ROOT_PW: &str = "rootpw-Arka1";

async fn start_mysql() -> (ContainerAsync<GenericImage>, u16) {
    let container = GenericImage::new("mysql", "8.4")
        .with_exposed_port(3306.tcp())
        .with_wait_for(WaitFor::Nothing)
        .with_env_var("MYSQL_ROOT_PASSWORD", ROOT_PW)
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .expect("start mysql");
    let port = container.get_host_port_ipv4(3306).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        match mysql_async::Conn::new(admin_opts(port, None)).await {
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
    (container, port)
}

fn admin_opts(port: u16, db: Option<&str>) -> mysql_async::OptsBuilder {
    mysql_async::OptsBuilder::default()
        .ip_or_hostname("127.0.0.1")
        .tcp_port(port)
        .user(Some("root"))
        .pass(Some(ROOT_PW))
        .db_name(db)
        .prefer_socket(false)
}

async fn seed_shop(port: u16) {
    let mut c = mysql_async::Conn::new(admin_opts(port, None))
        .await
        .unwrap();
    for stmt in [
        "CREATE DATABASE shop CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci",
        "CREATE TABLE shop.customers (id INT PRIMARY KEY, name VARCHAR(100), photo BLOB)",
        "CREATE TABLE shop.orders (id INT PRIMARY KEY, customer INT, total DECIMAL(12,2), \
         note TEXT NULL, created DATETIME(6), FOREIGN KEY (customer) REFERENCES shop.customers(id))",
        "CREATE TABLE shop.tags (name VARCHAR(20) PRIMARY KEY, data JSON)",
    ] {
        c.query_drop(stmt).await.unwrap();
    }
    for i in 0..200 {
        c.query_drop(format!(
            "INSERT INTO shop.customers VALUES ({i}, 'Cliente ñ {i} 🎉', UNHEX('00FF{i:04X}'))"
        ))
        .await
        .unwrap();
    }
    c.query_drop(
        "INSERT INTO shop.orders \
         SELECT id, id, id * 1.25, IF(id % 3 = 0, NULL, CONCAT('it''s \"', id, '\"')), \
         '2026-11-26 03:15:00.123456' FROM shop.customers",
    )
    .await
    .unwrap();
    c.query_drop(r#"INSERT INTO shop.tags VALUES ('a', '{"k": [1, 2.5, null]}')"#)
        .await
        .unwrap();
    // Programmable objects a restore needs: a view that calls a stored function (it cannot be
    // created without it), a trigger and an event.
    for stmt in [
        "USE shop",
        "CREATE FUNCTION f_gross(x DECIMAL(12,2)) RETURNS DECIMAL(12,2) DETERMINISTIC NO SQL \
         RETURN x * 1.21",
        "CREATE VIEW v_gross AS SELECT id, f_gross(total) AS gross FROM orders",
        "CREATE TRIGGER trg_tags_bi BEFORE INSERT ON tags FOR EACH ROW \
         SET NEW.data = IFNULL(NEW.data, JSON_OBJECT())",
        "CREATE EVENT ev_tags ON SCHEDULE EVERY 1 DAY DISABLE DO DELETE FROM tags WHERE name = 'zzz'",
    ] {
        c.query_drop(stmt).await.unwrap();
    }
    c.disconnect().await.unwrap();
}

/// Functions, procedures, triggers and events of a database.
async fn programmables(port: u16, db: &str) -> (u64, u64, u64) {
    let mut c = mysql_async::Conn::new(admin_opts(port, None))
        .await
        .unwrap();
    let count = |table: &str, column: &str| {
        format!("SELECT COUNT(*) FROM information_schema.{table} WHERE {column} = '{db}'")
    };
    let routines: u64 = c
        .query_first(count("ROUTINES", "ROUTINE_SCHEMA"))
        .await
        .unwrap()
        .unwrap();
    let triggers: u64 = c
        .query_first(count("TRIGGERS", "TRIGGER_SCHEMA"))
        .await
        .unwrap()
        .unwrap();
    let events: u64 = c
        .query_first(count("EVENTS", "EVENT_SCHEMA"))
        .await
        .unwrap()
        .unwrap();
    c.disconnect().await.unwrap();
    (routines, triggers, events)
}

async fn checksums(port: u16, db: &str) -> Vec<(String, Option<u64>)> {
    let mut c = mysql_async::Conn::new(admin_opts(port, None))
        .await
        .unwrap();
    let mut out = Vec::new();
    for table in ["customers", "orders", "tags"] {
        let row: (String, Option<u64>) = c
            .query_first(format!("CHECKSUM TABLE `{db}`.`{table}`"))
            .await
            .unwrap()
            .unwrap();
        out.push((table.to_owned(), row.1));
    }
    c.disconnect().await.unwrap();
    out
}

#[tokio::test]
#[ignore = "requires Docker"]
async fn mysql_backup_end_to_end_with_retention() {
    let (container, port) = start_mysql().await;
    seed_shop(port).await;

    let h = harness(default_registry());
    h.env.secrets.insert("arka/local/mysql", ROOT_PW);
    let server = h
        .server(
            "db-01",
            vec![Access::MySql {
                port: Port::new(port).unwrap(),
                user: Username::new("root").unwrap(),
                secret: SecretRef::new("arka/local/mysql").unwrap(),
                tls: TlsMode::Preferred,
                tunnel: None,
            }],
        )
        .await;
    let plan = h.env.seed_db_plan_with(
        &server,
        "shop",
        RetentionPolicy::keep_last_n(NonZeroU32::new(2).unwrap()),
        BackupOptions::default(),
    );

    // --- First run: zip, manifest, sidecar, restore ---------------------------------------
    let run = h.run(&plan).await;
    assert_eq!(run.state(), RunState::Succeeded, "{:?}", run.error());
    let version = h.env.version(run.produced_version().unwrap());
    assert_eq!(version.warnings(), 0);
    assert!(
        version
            .contents()
            .server_version()
            .unwrap()
            .starts_with("8.4")
    );
    let mut tables: Vec<_> = version
        .contents()
        .breakdown()
        .iter()
        .map(|t| (t.label.clone(), t.items))
        .collect();
    tables.sort();
    assert_eq!(
        tables,
        [
            ("customers".to_owned(), Some(200)),
            ("orders".to_owned(), Some(200)),
            ("tags".to_owned(), Some(1)),
        ]
    );
    let zip_path = h.root.join(version.file().as_str());
    assert!(zip_path.is_file());
    assert_eq!(
        std::fs::metadata(&zip_path).unwrap().len(),
        version.stored_size().bytes()
    );
    let mut zip = open_version(&zip_path, version.sha256().as_str());
    let manifest: serde_json::Value =
        serde_json::from_slice(&read_entry(&mut zip, "manifest.json")).unwrap();
    let sql = read_entry(&mut zip, "db/shop.sql");
    assert_eq!(manifest["format"], "arka-backup");
    assert_eq!(manifest["kind"], "database");
    assert_eq!(manifest["run_id"], run.id().to_string());
    assert_eq!(manifest["plan"]["id"], plan.id().to_string());
    assert_eq!(manifest["server"]["name"], "db-01");
    assert_eq!(manifest["source"]["engine"], "mysql");
    assert_eq!(manifest["source"]["database"], "shop");
    assert_eq!(manifest["source"]["tables"], 3);
    assert_eq!(manifest["source"]["rows"], 401);
    assert!(
        manifest["source"]["server_version"]
            .as_str()
            .unwrap()
            .starts_with("8.4")
    );
    assert_eq!(manifest["compression"]["method"], "deflate");
    assert_eq!(manifest["entries"][0]["path"], "db/shop.sql");
    assert_eq!(manifest["entries"][0]["size"], sql.len());
    assert_eq!(manifest["original_size"], sql.len());
    assert_eq!(version.original_size().bytes(), sql.len() as u64);
    assert!(h.staging_is_empty(), "staging cleaned");

    // --- The index: the dump, every table and every object --------------------------------
    assert_eq!(
        read_entry(&mut zip, ".arka/index.sqlite").len() as u64,
        std::fs::metadata(
            zip_path.with_file_name(arka_application::ports::index_sidecar_name(
                version.file().file_name(),
                false
            ))
        )
        .unwrap()
        .len()
    );
    let mut ix = index_of(&zip_path).await;
    let (path, sha, status): (String, String, String) =
        sqlx::query_as("SELECT path, sha256, status FROM files")
            .fetch_one(&mut ix)
            .await
            .unwrap();
    assert_eq!((path.as_str(), status.as_str()), ("shop.sql", "stored"));
    assert_eq!(sha, hex(&sha2::Sha256::digest(&sql)), "sha256 of the dump");
    let content: String = sqlx::query_scalar("SELECT sha256_of_content FROM backup")
        .fetch_one(&mut ix)
        .await
        .unwrap();
    assert_eq!(content, sha);
    type Table = (
        String,
        String,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let tables: Vec<Table> = sqlx::query_as(
        "SELECT name, kind, \"rows\", data_bytes, dump_bytes, dump_sha256, create_sql, engine \
         FROM db_tables ORDER BY name",
    )
    .fetch_all(&mut ix)
    .await
    .unwrap();
    let names: Vec<(&str, &str, Option<i64>)> = tables
        .iter()
        .map(|t| (t.0.as_str(), t.1.as_str(), t.2))
        .collect();
    assert_eq!(
        names,
        vec![
            ("customers", "table", Some(200)),
            ("orders", "table", Some(200)),
            ("tags", "table", Some(1)),
            ("v_gross", "view", None)
        ]
    );
    let sql_text = String::from_utf8_lossy(&sql);
    for t in tables.iter().filter(|t| t.1 == "table") {
        assert!(t.3.is_some_and(|b| b > 0), "data_bytes of {}", t.0);
        assert!(t.4.is_some_and(|b| b > 0), "dump_bytes of {}", t.0);
        assert_eq!(
            t.5.as_ref().map(String::len),
            Some(64),
            "dump_sha256 of {}",
            t.0
        );
        assert!(t.6.as_deref().unwrap().starts_with("CREATE TABLE"));
        assert!(
            sql_text.contains(t.6.as_deref().unwrap()),
            "create_sql as dumped"
        );
        assert_eq!(t.7.as_deref(), Some("InnoDB"));
    }
    let objects: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT kind, name, definer FROM db_objects ORDER BY kind, name")
            .fetch_all(&mut ix)
            .await
            .unwrap();
    let kinds: Vec<(&str, &str)> = objects
        .iter()
        .map(|o| (o.0.as_str(), o.1.as_str()))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("event", "ev_tags"),
            ("function", "f_gross"),
            ("trigger", "trg_tags_bi"),
            ("view", "v_gross")
        ]
    );
    assert!(
        objects.iter().all(|o| o.2.as_deref() == Some("root@%")),
        "{objects:?}"
    );
    let server_version: String = sqlx::query_scalar("SELECT server_version FROM server")
        .fetch_one(&mut ix)
        .await
        .unwrap();
    assert!(server_version.starts_with("8.4"));
    sqlx::Connection::close(ix).await.unwrap();
    assert!(
        !h.files_in(plan.repo_subdir().as_str())
            .iter()
            .any(|f| f.ends_with(".partial")),
        "no partial files"
    );

    // Restore the dump into another database and compare checksums.
    let dump = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(dump.path(), &sql).unwrap();
    let status = tokio::process::Command::new("docker")
        .args([
            "cp",
            dump.path().to_str().unwrap(),
            &format!("{}:/tmp/dump.sql", container.id()),
        ])
        .status()
        .await
        .unwrap();
    assert!(status.success(), "docker cp");
    exec_ok(
        &container,
        &format!(
            "mysql -uroot -p'{ROOT_PW}' -e 'CREATE DATABASE restored' && \
             mysql -uroot -p'{ROOT_PW}' restored < /tmp/dump.sql"
        ),
    )
    .await;
    let source = checksums(port, "shop").await;
    assert!(source.iter().all(|(_, sum)| sum.is_some()));
    assert_eq!(checksums(port, "restored").await, source, "restored data");
    // The view that calls a stored function, the trigger and the event come back too.
    assert_eq!(programmables(port, "restored").await, (1, 1, 1));
    {
        let mut c = mysql_async::Conn::new(admin_opts(port, None))
            .await
            .unwrap();
        // The restored view uses the restored function, not the one of `shop`.
        c.query_drop("DROP FUNCTION shop.f_gross").await.unwrap();
        let gross: Option<String> = c
            .query_first("SELECT CAST(gross AS CHAR) FROM restored.v_gross WHERE id = 4")
            .await
            .unwrap();
        assert_eq!(gross.as_deref(), Some("6.05"));
        c.query_drop(
            "CREATE FUNCTION shop.f_gross(x DECIMAL(12,2)) RETURNS DECIMAL(12,2) \
             DETERMINISTIC NO SQL RETURN x * 1.21",
        )
        .await
        .unwrap();
        c.disconnect().await.unwrap();
    }

    // --- Retention: keep_last = 2 deletes the old files -----------------------------------
    let mut produced = vec![version.id()];
    for _ in 0..3 {
        h.env.clock.advance(TimeDelta::days(1));
        let run = h.run(&plan).await;
        assert_eq!(run.state(), RunState::Succeeded, "{:?}", run.error());
        produced.push(run.produced_version().unwrap());
    }
    let files = h.files_in(plan.repo_subdir().as_str());
    let zips: Vec<_> = files.iter().filter(|f| f.ends_with(".zip")).collect();
    let sidecars: Vec<_> = files
        .iter()
        .filter(|f| f.ends_with(".zip.sha256"))
        .collect();
    let indexes: Vec<_> = files
        .iter()
        .filter(|f| f.ends_with(".index.sqlite"))
        .collect();
    assert_eq!(zips.len(), 2, "{files:?}");
    assert_eq!(sidecars.len(), 2, "{files:?}");
    assert_eq!(
        indexes.len(),
        2,
        "retention deletes the indexes too: {files:?}"
    );
    assert_eq!(files.len(), 6, "nothing else left: {files:?}");
    for (i, id) in produced.iter().enumerate() {
        let v = h.env.version(*id);
        let on_disk = h.root.join(v.file().as_str()).exists();
        if i < 2 {
            assert!(matches!(v.status(), VersionStatus::Deleted { .. }), "{i}");
            assert!(!on_disk, "version {i} deleted from disk");
        } else {
            assert_eq!(v.status(), VersionStatus::Available, "{i}");
            assert!(on_disk, "version {i} kept");
        }
    }
    assert!(h.staging_is_empty());
    assert!(h.executor.shutdown(Duration::from_secs(5)).await);
}

// --- SFTP ----------------------------------------------------------------------------------

const SFTP_USER: &str = "foo";
const SFTP_PASSWORD: &str = "pass-Arka1";
const SITE: &str = "/home/foo/upload/site";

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
            "set -e; R={SITE}; mkdir -p $R/src/app $R/empty; \
             printf '<?php echo 1;' > $R/index.php; printf 'a' > $R/src/app/a.php; \
             printf 'h\\303\\251llo' > \"$R/üñí.txt\"; \
             dd if=/dev/urandom of=$R/big.bin bs=1024 count=2048 2>/dev/null; \
             printf 'gone soon' > $R/vanish.txt; \
             chown -R 1001:100 /home/foo/upload"
        ),
    )
    .await;
    (container, port)
}

/// The real SFTP connector, but `vanish.txt` is deleted on the server right after the
/// listing: the pipeline will not find it when it copies the files.
struct VanishingSource {
    inner: SftpConnector,
    container: String,
}

#[async_trait]
impl FileSource for VanishingSource {
    fn prepare_entries(
        &self,
        conn: &ResolvedAccess,
        entries: Arc<[RemoteEntry]>,
        cancel: &CancellationToken,
    ) -> Option<arka_application::ports::PreparedEntries> {
        self.inner.prepare_entries(conn, entries, cancel)
    }

    async fn open_entry(
        &self,
        conn: &ResolvedAccess,
        entry: &RemoteEntry,
    ) -> Result<arka_application::ports::FileReader, ConnectorError> {
        self.inner.open_entry(conn, entry).await
    }

    async fn invalidate(&self, conn: &ResolvedAccess) {
        self.inner.invalidate(conn).await;
    }
    fn supports(&self, access: AccessKind) -> bool {
        FileSource::supports(&self.inner, access)
    }

    async fn list(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
    ) -> Result<FileListing, ConnectorError> {
        let stream = self.inner.list(conn, root, filter, cancel).await?;
        let status = tokio::process::Command::new("docker")
            .args(["exec", &self.container, "rm", &format!("{SITE}/vanish.txt")])
            .status()
            .await
            .unwrap();
        assert!(status.success());
        Ok(stream)
    }

    async fn read_dir(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError> {
        self.inner.read_dir(conn, path).await
    }

    async fn open(
        &self,
        conn: &ResolvedAccess,
        path: &str,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError> {
        self.inner.open(conn, path).await
    }
}

/// Reproducible, opt-in performance workload. Override the count for a quick smoke test:
/// ARKA_SFTP_BENCH_FILES=1000 cargo test -p arka-infrastructure --test runtime_pipeline \
///     sftp_many_small_files -- --ignored --nocapture
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker; defaults to 100,000 files / 1.024 GB"]
async fn sftp_many_small_files() {
    let count = std::env::var("ARKA_SFTP_BENCH_FILES")
        .ok()
        .map(|s| s.parse::<usize>().unwrap())
        .unwrap_or(100_000);
    assert!((1..=100_000).contains(&count));
    let (container, port) = start_sftp().await;
    exec_ok(
        &container,
        &format!(
            "set -e; R={SITE}/vendor; mkdir -p \"$R\"; \
         i=0; while [ \"$i\" -lt 100 ]; do mkdir -p \"$R/$i\"; i=$((i+1)); done; \
         awk -v root=\"$R\" 'BEGIN {{ for (j=0;j<10233;j++) padding=padding \"0\"; \
         for (i=0;i<{count};i++) {{ \
         path=root \"/\" int(i/1000) \"/\" i \".php\"; \
         printf \"%s%06d\\n\", padding, i > path; close(path); }} }}'; \
         chown -R 1001:100 {SITE}/vendor"
        ),
    )
    .await;
    let secret = SecretRef::new("arka/benchmark/sftp").unwrap();
    let access = |host_key| Access::Sftp {
        port: Port::new(port).unwrap(),
        user: Username::new(SFTP_USER).unwrap(),
        auth: SshAuth::Password(secret.clone()),
        host_key,
    };
    let probe = SftpConnector::new()
        .test(&ResolvedAccess::new(
            ServerId::new(),
            Host::parse("127.0.0.1").unwrap(),
            access(None),
            Duration::from_secs(20),
            vec![(secret.clone(), SecretString::from(SFTP_PASSWORD))],
        ))
        .await
        .unwrap();
    let h = harness(default_registry());
    let server = h.server("benchmark", vec![access(probe.host_key)]).await;
    h.env.secrets.insert(secret.as_str(), SFTP_PASSWORD);
    let plan = h.env.seed_files_plan(&server, "/upload/site");
    let start = Instant::now();
    let run = h.run_with_limit(&plan, Duration::from_secs(1800)).await;
    let elapsed = start.elapsed();
    assert_eq!(run.state(), RunState::Succeeded, "{:?}", run.error());
    let version = h.env.version(run.produced_version().unwrap());
    // Restore every generated file to a bounded buffer and check its exact content.
    let path = h.root.join(version.file().as_str());
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    for i in 0..count {
        let mut bytes = Vec::new();
        zip.by_name(&format!("files/vendor/{}/{i}.php", i / 1000))
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, format!("{i:010239}\n").as_bytes(), "file {i}");
    }
    assert!(h.staging_is_empty());
    eprintln!(
        "SFTP benchmark: files={count}, generated_bytes={}, elapsed_s={:.3}, files_per_s={:.1}, latency=localhost, content=zero-padded-numbers, index=enabled",
        count * 10_240,
        elapsed.as_secs_f64(),
        count as f64 / elapsed.as_secs_f64()
    );
    assert!(h.executor.shutdown(Duration::from_secs(5)).await);
}

#[tokio::test]
#[ignore = "requires Docker"]
async fn sftp_backup_end_to_end_with_a_vanishing_file() {
    let (container, port) = start_sftp().await;
    let secret = SecretRef::new("arka/local/sftp").unwrap();
    let access = |host_key: Option<HostKeyFingerprint>| Access::Sftp {
        port: Port::new(port).unwrap(),
        user: Username::new(SFTP_USER).unwrap(),
        auth: SshAuth::Password(secret.clone()),
        host_key,
    };

    // TOFU: the tester reports the host key, which the user trusts.
    let conn = ResolvedAccess::new(
        ServerId::new(),
        Host::parse("127.0.0.1").unwrap(),
        access(None),
        Duration::from_secs(20),
        vec![(secret.clone(), SecretString::from(SFTP_PASSWORD))],
    );
    let tested = SftpConnector::new().test(&conn).await.unwrap();
    let host_key = tested.host_key.expect("host key presented");
    assert!(tested.server_version.unwrap().starts_with("SSH-2.0-"));

    let h = harness(
        ConnectorRegistry::new()
            .with_file_source(Arc::new(VanishingSource {
                inner: SftpConnector::new(),
                container: container.id().to_owned(),
            }))
            .with_tester(Arc::new(SftpConnector::new()))
            .with_dumper(Arc::new(MySqlConnector::new())),
    );
    h.env.secrets.insert("arka/local/sftp", SFTP_PASSWORD);
    let server = h.server("web-01", vec![access(Some(host_key))]).await;
    let plan = h.env.seed_files_plan(&server, "/upload/site");

    let run = h.run(&plan).await;
    assert_eq!(run.state(), RunState::Succeeded, "{:?}", run.error());
    let version = h.env.version(run.produced_version().unwrap());
    assert_eq!(version.warnings(), 1, "the vanished file is a warning");

    let zip_path = h.root.join(version.file().as_str());
    let mut zip = open_version(&zip_path, version.sha256().as_str());
    let mut names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            ".arka/index.sqlite",
            "files/big.bin",
            "files/index.php",
            "files/src/app/a.php",
            "files/üñí.txt",
            "manifest.json"
        ]
    );
    assert_eq!(read_entry(&mut zip, "files/index.php"), b"<?php echo 1;");
    assert_eq!(read_entry(&mut zip, "files/üñí.txt"), "héllo".as_bytes());
    let remote_sha = exec_ok(&container, &format!("sha256sum {SITE}/big.bin")).await;
    let big = read_entry(&mut zip, "files/big.bin");
    assert_eq!(big.len(), 2048 * 1024);
    assert!(remote_sha.starts_with(&hex(&sha2::Sha256::digest(&big))));

    let manifest: serde_json::Value =
        serde_json::from_slice(&read_entry(&mut zip, "manifest.json")).unwrap();
    assert_eq!(manifest["kind"], "files");
    assert_eq!(manifest["source"]["access"], "sftp");
    assert_eq!(manifest["source"]["root"], "/upload/site");
    assert_eq!(manifest["source"]["files"], 4);
    assert_eq!(manifest["source"]["warnings"], 1);
    assert_eq!(manifest["entries"].as_array().unwrap().len(), 4);

    // --- The index: SFTP v3 gives mtime, atime, mode and uid/gid, but no ctime nor btime ---
    let mut ix = index_of(&zip_path).await;
    type Row = (
        String,
        String,
        Option<String>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT path, status, sha256, mode, uid, mtime, atime, ctime, btime FROM files \
         WHERE kind = 'file' ORDER BY path",
    )
    .fetch_all(&mut ix)
    .await
    .unwrap();
    let row = |p: &str| {
        rows.iter()
            .find(|r| r.0 == p)
            .unwrap_or_else(|| panic!("{p}: {rows:?}"))
    };
    let big_row = row("big.bin");
    assert_eq!(big_row.1, "stored");
    assert!(
        remote_sha.starts_with(big_row.2.as_deref().unwrap()),
        "sha256 = sha256sum"
    );
    assert_eq!(big_row.4, Some(1001), "uid");
    assert!(big_row.3.is_some() && big_row.5.is_some() && big_row.6.is_some());
    assert!(
        big_row.7.is_none() && big_row.8.is_none(),
        "SFTP has no ctime nor btime"
    );
    let vanished = row("vanish.txt");
    assert_eq!(vanished.1, "vanished");
    assert!(vanished.2.is_none());
    let warnings: Vec<(String, Option<String>)> = sqlx::query_as("SELECT code, path FROM warnings")
        .fetch_all(&mut ix)
        .await
        .unwrap();
    assert_eq!(
        warnings,
        vec![("FileVanished".to_owned(), Some("vanish.txt".to_owned()))]
    );
    let index_php_sha = exec_ok(&container, &format!("sha256sum {SITE}/index.php")).await;
    assert!(index_php_sha.starts_with(row("index.php").2.as_deref().unwrap()));
    sqlx::Connection::close(ix).await.unwrap();

    assert!(h.staging_is_empty());
    assert!(h.executor.shutdown(Duration::from_secs(5)).await);

    // A changed host key blocks the backup (HostKeyMismatch).
    let h2 = harness(default_registry());
    h2.env.secrets.insert("arka/local/sftp", SFTP_PASSWORD);
    let server2 = h2
        .server(
            "web-02",
            vec![access(Some(
                HostKeyFingerprint::new(arka_application::testing::FINGERPRINT).unwrap(),
            ))],
        )
        .await;
    let plan2 = h2.env.seed_files_plan(&server2, "/upload/site");
    let run = h2.run(&plan2).await;
    assert_eq!(run.state(), RunState::Failed);
    assert_eq!(run.error().unwrap().code().as_str(), "HostKeyMismatch");
    assert!(h2.staging_is_empty());
}

// --- Local files (no Docker) ---------------------------------------------------------------

async fn local_files_plan(h: &Harness, root: &Path) -> BackupPlan {
    use arka_domain::tasks::{CronExpr, MisfirePolicy, NewPlan, PlanName, Schedule, Source};
    let server = h.server("mac", vec![Access::Local]).await;
    let mut plan = BackupPlan::create(
        NewPlan {
            id: arka_domain::shared::PlanId::new(),
            name: PlanName::new("docs").unwrap(),
            source: Source::Files {
                access: AccessKind::Local,
                root: RemotePath::new(root.to_str().unwrap()).unwrap(),
                include: vec![],
                exclude: vec![],
                follow_symlinks: false,
                preserve_metadata: true,
                volume: None,
                selection: arka_domain::tasks::FileSelectionOptions::default(),
            },
            schedule: Schedule::Cron(CronExpr::new("15 3 * * *").unwrap()),
            misfire: MisfirePolicy::RunOnce,
            retention: RetentionPolicy::basic(),
            options: BackupOptions::default(),
        },
        &server,
        &[],
        h.env.clock.now(),
    )
    .unwrap();
    plan.pull_events();
    arka_application::ports::PlanRepository::save(&*h.env.plans, &mut plan)
        .await
        .unwrap();
    plan
}

/// A file whose name cannot be a zip entry (a backslash, legal on APFS and Linux, e.g.
/// systemd units) is skipped with a warning: it must not fail the whole backup.
#[tokio::test]
async fn a_file_name_with_a_backslash_is_a_warning_not_a_failure() {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("ok.txt"), b"fine").unwrap();
    std::fs::write(src.path().join("dev-disk-by\\x2duuid.swap"), b"odd").unwrap();
    let h = harness(default_registry());
    let plan = local_files_plan(&h, src.path()).await;
    let run = h.run(&plan).await;
    assert_eq!(run.state(), RunState::Succeeded, "{:?}", run.error());
    let version = h.env.version(run.produced_version().unwrap());
    assert_eq!(version.warnings(), 1);
    let mut zip = open_version(
        &h.root.join(version.file().as_str()),
        version.sha256().as_str(),
    );
    assert_eq!(read_entry(&mut zip, "files/ok.txt"), b"fine");
    assert!(h.staging_is_empty());
    assert!(h.executor.shutdown(Duration::from_secs(5)).await);
}
