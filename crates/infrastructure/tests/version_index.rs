//! The index of each version (SDD §12.3) end to end, without Docker: the real pipeline over
//! local files writes `index.sqlite` into the zip (last entry) and next to it; the SQLite
//! reader answers the report, the tree, the search and the comparison; retention deletes
//! both files; a missing sidecar is regenerated from the zip; versions without index keep
//! working; several copies at once never mix their indexes.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::type_complexity
)]

use std::io::Read;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_application::bus::{CommandBus, QueryBus};
use arka_application::commands::{RunPlanNow, register_all};
use arka_application::dto::{FileChangeDto, IndexFileStatusDto, SourceKindDto};
use arka_application::execution::{
    BackoffPolicy, BackupPipeline, MemoryProgressRegistry, PipelineDeps, RestoreContext,
};
use arka_application::ports::{
    DestinationStore, DirScope, FileChange, FilePattern, IndexHost, PageRequest, ServerRepository,
    VersionIndexReader,
};
use arka_application::queries::{
    CompareVersions, ExportVersionReport, GetVersionContents, GetVersionReport, ListVersionFiles,
    register_restore,
};
use arka_application::testing::TestEnv;
use arka_domain::catalog::BackupVersion;
use arka_domain::execution::{BackupRun, RunState};
use arka_domain::inventory::{Access, AccessKind, Host, Server, ServerName};
use arka_domain::shared::ServerId;
use arka_domain::tasks::{BackupOptions, BackupPlan, RemotePath, RetentionPolicy};
use arka_infrastructure::compression::ZipArchiver;
use arka_infrastructure::connectors::default_registry;
use arka_infrastructure::execution::{ExecutorDeps, ExecutorLimits, TokioRunExecutor};
use arka_infrastructure::repository::{LocalStaging, LocalStorage, StoreConfig, VolumeDestination};
use arka_infrastructure::system::{MacPowerGuard, TokioSleeper};
use arka_infrastructure::version_index::{SqliteIndexReader, SqliteIndexWriter};
use arka_time::SignedDuration;
use sha2::Digest;
use sqlx::Connection;

// --- Harness -------------------------------------------------------------------------------

struct Harness {
    env: TestEnv,
    _dir: tempfile::TempDir,
    root: PathBuf,
    staging: PathBuf,
    bus: CommandBus,
    queries: QueryBus,
    reader: Arc<SqliteIndexReader>,
    executor: TokioRunExecutor,
}

fn harness(with_index: bool) -> Harness {
    let env = TestEnv::new();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ArkaBackups");
    let staging = dir.path().join("staging");
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(&root).with_staging(&staging),
    ));
    let local_staging = Arc::new(LocalStaging::new(storage.clone()));
    let destination = Arc::new(VolumeDestination::new(storage));
    let registry = Arc::new(default_registry());
    let mut pipeline = BackupPipeline::new(PipelineDeps {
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
    });
    if with_index {
        pipeline = pipeline.with_index(
            Arc::new(SqliteIndexWriter::new()),
            IndexHost {
                name: "Mac de prueba".into(),
                os: std::env::consts::OS.into(),
                os_version: arka_infrastructure::version_index::os_version(),
                model: Some("MacMini".into()),
            },
        );
    }
    let executor = TokioRunExecutor::new(
        ExecutorDeps {
            runs: env.runs.clone(),
            staging: local_staging.clone(),
            destination: destination.clone(),
            clock: env.clock.clone(),
        },
        ExecutorLimits {
            max_concurrent_runs: 8,
            max_runs_per_server: 8,
            ..ExecutorLimits::default()
        },
    );
    executor.bind(Arc::new(pipeline)).unwrap();
    let mut ctx = env.ctx.clone();
    ctx.executor = Arc::new(executor.clone());
    ctx.connectors = registry;
    ctx.staging = local_staging;
    ctx.destination = destination.clone();
    let reader = Arc::new(
        SqliteIndexReader::new(destination).with_fallback_dir(dir.path().join("tmp-index")),
    );
    let restore = RestoreContext {
        space: None,
        index: reader.clone(),
        archives: Arc::new(arka_infrastructure::connectors::ZipArchiveReader::new()),
        ..env.restore.ctx.clone()
    };
    let bus = register_all(CommandBus::builder_without_transactions(), &ctx).build();
    let queries = register_restore(
        arka_application::queries::register_all(QueryBus::builder(), &ctx),
        &ctx,
        &restore,
    )
    .build();
    Harness {
        env,
        _dir: dir,
        root,
        staging,
        bus,
        queries,
        reader,
        executor,
    }
}

impl Harness {
    async fn server(&self) -> Server {
        let mut server = Server::register(
            ServerId::new(),
            ServerName::new("mac").unwrap(),
            Host::parse("127.0.0.1").unwrap(),
            vec![Access::local()],
            vec![],
            self.env.clock.now(),
        )
        .unwrap();
        server.pull_events();
        self.env.servers.save(&mut server).await.unwrap();
        server
    }

    async fn plan(
        &self,
        server: &Server,
        name: &str,
        root: &Path,
        keep_last: Option<u32>,
    ) -> BackupPlan {
        use arka_domain::tasks::{CronExpr, MisfirePolicy, NewPlan, PlanName, Schedule, Source};
        let retention = keep_last.map_or_else(RetentionPolicy::keep_all, |n| {
            RetentionPolicy::keep_last_n(NonZeroU32::new(n).unwrap())
        });
        let mut plan = BackupPlan::create(
            NewPlan {
                id: arka_domain::shared::PlanId::new(),
                name: PlanName::new(name).unwrap(),
                source: Source::Files {
                    access: AccessKind::Local,
                    root: RemotePath::new(root.to_str().unwrap()).unwrap(),
                    include: vec![],
                    exclude: vec![],
                    follow_symlinks: false,
                    preserve_metadata: true,
                    volume: None,
                    selection: arka_domain::tasks::FileSelectionOptions::default(),
                    docker_volume: None,
                },
                schedule: Schedule::Cron(CronExpr::new("15 3 * * *").unwrap()),
                misfire: MisfirePolicy::RunOnce,
                retention,
                options: BackupOptions::default(),
            },
            server,
            &[],
            self.env.clock.now(),
        )
        .unwrap();
        plan.pull_events();
        arka_application::ports::PlanRepository::save(&*self.env.plans, &mut plan)
            .await
            .unwrap();
        plan
    }

    async fn run(&self, plan: &BackupPlan) -> BackupRun {
        let id = self
            .bus
            .dispatch(RunPlanNow::manual(plan.id()))
            .await
            .unwrap();
        self.wait(id).await
    }

    async fn wait(&self, id: arka_domain::shared::RunId) -> BackupRun {
        let deadline = Instant::now() + Duration::from_secs(120);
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

    fn version_of(&self, run: &BackupRun) -> BackupVersion {
        assert_eq!(run.state(), RunState::Succeeded, "{:?}", run.error());
        self.env.version(run.produced_version().unwrap())
    }

    fn zip(&self, v: &BackupVersion) -> PathBuf {
        self.root.join(v.file().as_str())
    }

    fn sidecar(&self, v: &BackupVersion) -> PathBuf {
        let zip = self.zip(v);
        let name = zip.file_name().unwrap().to_str().unwrap();
        zip.with_file_name(arka_application::ports::index_sidecar_name(name, false))
    }
}

fn shasum(path: &Path) -> String {
    let out = std::process::Command::new("shasum")
        .args(["-a", "256"])
        .arg(path)
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned(),
        // No `shasum` (Windows): the same digest computed here.
        _ => sha2::Sha256::digest(std::fs::read(path).unwrap())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    }
}

fn zip_names(path: &Path) -> Vec<String> {
    let zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    (0..zip.len())
        .map(|i| zip.name_for_index(i).unwrap().unwrap().into_owned())
        .collect::<Vec<_>>()
}

/// Entries in the order they are stored in the zip.
fn zip_order(path: &Path) -> Vec<String> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut entries: Vec<(u64, String)> = (0..zip.len())
        .map(|i| {
            let f = zip.by_index(i).unwrap();
            (f.header_start(), f.name().unwrap().into_owned())
        })
        .collect();
    entries.sort();
    entries.into_iter().map(|(_, n)| n).collect()
}

fn zip_entry(path: &Path, name: &str) -> Vec<u8> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut out = Vec::new();
    zip.by_name(name).unwrap().read_to_end(&mut out).unwrap();
    out
}

async fn open_ro(path: &Path) -> sqlx::SqliteConnection {
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(path)
        .read_only(true);
    sqlx::SqliteConnection::connect_with(&options)
        .await
        .unwrap()
}

fn tree(dir: &Path) {
    std::fs::create_dir_all(dir.join("src/app")).unwrap();
    std::fs::create_dir_all(dir.join("empty")).unwrap();
    std::fs::write(dir.join("config.php"), b"<?php return ['debug' => false];").unwrap();
    std::fs::write(dir.join("src/app/a.php"), b"<?php echo 'a';").unwrap();
    std::fs::write(dir.join("src/b.js"), vec![b'x'; 100_000]).unwrap();
}

// --- Tests ---------------------------------------------------------------------------------

/// The index is the last entry of the zip and its sidecar has the same bytes; every file
/// has its metadata, its SHA-256 (the one `shasum` gives) and its status.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn local_files_get_a_full_index_inside_the_zip_and_next_to_it() {
    let src = tempfile::tempdir().unwrap();
    tree(src.path());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::os::unix::fs::symlink("config.php", src.path().join("link.php")).unwrap();
        std::fs::set_permissions(
            src.path().join("src/app/a.php"),
            std::fs::Permissions::from_mode(0o640),
        )
        .unwrap();
    }
    let h = harness(true);
    let server = h.server().await;
    let plan = h.plan(&server, "web", src.path(), None).await;
    let run = h.run(&plan).await;
    let v = h.version_of(&run);

    let zip = h.zip(&v);
    let order = zip_order(&zip);
    assert_eq!(
        order.last().map(String::as_str),
        Some(".arka/index.sqlite"),
        "{order:?}"
    );
    let sidecar = h.sidecar(&v);
    assert!(sidecar.is_file(), "sidecar next to the zip");
    assert_eq!(
        zip_entry(&zip, ".arka/index.sqlite"),
        std::fs::read(&sidecar).unwrap()
    );

    let mut db = open_ro(&sidecar).await;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(
        version,
        i64::from(arka_application::ports::INDEX_FORMAT_VERSION)
    );
    let (vid, kind, files_sha): (String, String, Option<String>) =
        sqlx::query_as("SELECT version_id, kind, sha256_of_content FROM backup")
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert_eq!(vid, v.id().to_string());
    assert_eq!(kind, "files");
    assert_eq!(files_sha.map(|s| s.len()), Some(64));
    let rows: Vec<(String, String, String, Option<String>, Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT path, kind, status, sha256, mode, mtime, ctime, atime, uid, stored_size FROM files ORDER BY path",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    let row = |p: &str| {
        rows.iter()
            .find(|r| r.0 == p)
            .unwrap_or_else(|| panic!("{p} in {rows:?}"))
    };
    for path in ["config.php", "src/app/a.php", "src/b.js"] {
        let r = row(path);
        assert_eq!(r.1, "file");
        assert_eq!(r.2, "stored");
        assert_eq!(
            r.3.as_deref(),
            Some(shasum(&src.path().join(path)).as_str()),
            "{path}"
        );
        assert!(r.5.is_some(), "mtime of {path}");
        assert!(r.9.is_some_and(|s| s > 0), "stored size of {path}");
        #[cfg(unix)]
        {
            assert!(
                r.6.is_some() && r.7.is_some() && r.8.is_some(),
                "ctime/atime/uid of {path}"
            );
        }
    }
    #[cfg(unix)]
    {
        assert_eq!(row("src/app/a.php").4, Some(0o640));
        let link = row("link.php");
        assert_eq!((link.1.as_str(), link.2.as_str()), ("symlink", "skipped"));
    }
    #[cfg(target_os = "macos")]
    {
        let btime: Option<i64> =
            sqlx::query_scalar("SELECT btime FROM files WHERE path = 'config.php'")
                .fetch_one(&mut db)
                .await
                .unwrap();
        assert!(btime.is_some(), "creation date on macOS");
    }
    assert_eq!(row("empty").1, "dir");
    // 100 KB of 'x' compress very well.
    assert!(row("src/b.js").9.unwrap() < 2000);
    let phases: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM phases")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert!(phases >= 3);
    let log: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM log")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert!(log > 0);
    db.close().await.unwrap();

    // The report and the tree through the queries.
    let report = h
        .queries
        .ask(GetVersionReport {
            version_id: v.id().to_string(),
        })
        .await
        .unwrap();
    assert!(report.has_index);
    assert_eq!(report.summary.kind, SourceKindDto::Files);
    assert_eq!(report.host.as_ref().unwrap().name, "Mac de prueba");
    let tree = report.tree.unwrap();
    assert_eq!(tree.files, 3);
    assert_eq!(tree.largest[0].path, "src/b.js");
    assert!(
        tree.by_type
            .iter()
            .any(|t| t.label == ".php" && t.items == Some(2))
    );
    let files = h
        .queries
        .ask(ListVersionFiles {
            version_id: v.id().to_string(),
            dir: Some("src".into()),
        })
        .await
        .unwrap();
    let names: Vec<(&str, bool, u64)> = files
        .entries
        .iter()
        .map(|e| (e.name.as_str(), e.is_dir, e.files))
        .collect();
    assert_eq!(names, vec![("app", true, 1), ("b.js", false, 1)]);
    let b = files.entries[1].file.as_ref().unwrap();
    assert_eq!(b.status, IndexFileStatusDto::Stored);
    assert_eq!(b.size, 100_000);

    // The restore tree comes from the index: real sizes and dates.
    let contents = h
        .queries
        .ask(GetVersionContents {
            version_id: v.id().to_string(),
            dir: None,
        })
        .await
        .unwrap();
    assert_eq!(contents.total_files, 3);
    let config = contents
        .entries
        .iter()
        .find(|e| e.name == "config.php")
        .unwrap();
    assert!(config.modified_at.is_some());
    assert!(
        !contents.entries.iter().any(|e| e.name == "link.php"),
        "not in the zip"
    );

    // HTML export.
    let html = h
        .queries
        .ask(ExportVersionReport {
            version_id: v.id().to_string(),
        })
        .await
        .unwrap();
    assert!(html.file_name.starts_with("informe-web-") && html.file_name.ends_with(".html"));
    assert!(html.html.starts_with("<!DOCTYPE html>"));
    assert!(html.html.contains("src/app/a.php"));
    assert!(!html.html.contains("<script"), "self-contained, no scripts");

    // Size of the index per file.
    let size = std::fs::metadata(&sidecar).unwrap().len();
    eprintln!("index: {size} bytes for {} entries", rows.len());
    assert!(h.executor.shutdown(Duration::from_secs(5)).await);
}

/// Files that change, vanish or cannot be read keep their row with that status.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreadable_files_keep_their_row_and_a_warning() {
    use std::os::unix::fs::PermissionsExt;
    // Root reads everything: the status cannot be produced.
    if nix_is_root() {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    tree(src.path());
    let secret = src.path().join("secret.key");
    std::fs::write(&secret, b"k").unwrap();
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o000)).unwrap();
    let h = harness(true);
    let server = h.server().await;
    let plan = h.plan(&server, "web", src.path(), None).await;
    let v = h.version_of(&h.run(&plan).await);
    assert_eq!(v.warnings(), 1);
    let found = h
        .reader
        .search(v.file(), &FilePattern::Glob("secret.key".into()), 10)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        found[0].status,
        arka_application::ports::IndexFileStatus::Unreadable
    );
    assert!(found[0].sha256.is_none());
    let report = h.reader.report(v.file()).await.unwrap().unwrap();
    assert_eq!(report.meta.warnings.len(), 1);
    assert_eq!(report.meta.warnings[0].code, "FileUnreadable");
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
}

#[cfg(unix)]
fn nix_is_root() -> bool {
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
}

/// Retention deletes the zip, its `.sha256` and its index; `Cleanup` leaves no orphan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retention_deletes_the_index_with_the_version() {
    let src = tempfile::tempdir().unwrap();
    tree(src.path());
    let h = harness(true);
    let server = h.server().await;
    let plan = h.plan(&server, "web", src.path(), Some(1)).await;
    let first = h.version_of(&h.run(&plan).await);
    assert!(h.sidecar(&first).is_file());
    h.env.clock.advance(SignedDuration::from_hours(1));
    let second = h.version_of(&h.run(&plan).await);
    assert!(!h.zip(&first).exists());
    assert!(
        !h.sidecar(&first).exists(),
        "the index goes with its version"
    );
    let dir = h.zip(&second).parent().unwrap().to_owned();
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    let stem = second
        .file()
        .file_name()
        .trim_end_matches(".zip")
        .to_owned();
    assert_eq!(
        names,
        vec![
            format!("{stem}.index.sqlite"),
            format!("{stem}.zip"),
            format!("{stem}.zip.sha256")
        ]
    );
    assert!(std::fs::read_dir(&h.staging).map_or(true, |mut d| d.next().is_none()));
}

/// A missing sidecar is regenerated from the copy inside the zip.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_sidecar_is_regenerated_from_the_zip() {
    let src = tempfile::tempdir().unwrap();
    tree(src.path());
    let h = harness(true);
    let server = h.server().await;
    let plan = h.plan(&server, "web", src.path(), None).await;
    let v = h.version_of(&h.run(&plan).await);
    let sidecar = h.sidecar(&v);
    let original = std::fs::read(&sidecar).unwrap();
    std::fs::remove_file(&sidecar).unwrap();
    // The search only reads sidecars: nothing to search.
    assert!(
        h.reader
            .search(v.file(), &FilePattern::Contains("config".into()), 5)
            .await
            .unwrap()
            .is_none()
    );
    let report = h
        .queries
        .ask(GetVersionReport {
            version_id: v.id().to_string(),
        })
        .await
        .unwrap();
    assert!(report.has_index);
    assert_eq!(std::fs::read(&sidecar).unwrap(), original, "regenerated");
    assert_eq!(
        h.reader
            .search(v.file(), &FilePattern::Contains("CONFIG".into()), 5)
            .await
            .unwrap()
            .unwrap()
            .len(),
        1
    );
}

/// Versions made before the index: the report has only the summary and the restore tree
/// comes from the zip.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn versions_without_index_still_work() {
    let src = tempfile::tempdir().unwrap();
    tree(src.path());
    let h = harness(false);
    let server = h.server().await;
    let plan = h.plan(&server, "web", src.path(), None).await;
    let v = h.version_of(&h.run(&plan).await);
    assert!(!h.sidecar(&v).exists());
    assert!(
        !zip_names(&h.zip(&v))
            .iter()
            .any(|n| n.starts_with(".arka/"))
    );
    assert!(!h.reader.has_index(v.file()).await.unwrap());
    let report = h
        .queries
        .ask(GetVersionReport {
            version_id: v.id().to_string(),
        })
        .await
        .unwrap();
    assert!(!report.has_index);
    assert!(report.tree.is_none());
    assert_eq!(report.summary.version_id, v.id().to_string());
    let contents = h
        .queries
        .ask(GetVersionContents {
            version_id: v.id().to_string(),
            dir: None,
        })
        .await
        .unwrap();
    assert_eq!(contents.total_files, 3);
    let files = h
        .queries
        .ask(ListVersionFiles {
            version_id: v.id().to_string(),
            dir: None,
        })
        .await
        .unwrap();
    assert!(!files.has_index);
    // Nothing is extracted or regenerated.
    assert!(!h.sidecar(&v).exists());
}

/// SDD §6.3.2: the `.arkaignore` of the source is in the version (and the index records it
/// with what it excluded), an invalid rule is a warning, the report sums it up, and an index
/// of format 1 (without these tables) is still read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ignore_files_are_recorded_in_the_index_and_the_report() {
    let src = tempfile::tempdir().unwrap();
    tree(src.path());
    std::fs::write(src.path().join(".arkaignore"), "cache/\n*.log\nbad[\n").unwrap();
    std::fs::create_dir_all(src.path().join("cache/deep")).unwrap();
    std::fs::write(src.path().join("cache/deep/big.bin"), vec![0u8; 5000]).unwrap();
    std::fs::write(src.path().join("src/debug.log"), b"0123456789").unwrap();
    let h = harness(true);
    let server = h.server().await;
    let plan = h.plan(&server, "web", src.path(), None).await;
    let v = h.version_of(&h.run(&plan).await);
    assert_eq!(v.warnings(), 1, "the invalid rule");
    let names = zip_names(&h.zip(&v));
    assert!(names.iter().any(|n| n == "files/.arkaignore"), "{names:?}");
    assert!(
        !names
            .iter()
            .any(|n| n.contains("cache") || n.ends_with(".log")),
        "{names:?}"
    );

    let sidecar = h.sidecar(&v);
    let mut db = open_ro(&sidecar).await;
    let (files, bytes, dirs): (i64, i64, i64) =
        sqlx::query_as("SELECT ignored_files, ignored_bytes, ignored_dirs FROM backup")
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert_eq!((files, bytes, dirs), (1, 10, 1));
    let (path, sha, rules): (String, Option<String>, String) =
        sqlx::query_as("SELECT path, sha256, rules FROM ignore_files")
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert_eq!(path, ".arkaignore");
    assert_eq!(
        sha.as_deref(),
        Some(shasum(&src.path().join(".arkaignore")).as_str())
    );
    assert_eq!(rules, "cache/\n*.log");
    let codes: Vec<String> = sqlx::query_scalar("SELECT code FROM warnings")
        .fetch_all(&mut db)
        .await
        .unwrap();
    assert_eq!(codes, vec!["IgnoreRuleInvalid".to_owned()]);
    db.close().await.unwrap();

    let report = h
        .queries
        .ask(GetVersionReport {
            version_id: v.id().to_string(),
        })
        .await
        .unwrap();
    let ignore = report.ignore.expect("the ignore files in the report");
    assert_eq!(
        (
            ignore.ignored_files,
            ignore.ignored_bytes,
            ignore.ignored_dirs
        ),
        (1, 10, 1)
    );
    assert_eq!(ignore.files[0].rules, vec!["cache/", "*.log"]);
    let html = h
        .queries
        .ask(ExportVersionReport {
            version_id: v.id().to_string(),
        })
        .await
        .unwrap()
        .html;
    assert!(html.contains("Exclusiones"), "the section of the report");
    assert!(html.contains(
        "1 fichero (10 B) y 1 carpeta excluidos por 1 fichero de exclusión (.arkaignore)"
    ));

    // The same index in format 1 (before ignore files): read without exclusions.
    {
        let options = sqlx::sqlite::SqliteConnectOptions::new().filename(&sidecar);
        let mut rw = sqlx::SqliteConnection::connect_with(&options)
            .await
            .unwrap();
        for sql in [
            "DROP TABLE ignore_files",
            "ALTER TABLE backup DROP COLUMN ignored_files",
            "ALTER TABLE backup DROP COLUMN ignored_bytes",
            "ALTER TABLE backup DROP COLUMN ignored_dirs",
            "PRAGMA user_version = 1",
        ] {
            sqlx::query(sql).execute(&mut rw).await.unwrap();
        }
        rw.close().await.unwrap();
    }
    let report = h
        .queries
        .ask(GetVersionReport {
            version_id: v.id().to_string(),
        })
        .await
        .unwrap();
    assert_eq!(report.format_version, Some(1));
    assert!(report.ignore.is_none());
    assert_eq!(report.tree.unwrap().files, 4);
}

/// The comparison by SHA-256 and the search across versions.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compare_and_search_two_versions() {
    let src = tempfile::tempdir().unwrap();
    tree(src.path());
    let h = harness(true);
    let server = h.server().await;
    let plan = h.plan(&server, "web", src.path(), None).await;
    let a = h.version_of(&h.run(&plan).await);
    // Same size, different content; one added, one removed.
    std::fs::write(
        src.path().join("config.php"),
        b"<?php return ['debug' =>  true];",
    )
    .unwrap();
    std::fs::write(src.path().join("new.txt"), b"hola").unwrap();
    std::fs::remove_file(src.path().join("src/app/a.php")).unwrap();
    h.env.clock.advance(SignedDuration::from_hours(1));
    let b = h.version_of(&h.run(&plan).await);

    let c = h
        .reader
        .compare(a.file(), b.file(), None, PageRequest::first(50))
        .await
        .unwrap()
        .unwrap();
    assert_eq!((c.added, c.removed, c.modified, c.unchanged), (1, 1, 1, 1));
    assert_eq!(c.added_bytes, 4);
    let paths: Vec<(&str, FileChange)> = c
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.change))
        .collect();
    assert_eq!(
        paths,
        vec![
            ("config.php", FileChange::Modified),
            ("new.txt", FileChange::Added),
            ("src/app/a.php", FileChange::Removed)
        ]
    );
    // Through the query, given in any order, paged and filtered.
    let dto = h
        .queries
        .ask(CompareVersions {
            a: b.id().to_string(),
            b: a.id().to_string(),
            change: Some(FileChangeDto::Added),
            page: PageRequest::first(10),
        })
        .await
        .unwrap();
    assert!(dto.comparable);
    assert_eq!(dto.a.version_id, a.id().to_string(), "the older is a");
    assert_eq!(dto.files.total, 1);
    assert_eq!(dto.files.items[0].path, "new.txt");
    assert_eq!(dto.modified, 1);

    let in_a = h
        .reader
        .search(a.file(), &FilePattern::Glob("config.php".into()), 10)
        .await
        .unwrap()
        .unwrap();
    let in_b = h
        .reader
        .search(b.file(), &FilePattern::Glob("**/*.php".into()), 10)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(in_a.len(), 1);
    assert_eq!(in_b.len(), 1, "a.php was removed");
    assert_ne!(in_a[0].sha256, in_b[0].sha256, "the fingerprint changed");
    // Listing the root of the report shows every entry.
    let root = h
        .reader
        .list_dir(b.file(), "", DirScope::All)
        .await
        .unwrap()
        .unwrap();
    assert!(root.iter().any(|e| e.name == "new.txt"));
}

/// Several copies at the same time (multithreaded runtime): every index holds only the
/// files of its own version.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_copies_never_mix_their_indexes() {
    const COPIES: usize = 6;
    let h = Arc::new(harness(true));
    let server = h.server().await;
    let mut sources = Vec::new();
    let mut plans = Vec::new();
    for i in 0..COPIES {
        let src = tempfile::tempdir().unwrap();
        for f in 0..40 {
            std::fs::create_dir_all(src.path().join(format!("d{}", f % 4))).unwrap();
            std::fs::write(
                src.path().join(format!("d{}/plan{i}-file{f}.txt", f % 4)),
                format!("plan {i} file {f}").repeat(50 + i * 10),
            )
            .unwrap();
        }
        plans.push(h.plan(&server, &format!("p{i}"), src.path(), None).await);
        sources.push(src);
    }
    let mut runs = Vec::new();
    for plan in &plans {
        runs.push(h.bus.dispatch(RunPlanNow::manual(plan.id())).await.unwrap());
    }
    let mut tasks = Vec::new();
    for (i, id) in runs.into_iter().enumerate() {
        let h = h.clone();
        tasks.push(tokio::spawn(async move { (i, h.wait(id).await) }));
    }
    for task in tasks {
        let (i, run) = task.await.unwrap();
        let v = h.version_of(&run);
        let mut db = open_ro(&h.sidecar(&v)).await;
        let paths: Vec<String> = sqlx::query_scalar("SELECT path FROM files WHERE kind = 'file'")
            .fetch_all(&mut db)
            .await
            .unwrap();
        assert_eq!(paths.len(), 40, "plan {i}");
        assert!(
            paths.iter().all(|p| p.contains(&format!("/plan{i}-"))),
            "plan {i} got {paths:?}"
        );
        let vid: String = sqlx::query_scalar("SELECT version_id FROM backup")
            .fetch_one(&mut db)
            .await
            .unwrap();
        assert_eq!(vid, v.id().to_string());
        for p in paths.iter().take(3) {
            let sha: String = sqlx::query_scalar("SELECT sha256 FROM files WHERE path = ?")
                .bind(p)
                .fetch_one(&mut db)
                .await
                .unwrap();
            assert_eq!(sha, shasum(&sources[i].path().join(p)));
        }
    }
}

/// Bytes per file of the sidecar with many files (the SDD estimates ~150).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn index_size_per_file() {
    let src = tempfile::tempdir().unwrap();
    for d in 0..20 {
        let dir = src.path().join(format!("modules/pkg-{d:02}/src"));
        std::fs::create_dir_all(&dir).unwrap();
        for f in 0..100 {
            std::fs::write(
                dir.join(format!("component_{f:03}.ts")),
                format!("export const n = {f};"),
            )
            .unwrap();
        }
    }
    let h = harness(true);
    let server = h.server().await;
    let plan = h.plan(&server, "big", src.path(), None).await;
    let v = h.version_of(&h.run(&plan).await);
    let size = std::fs::metadata(h.sidecar(&v)).unwrap().len();
    let entries = 2000 + 60;
    let per_file = size / entries;
    eprintln!("index of {entries} entries: {size} bytes = {per_file} bytes per entry");
    assert!(per_file < 400, "{per_file} bytes per entry");
    let in_zip = {
        let zip = zip::ZipArchive::new(std::fs::File::open(h.zip(&v)).unwrap()).unwrap();
        let idx = zip.index_for_name(".arka/index.sqlite").unwrap();
        let mut zip = zip;
        zip.by_index(idx).unwrap().compressed_size()
    };
    eprintln!(
        "inside the zip: {in_zip} bytes ({} per entry)",
        in_zip / entries
    );
    let destination: &dyn DestinationStore = &*h.env.store;
    let _ = destination;
}
