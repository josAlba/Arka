//! The transfer queue of the file explorer on the multi-thread runtime, over this computer's
//! `RemoteFs` (a temporary folder plays the server): uploads with the three conflict choices,
//! downloads that never overwrite, deletions, automatic retries of transient errors, resuming
//! after a failure, cancellation, the 2-per-server limit and the power assertion.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use arka_application::dto::ActivityCategory;
use arka_application::files::dto::{FsConflictChoiceDto, FsTransferDto, FsTransferStateDto};
use arka_application::files::ports::{
    ByteRange, Precondition, RemoteFs, RemoteFsRegistry, RemoveStats, TransferJob, TransferQueue,
    UploadItem,
};
use arka_application::ops::testing::RecordingActivity;
use arka_application::ports::{
    ConnectorError, ConnectorErrorKind, EntryMeta, RemoteEntry, RemoteStat, ResolvedAccess,
    TransferContext,
};
use arka_application::testing::{FakePowerGuard, FixedClock};
use arka_domain::inventory::{Access, AccessKind, Host};
use arka_domain::shared::ServerId;
use arka_domain::tasks::RemotePath;
use arka_infrastructure::connectors::LocalConnector;
use arka_infrastructure::files::{QueueConfig, TokioTransferQueue};
use async_trait::async_trait;
use futures::io::AsyncRead;

/// This computer's `RemoteFs`, with injected failures, a delay per write and a count of the
/// writes running at once.
#[derive(Default)]
struct Probe {
    fail_transient: AtomicU32,
    fail_permanent_at: AtomicU32,
    writes: AtomicU32,
    running: AtomicUsize,
    max_running: AtomicUsize,
    delay_ms: AtomicU32,
}

struct Flaky(Arc<Probe>);

#[async_trait]
impl RemoteFs for Flaky {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Local
    }
    async fn home(&self, c: &ResolvedAccess) -> Result<RemotePath, ConnectorError> {
        LocalConnector.home(c).await
    }
    async fn list(
        &self,
        c: &ResolvedAccess,
        d: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError> {
        RemoteFs::list(&LocalConnector, c, d).await
    }
    async fn stat(
        &self,
        c: &ResolvedAccess,
        p: &RemotePath,
    ) -> Result<Option<RemoteStat>, ConnectorError> {
        RemoteFs::stat(&LocalConnector, c, p).await
    }
    async fn read(
        &self,
        c: &ResolvedAccess,
        p: &RemotePath,
        r: Option<ByteRange>,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError> {
        RemoteFs::read(&LocalConnector, c, p, r).await
    }
    async fn write_atomic(
        &self,
        c: &ResolvedAccess,
        p: &RemotePath,
        m: &EntryMeta,
        d: Box<dyn AsyncRead + Unpin + Send>,
        e: Precondition,
        ctx: &TransferContext,
    ) -> Result<RemoteStat, ConnectorError> {
        let n = self.0.writes.fetch_add(1, Ordering::SeqCst) + 1;
        if self.0.fail_permanent_at.load(Ordering::SeqCst) == n {
            return Err(ConnectorError::new(
                ConnectorErrorKind::PermissionDenied,
                "injected",
            ));
        }
        if self
            .0
            .fail_transient
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |v| v.checked_sub(1))
            .is_ok()
        {
            return Err(ConnectorError::new(
                ConnectorErrorKind::Network,
                "injected reset",
            ));
        }
        let now = self.0.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.0.max_running.fetch_max(now, Ordering::SeqCst);
        let delay = u64::from(self.0.delay_ms.load(Ordering::SeqCst));
        let res = tokio::select! {
            () = ctx.cancel.cancelled() => Err(ConnectorError::cancelled()),
            () = tokio::time::sleep(Duration::from_millis(delay)) => {
                RemoteFs::write_atomic(&LocalConnector, c, p, m, d, e, ctx).await
            }
        };
        self.0.running.fetch_sub(1, Ordering::SeqCst);
        res
    }
    async fn create_dir(&self, c: &ResolvedAccess, p: &RemotePath) -> Result<(), ConnectorError> {
        RemoteFs::create_dir(&LocalConnector, c, p).await
    }
    async fn rename(
        &self,
        c: &ResolvedAccess,
        f: &RemotePath,
        t: &RemotePath,
        o: bool,
    ) -> Result<(), ConnectorError> {
        RemoteFs::rename(&LocalConnector, c, f, t, o).await
    }
    async fn remove(
        &self,
        c: &ResolvedAccess,
        p: &RemotePath,
        r: bool,
        ctx: &TransferContext,
    ) -> Result<RemoveStats, ConnectorError> {
        RemoteFs::remove(&LocalConnector, c, p, r, ctx).await
    }
}

struct World {
    _dir: tempfile::TempDir,
    server: std::path::PathBuf,
    desktop: std::path::PathBuf,
    downloads: std::path::PathBuf,
    probe: Arc<Probe>,
    power: Arc<FakePowerGuard>,
    activity: Arc<RecordingActivity>,
    queue: TokioTransferQueue,
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let server = dir.path().join("server");
    let desktop = dir.path().join("desktop");
    let downloads = dir.path().join("downloads");
    for d in [&server, &desktop, &downloads] {
        std::fs::create_dir_all(d).unwrap();
    }
    let probe = Arc::new(Probe::default());
    let power = Arc::new(FakePowerGuard::default());
    let activity = Arc::new(RecordingActivity::default());
    let queue = TokioTransferQueue::new(
        Arc::new(RemoteFsRegistry::new().with(Arc::new(Flaky(probe.clone())))),
        activity.clone(),
        Arc::new(FixedClock::default()),
        power.clone(),
        QueueConfig {
            per_server: 2,
            attempts: 3,
            backoff: Duration::from_millis(10),
        },
    );
    World {
        _dir: dir,
        server,
        desktop,
        downloads,
        probe,
        power,
        activity,
        queue,
    }
}

fn conn(server: ServerId) -> ResolvedAccess {
    ResolvedAccess::new(
        server,
        Host::localhost(),
        Access::local(),
        Duration::from_secs(5),
        vec![],
    )
}

fn rp(path: &Path) -> RemotePath {
    RemotePath::new(path.to_str().unwrap()).unwrap()
}

fn upload(w: &World, server: ServerId, local: &Path, conflict: FsConflictChoiceDto) -> String {
    let target = rp(&w.server.join(local.file_name().unwrap()));
    w.queue.enqueue(
        "web-01",
        TransferJob::Upload {
            conn: conn(server),
            item: UploadItem {
                local: local.to_path_buf(),
                target,
                conflict,
            },
        },
    )
}

async fn wait(w: &World, id: &str) -> FsTransferDto {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let job = w.queue.list().into_iter().find(|t| t.id == id).unwrap();
        if job.state.is_finished() {
            return job;
        }
        assert!(
            Instant::now() < deadline,
            "job {id} never finished: {job:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn tree(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = walk(root, root);
    out.sort();
    out
}

fn walk(root: &Path, dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        let rel = e
            .path()
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if e.file_type().unwrap().is_dir() {
            out.push(format!("{rel}/"));
            out.extend(walk(root, &e.path()));
        } else {
            out.push(rel);
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn uploads_apply_the_conflict_choices() {
    let w = world();
    let server = ServerId::new();
    std::fs::write(w.server.join("index.php"), b"old").unwrap();
    std::fs::write(w.desktop.join("index.php"), b"new").unwrap();
    std::fs::create_dir_all(w.desktop.join("fotos/2026")).unwrap();
    std::fs::write(w.desktop.join("fotos/a.jpg"), b"aaaa").unwrap();
    std::fs::write(w.desktop.join("fotos/2026/b.jpg"), b"bb").unwrap();

    let skip = upload(
        &w,
        server,
        &w.desktop.join("index.php"),
        FsConflictChoiceDto::Skip,
    );
    assert_eq!(wait(&w, &skip).await.state, FsTransferStateDto::Succeeded);
    assert_eq!(std::fs::read(w.server.join("index.php")).unwrap(), b"old");
    let both = upload(
        &w,
        server,
        &w.desktop.join("index.php"),
        FsConflictChoiceDto::KeepBoth,
    );
    let done = wait(&w, &both).await;
    assert!(done.to.ends_with("index (1).php"), "{done:?}");
    assert_eq!(
        std::fs::read(w.server.join("index (1).php")).unwrap(),
        b"new"
    );
    let over = upload(
        &w,
        server,
        &w.desktop.join("index.php"),
        FsConflictChoiceDto::Overwrite,
    );
    wait(&w, &over).await;
    assert_eq!(std::fs::read(w.server.join("index.php")).unwrap(), b"new");

    let folder = upload(
        &w,
        server,
        &w.desktop.join("fotos"),
        FsConflictChoiceDto::Overwrite,
    );
    let done = wait(&w, &folder).await;
    assert_eq!(
        (done.bytes_done, done.bytes_total, done.items_total),
        (6, Some(6), Some(2))
    );
    assert_eq!(
        tree(&w.server),
        vec![
            "fotos/",
            "fotos/2026/",
            "fotos/2026/b.jpg",
            "fotos/a.jpg",
            "index (1).php",
            "index.php"
        ]
    );
    // The same folder again with "Conservar ambos": a second copy next to it.
    let again = upload(
        &w,
        server,
        &w.desktop.join("fotos"),
        FsConflictChoiceDto::KeepBoth,
    );
    wait(&w, &again).await;
    assert!(w.server.join("fotos (1)/2026/b.jpg").exists());
    // Audit: uploads (not the skipped one), path and size, never the content.
    let messages = w.activity.messages();
    assert_eq!(
        w.activity
            .keys()
            .iter()
            .filter(|k| **k == "files.uploaded")
            .count(),
        4,
        "{messages:?}"
    );
    assert!(messages.iter().all(|m| !m.contains("aaaa")));
    assert_eq!(w.power.active(), 0);
    assert!(w.power.holds() >= 1);
    let _ = ActivityCategory::Files;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_never_overwrite_and_deletions_are_recorded() {
    let w = world();
    let server = ServerId::new();
    std::fs::create_dir_all(w.server.join("site/css")).unwrap();
    std::fs::write(w.server.join("site/index.html"), b"<h1>").unwrap();
    std::fs::write(w.server.join("site/css/a.css"), b"body{}").unwrap();
    let download = || {
        w.queue.enqueue(
            "web-01",
            TransferJob::Download {
                conn: conn(server),
                source: rp(&w.server.join("site")),
                local_dir: w.downloads.clone(),
            },
        )
    };
    let first = download();
    assert_eq!(wait(&w, &first).await.state, FsTransferStateDto::Succeeded);
    let second = download();
    wait(&w, &second).await;
    assert_eq!(
        tree(&w.downloads),
        vec![
            "site (1)/",
            "site (1)/css/",
            "site (1)/css/a.css",
            "site (1)/index.html",
            "site/",
            "site/css/",
            "site/css/a.css",
            "site/index.html"
        ]
    );
    let delete = w.queue.enqueue(
        "web-01",
        TransferJob::Delete {
            conn: conn(server),
            paths: vec![rp(&w.server.join("site"))],
        },
    );
    let done = wait(&w, &delete).await;
    assert_eq!(done.state, FsTransferStateDto::Succeeded);
    assert!(!w.server.join("site").exists());
    assert_eq!(w.activity.keys(), vec!["files.deleted"]);
    assert!(
        w.activity.messages()[0].contains("2 ficheros y 2 carpetas"),
        "{:?}",
        w.activity.messages()
    );
    // Forgetting the finished jobs.
    w.queue.clear_finished();
    assert!(w.queue.list().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transient_errors_are_retried_and_failures_resume() {
    let w = world();
    let server = ServerId::new();
    std::fs::create_dir_all(w.desktop.join("docs")).unwrap();
    for i in 0..4 {
        std::fs::write(w.desktop.join(format!("docs/{i}.txt")), format!("doc {i}")).unwrap();
    }
    // Two network resets: retried with backoff, one job, three attempts.
    w.probe.fail_transient.store(2, Ordering::SeqCst);
    let id = upload(
        &w,
        server,
        &w.desktop.join("docs"),
        FsConflictChoiceDto::Overwrite,
    );
    let done = wait(&w, &id).await;
    assert_eq!(
        (done.state, done.attempts),
        (FsTransferStateDto::Succeeded, 3),
        "{done:?}"
    );
    assert_eq!(tree(&w.server).len(), 5);

    // A permanent error on the third file: it fails; "Reintentar" resumes with the rest.
    std::fs::remove_dir_all(w.server.join("docs")).unwrap();
    let before = w.probe.writes.load(Ordering::SeqCst);
    w.probe
        .fail_permanent_at
        .store(before + 3, Ordering::SeqCst);
    let id = upload(
        &w,
        server,
        &w.desktop.join("docs"),
        FsConflictChoiceDto::Overwrite,
    );
    let failed = wait(&w, &id).await;
    assert_eq!(failed.state, FsTransferStateDto::Failed);
    assert!(!failed.transient);
    assert_eq!(failed.items_done, 2);
    w.queue.retry(&id).unwrap();
    let done = wait(&w, &id).await;
    assert_eq!(done.state, FsTransferStateDto::Succeeded);
    // 2 before the failure + the failed one + the 2 left: nothing written twice.
    assert_eq!(w.probe.writes.load(Ordering::SeqCst) - before, 5);
    assert_eq!(tree(&w.server).len(), 5);
    assert!(
        w.queue.retry(&id).is_err(),
        "only failed or cancelled jobs are retried"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancellation_leaves_nothing_half_written() {
    let w = world();
    let server = ServerId::new();
    std::fs::write(w.desktop.join("big.bin"), vec![7u8; 1 << 20]).unwrap();
    w.probe.delay_ms.store(5_000, Ordering::SeqCst);
    let id = upload(
        &w,
        server,
        &w.desktop.join("big.bin"),
        FsConflictChoiceDto::Overwrite,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while w.probe.running.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        w.power.active(),
        1,
        "a running transfer keeps the Mac awake"
    );
    assert!(w.queue.cancel(&id));
    let done = wait(&w, &id).await;
    assert_eq!(done.state, FsTransferStateDto::Cancelled);
    assert!(tree(&w.server).is_empty(), "{:?}", tree(&w.server));
    assert!(!w.queue.cancel(&id));
    assert_eq!(w.power.active(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_jobs_at_a_time_per_server() {
    let w = world();
    let (web, db) = (ServerId::new(), ServerId::new());
    for i in 0..6 {
        std::fs::write(w.desktop.join(format!("f{i}.txt")), b"x").unwrap();
    }
    w.probe.delay_ms.store(80, Ordering::SeqCst);
    let started = Instant::now();
    let ids: Vec<String> = (0..6)
        .map(|i| {
            upload(
                &w,
                if i < 4 { web } else { db },
                &w.desktop.join(format!("f{i}.txt")),
                FsConflictChoiceDto::Overwrite,
            )
        })
        .collect();
    for id in &ids {
        assert_eq!(wait(&w, id).await.state, FsTransferStateDto::Succeeded);
    }
    // web-01: 4 jobs, 2 at a time; the other server ran alongside (never more than 2 + 2).
    let max = w.probe.max_running.load(Ordering::SeqCst);
    assert!((3..=4).contains(&max), "max running {max}");
    assert!(started.elapsed() >= Duration::from_millis(160));
}
