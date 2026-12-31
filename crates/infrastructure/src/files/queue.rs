//! The transfer queue of the file explorer (SDD §14.12): uploads, downloads and deletions in
//! the background.
//!
//! - **Its own semaphore** per server (2 jobs at a time by default), never the backups' one:
//!   a transfer does not wait for a backup of the same server, nor slows its slot.
//! - A **power assertion** is held while any job runs.
//! - **Progress** (bytes, items, speed and ETA) is kept per job; every change bumps a
//!   version the app turns into `files://transfers`.
//! - **Retries**: a transient error (network, timeout) is retried with backoff (3 attempts);
//!   "Reintentar" queues a failed or cancelled job again and it **resumes** where it stopped
//!   (the files already done are not written twice).
//! - **Cancellation** between files and inside each write: a file being written is discarded
//!   (the writes are atomic), what was already done stays.
//! - Uploads and deletions are recorded in the activity log (category `files`): path and
//!   size, never the content.

use arka_time::Timestamp;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use arka_application::dto::{ActivityLevel, EntryKind, timestamp};
use arka_application::error::AppError;
use arka_application::files::audit;
use arka_application::files::dto::{
    FsConflictChoiceDto, FsTransferDto, FsTransferKindDto, FsTransferStateDto,
};
use arka_application::files::ports::{
    Precondition, RemoteFs, RemoteFsRegistry, TransferJob, TransferQueue, UploadItem,
};
use arka_application::files::support::{file_name, join, keep_both_name, parent};
use arka_application::format;
use arka_application::ops::ports::ActivityRecorder;
use arka_application::ports::{
    Clock, ConnectorError, ConnectorErrorKind, EntryMeta, PowerAssertion, PowerGuard,
    ResolvedAccess, TransferContext,
};
use arka_dedup::local_name;
use arka_domain::shared::{ByteSize, ServerId};
use arka_domain::tasks::RemotePath;
use arka_engines::local_write::{self, WriteMeta};
use tokio::sync::{Semaphore, watch};
use tokio_util::sync::CancellationToken;

use super::local::walk;
use crate::connectors::compat::{FuturesRead, TokioRead};
use crate::connectors::{map_engine_error, map_io_error};

/// Limits of the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueConfig {
    /// Jobs at a time per server.
    pub per_server: usize,
    /// Attempts of a job with transient errors (the first included).
    pub attempts: u32,
    /// Wait before the first retry (doubles each time).
    pub backoff: Duration,
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            per_server: 2,
            attempts: 3,
            backoff: Duration::from_secs(1),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Entry {
    dto: FsTransferDto,
    server: ServerId,
    job: TransferJob,
    cancel: CancellationToken,
    /// Relative paths already done (resume after a retry).
    done: HashSet<String>,
    /// Bytes of the items in `done`.
    done_bytes: u64,
    /// Where an upload or download really wrote its top-level item ("Conservar ambos").
    resolved: Option<String>,
    started: Option<Instant>,
}

struct Inner {
    fs: Arc<RemoteFsRegistry>,
    activity: Arc<dyn ActivityRecorder>,
    clock: Arc<dyn Clock>,
    power: Arc<dyn PowerGuard>,
    config: QueueConfig,
    entries: Mutex<Vec<Entry>>,
    semaphores: Mutex<HashMap<ServerId, Arc<Semaphore>>>,
    /// Held while any job runs.
    awake: Mutex<(usize, Option<PowerAssertion>)>,
    version: watch::Sender<u64>,
    seq: AtomicU64,
}

/// The queue (cheap to clone).
#[derive(Clone)]
pub struct TokioTransferQueue {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for TokioTransferQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokioTransferQueue")
            .field("jobs", &lock(&self.inner.entries).len())
            .finish_non_exhaustive()
    }
}

impl TokioTransferQueue {
    #[must_use]
    pub fn new(
        fs: Arc<RemoteFsRegistry>,
        activity: Arc<dyn ActivityRecorder>,
        clock: Arc<dyn Clock>,
        power: Arc<dyn PowerGuard>,
        config: QueueConfig,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                fs,
                activity,
                clock,
                power,
                config,
                entries: Mutex::new(Vec::new()),
                semaphores: Mutex::new(HashMap::new()),
                awake: Mutex::new((0, None)),
                version: watch::channel(0).0,
                seq: AtomicU64::new(0),
            }),
        }
    }

    /// Bumped by every change of the list (the `files://transfers` sampler waits on it).
    #[must_use]
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.inner.version.subscribe()
    }

    /// Jobs running right now.
    #[must_use]
    pub fn active(&self) -> usize {
        lock(&self.inner.awake).0
    }

    /// Shutdown: cancels every job.
    pub fn cancel_all(&self) {
        for e in lock(&self.inner.entries).iter() {
            e.cancel.cancel();
        }
    }

    fn spawn(&self, id: String) {
        let inner = Arc::clone(&self.inner);
        tokio::spawn(async move { inner.run(&id).await });
    }
}

const fn server_of(job: &TransferJob) -> &ResolvedAccess {
    match job {
        TransferJob::Upload { conn, .. }
        | TransferJob::Download { conn, .. }
        | TransferJob::Delete { conn, .. } => conn,
    }
}

fn describe(job: &TransferJob) -> (FsTransferKindDto, String, String, String) {
    match job {
        TransferJob::Upload { item, .. } => (
            FsTransferKindDto::Upload,
            file_name(&item.target).to_owned(),
            item.local.display().to_string(),
            item.target.to_string(),
        ),
        TransferJob::Download {
            source, local_dir, ..
        } => (
            FsTransferKindDto::Download,
            file_name(source).to_owned(),
            source.to_string(),
            local_dir.display().to_string(),
        ),
        TransferJob::Delete { paths, .. } => (
            FsTransferKindDto::Delete,
            match paths.as_slice() {
                [one] => file_name(one).to_owned(),
                many => format!("{} elementos", many.len()),
            },
            paths
                .first()
                .and_then(parent)
                .map_or_else(String::new, |p| p.to_string()),
            String::new(),
        ),
    }
}

impl TransferQueue for TokioTransferQueue {
    fn enqueue(&self, server_name: &str, job: TransferJob) -> String {
        let n = self.inner.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let id = format!("tr-{n}");
        let (kind, label, from, to) = describe(&job);
        let server = server_of(&job).server_id;
        let dto = FsTransferDto {
            id: id.clone(),
            server_id: server.to_string(),
            server_name: server_name.to_owned(),
            kind,
            label,
            from,
            to,
            state: FsTransferStateDto::Queued,
            bytes_done: 0,
            bytes_total: None,
            items_done: 0,
            items_total: None,
            throughput_bps: 0,
            eta_s: None,
            current_item: None,
            error: None,
            transient: false,
            attempts: 0,
            created_at: timestamp(self.inner.clock.now()),
            finished_at: None,
        };
        lock(&self.inner.entries).push(Entry {
            dto,
            server,
            job,
            cancel: CancellationToken::new(),
            done: HashSet::new(),
            done_bytes: 0,
            resolved: None,
            started: None,
        });
        self.inner.bump();
        self.spawn(id.clone());
        id
    }

    fn list(&self) -> Vec<FsTransferDto> {
        let mut out: Vec<FsTransferDto> = lock(&self.inner.entries)
            .iter()
            .map(|e| e.dto.clone())
            .collect();
        let rank = |s: FsTransferStateDto| match s {
            FsTransferStateDto::Running => 0,
            FsTransferStateDto::Queued => 1,
            _ => 2,
        };
        // Stable: running and queued in arrival order, finished ones newest first.
        out.sort_by(|a, b| {
            rank(a.state).cmp(&rank(b.state)).then_with(|| {
                if rank(a.state) == 2 {
                    b.finished_at.cmp(&a.finished_at)
                } else {
                    std::cmp::Ordering::Equal
                }
            })
        });
        out
    }

    fn cancel(&self, id: &str) -> bool {
        let entries = lock(&self.inner.entries);
        match entries.iter().find(|e| e.dto.id == id) {
            Some(e) if !e.dto.state.is_finished() => {
                e.cancel.cancel();
                true
            }
            _ => false,
        }
    }

    fn retry(&self, id: &str) -> Result<(), AppError> {
        {
            let mut entries = lock(&self.inner.entries);
            let entry = entries
                .iter_mut()
                .find(|e| e.dto.id == id)
                .ok_or_else(|| AppError::not_found("transfer", id))?;
            if !matches!(
                entry.dto.state,
                FsTransferStateDto::Failed | FsTransferStateDto::Cancelled
            ) {
                return Err(arka_domain::DomainError::InvalidValue {
                    field: "transfer",
                    reason: "only a failed or cancelled transfer can be retried".into(),
                }
                .into());
            }
            entry.cancel = CancellationToken::new();
            entry.dto.state = FsTransferStateDto::Queued;
            entry.dto.error = None;
            entry.dto.transient = false;
            entry.dto.finished_at = None;
        }
        self.inner.bump();
        self.spawn(id.to_owned());
        Ok(())
    }

    fn clear_finished(&self) {
        lock(&self.inner.entries).retain(|e| !e.dto.state.is_finished());
        self.inner.bump();
    }
}

/// What a job did (for the activity log).
#[derive(Debug, Default, Clone, Copy)]
struct Totals {
    files: u64,
    dirs: u64,
    bytes: u64,
    skipped: u64,
}

impl Inner {
    fn bump(&self) {
        self.version.send_modify(|v| *v += 1);
    }

    fn update(&self, id: &str, f: impl FnOnce(&mut Entry)) {
        if let Some(e) = lock(&self.entries).iter_mut().find(|e| e.dto.id == id) {
            f(e);
        }
        self.bump();
    }

    fn semaphore(&self, server: ServerId) -> Arc<Semaphore> {
        Arc::clone(
            lock(&self.semaphores)
                .entry(server)
                .or_insert_with(|| Arc::new(Semaphore::new(self.config.per_server.max(1)))),
        )
    }

    fn wake(&self) {
        let mut awake = lock(&self.awake);
        awake.0 += 1;
        if awake.1.is_none() {
            awake.1 = Some(self.power.hold("Arka: transferencias de ficheros"));
        }
    }

    fn sleep(&self) {
        let mut awake = lock(&self.awake);
        awake.0 = awake.0.saturating_sub(1);
        if awake.0 == 0 {
            awake.1 = None;
        }
    }

    async fn run(self: &Arc<Self>, id: &str) {
        let Some((server, cancel)) = lock(&self.entries)
            .iter()
            .find(|e| e.dto.id == id)
            .map(|e| (e.server, e.cancel.clone()))
        else {
            return;
        };
        let semaphore = self.semaphore(server);
        let permit = tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            p = semaphore.acquire_owned() => p.ok(),
        };
        let Some(_permit) = permit else {
            self.finish(id, Err(ConnectorError::cancelled()));
            return;
        };
        self.wake();
        self.update(id, |e| {
            e.dto.state = FsTransferStateDto::Running;
            e.started = Some(Instant::now());
        });
        let mut attempt = 0;
        let result = loop {
            attempt += 1;
            self.update(id, |e| {
                e.dto.attempts += 1;
                e.dto.error = None;
            });
            let result = self.execute(id, &cancel).await;
            match result {
                Err(e) if e.is_transient() && attempt < self.config.attempts => {
                    let wait = self.config.backoff * 2u32.saturating_pow(attempt - 1);
                    tracing::info!(transfer = id, attempt, error = %e, "transfer retried");
                    self.update(id, |entry| {
                        entry.dto.error = Some(e.message.clone());
                        entry.dto.transient = true;
                    });
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => break Err(ConnectorError::cancelled()),
                        () = tokio::time::sleep(wait) => {}
                    }
                }
                other => break other,
            }
        };
        self.sleep();
        self.finish(id, result);
    }

    fn finish(self: &Arc<Self>, id: &str, result: Result<Totals, ConnectorError>) {
        let now = self.clock.now();
        let mut audit_entry = None;
        self.update(id, |e| {
            e.dto.finished_at = Some(timestamp(now));
            e.dto.throughput_bps = 0;
            e.dto.eta_s = None;
            e.dto.current_item = None;
            match &result {
                Ok(totals) => {
                    e.dto.state = FsTransferStateDto::Succeeded;
                    e.dto.transient = false;
                    audit_entry = message(e, totals);
                }
                Err(err) if err.is_cancelled() => e.dto.state = FsTransferStateDto::Cancelled,
                Err(err) => {
                    e.dto.state = FsTransferStateDto::Failed;
                    e.dto.transient = err.is_transient();
                    e.dto.error = Some(err.message.clone());
                }
            }
        });
        if let Some((key, text)) = audit_entry {
            let inner = Arc::clone(self);
            tokio::spawn(async move {
                audit(&*inner.activity, now, ActivityLevel::Info, key, text).await;
            });
        }
    }

    /// Reports the running totals of a job (`base` = bytes of the items already done).
    fn progress(&self, id: &str, base: u64, current: u64, item: Option<&str>) {
        self.update(id, |e| {
            let done = base + current;
            e.dto.bytes_done = done;
            if let Some(item) = item {
                e.dto.current_item = Some(item.to_owned());
            }
            if let Some(started) = e.started {
                let secs = started.elapsed().as_secs_f64();
                if secs > 0.2 {
                    #[allow(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        clippy::cast_precision_loss
                    )]
                    let bps = (done.saturating_sub(e.done_bytes.min(done)) as f64 / secs) as u64;
                    e.dto.throughput_bps = bps;
                    e.dto.eta_s = e
                        .dto
                        .bytes_total
                        .filter(|_| bps > 0)
                        .map(|total| total.saturating_sub(done) / bps.max(1));
                }
            }
        });
    }

    async fn execute(
        self: &Arc<Self>,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Totals, ConnectorError> {
        let job = lock(&self.entries)
            .iter()
            .find(|e| e.dto.id == id)
            .map(|e| e.job.clone())
            .ok_or_else(|| ConnectorError::new(ConnectorErrorKind::Internal, "unknown job"))?;
        let fs = self.fs.get(server_of(&job).kind())?;
        match &job {
            TransferJob::Upload { conn, item } => self.upload(id, &*fs, conn, item, cancel).await,
            TransferJob::Download {
                conn,
                source,
                local_dir,
            } => {
                self.download(id, &*fs, conn, source, local_dir, cancel)
                    .await
            }
            TransferJob::Delete { conn, paths } => self.delete(id, &*fs, conn, paths, cancel).await,
        }
    }

    fn is_done(&self, id: &str, relative: &str) -> bool {
        lock(&self.entries)
            .iter()
            .find(|e| e.dto.id == id)
            .is_some_and(|e| e.done.contains(relative))
    }

    fn mark_done(&self, id: &str, relative: &str, bytes: u64) {
        self.update(id, |e| {
            if e.done.insert(relative.to_owned()) {
                e.done_bytes += bytes;
                e.dto.items_done = e.done.len() as u64;
            }
        });
    }

    fn done_bytes(&self, id: &str) -> u64 {
        lock(&self.entries)
            .iter()
            .find(|e| e.dto.id == id)
            .map_or(0, |e| e.done_bytes)
    }

    fn resolved(&self, id: &str) -> Option<String> {
        lock(&self.entries)
            .iter()
            .find(|e| e.dto.id == id)
            .and_then(|e| e.resolved.clone())
    }

    /// The top-level target of an upload, applying "Conservar ambos" once (a retry reuses
    /// the name it chose). `None`: "Saltar" and the name is taken.
    async fn upload_target(
        self: &Arc<Self>,
        id: &str,
        fs: &dyn RemoteFs,
        conn: &ResolvedAccess,
        item: &UploadItem,
    ) -> Result<Option<RemotePath>, ConnectorError> {
        if let Some(resolved) = self.resolved(id) {
            return RemotePath::new(resolved)
                .map(Some)
                .map_err(|e| ConnectorError::new(ConnectorErrorKind::Internal, e.to_string()));
        }
        let exists = fs.stat(conn, &item.target).await?.is_some();
        let target = match (item.conflict, exists) {
            (_, false) | (FsConflictChoiceDto::Overwrite, true) => item.target.clone(),
            (FsConflictChoiceDto::Skip, true) => return Ok(None),
            (FsConflictChoiceDto::KeepBoth, true) => free_remote(fs, conn, &item.target).await?,
        };
        self.update(id, |e| {
            e.resolved = Some(target.to_string());
            e.dto.to = target.to_string();
        });
        Ok(Some(target))
    }

    async fn upload(
        self: &Arc<Self>,
        id: &str,
        fs: &dyn RemoteFs,
        conn: &ResolvedAccess,
        item: &UploadItem,
        cancel: &CancellationToken,
    ) -> Result<Totals, ConnectorError> {
        let md = tokio::fs::symlink_metadata(&item.local)
            .await
            .map_err(|e| map_io_error(&e, &item.local.display().to_string()))?;
        let mut totals = Totals::default();
        let Some(target) = self.upload_target(id, fs, conn, item).await? else {
            totals.skipped = 1;
            return Ok(totals);
        };
        if !md.is_dir() {
            self.update(id, |e| {
                e.dto.bytes_total = Some(md.len());
                e.dto.items_total = Some(1);
            });
            if !self.is_done(id, "") {
                let precondition = match item.conflict {
                    FsConflictChoiceDto::Skip => Precondition::NotExists,
                    _ => Precondition::Any,
                };
                self.put_file(id, fs, conn, &item.local, &target, precondition, 0, cancel)
                    .await?;
                self.mark_done(id, "", md.len());
            }
            totals.files = 1;
            totals.bytes = md.len();
            return Ok(totals);
        }
        let entries = walk(&item.local).await?;
        let files: Vec<_> = entries.iter().filter(|e| !e.is_dir).collect();
        self.update(id, |e| {
            e.dto.bytes_total = Some(files.iter().map(|f| f.size).sum());
            e.dto.items_total = Some(files.len() as u64);
        });
        ensure_dir(fs, conn, &target).await?;
        for entry in &entries {
            if cancel.is_cancelled() {
                return Err(ConnectorError::cancelled());
            }
            let remote = remote_child(&target, &entry.relative)?;
            if entry.is_dir {
                ensure_dir(fs, conn, &remote).await?;
                totals.dirs += 1;
                continue;
            }
            if self.is_done(id, &entry.relative) {
                totals.files += 1;
                totals.bytes += entry.size;
                continue;
            }
            // Inside a folder, the choice of the folder applies to each file.
            let exists = fs.stat(conn, &remote).await?.is_some();
            let (remote, precondition) = match (item.conflict, exists) {
                (FsConflictChoiceDto::Skip, true) => {
                    totals.skipped += 1;
                    self.mark_done(id, &entry.relative, entry.size);
                    continue;
                }
                (FsConflictChoiceDto::KeepBoth, true) => (
                    free_remote(fs, conn, &remote).await?,
                    Precondition::NotExists,
                ),
                (FsConflictChoiceDto::Skip, false) => (remote, Precondition::NotExists),
                _ => (remote, Precondition::Any),
            };
            let base = self.done_bytes(id);
            self.put_file(
                id,
                fs,
                conn,
                &entry.path,
                &remote,
                precondition,
                base,
                cancel,
            )
            .await?;
            self.mark_done(id, &entry.relative, entry.size);
            totals.files += 1;
            totals.bytes += entry.size;
        }
        Ok(totals)
    }

    #[allow(clippy::too_many_arguments)]
    async fn put_file(
        self: &Arc<Self>,
        id: &str,
        fs: &dyn RemoteFs,
        conn: &ResolvedAccess,
        local: &Path,
        remote: &RemotePath,
        precondition: Precondition,
        base: u64,
        cancel: &CancellationToken,
    ) -> Result<(), ConnectorError> {
        let file = tokio::fs::File::open(local)
            .await
            .map_err(|e| map_io_error(&e, &local.display().to_string()))?;
        let md = file
            .metadata()
            .await
            .map_err(|e| map_io_error(&e, &local.display().to_string()))?;
        let reporter = Reporter {
            inner: Arc::clone(self),
            id: id.to_owned(),
            base,
            name: file_name(remote).to_owned(),
        };
        let ctx = TransferContext::new(cancel.clone(), move |t| reporter.report(t.bytes));
        let result = fs
            .write_atomic(
                conn,
                remote,
                &EntryMeta {
                    size: Some(md.len()),
                    modified: md.modified().ok().and_then(|m| Timestamp::try_from(m).ok()),
                    unix_mode: None,
                },
                Box::new(TokioRead(file)),
                precondition,
                &ctx,
            )
            .await;
        result.map(drop)
    }

    async fn download(
        self: &Arc<Self>,
        id: &str,
        fs: &dyn RemoteFs,
        conn: &ResolvedAccess,
        source: &RemotePath,
        local_dir: &Path,
        cancel: &CancellationToken,
    ) -> Result<Totals, ConnectorError> {
        let stat = fs.stat(conn, source).await?.ok_or_else(|| {
            ConnectorError::new(
                ConnectorErrorKind::NotFound,
                format!("{source} does not exist"),
            )
        })?;
        tokio::fs::create_dir_all(local_dir)
            .await
            .map_err(|e| map_io_error(&e, &local_dir.display().to_string()))?;
        // An existing name is never overwritten: " (1)", " (2)"… (chosen once).
        let target = match self.resolved(id) {
            Some(t) => PathBuf::from(t),
            None => {
                let name = file_name(source);
                let renamed = local_name::local_path(name);
                let t = free_local(local_dir, renamed.as_deref().unwrap_or(name)).await;
                self.update(id, |e| {
                    e.resolved = Some(t.display().to_string());
                    e.dto.to = t.display().to_string();
                });
                t
            }
        };
        let mut totals = Totals::default();
        if !stat.is_dir {
            self.update(id, |e| {
                e.dto.bytes_total = Some(stat.size);
                e.dto.items_total = Some(1);
            });
            if !self.is_done(id, "") {
                self.get_file(id, fs, conn, source, &target, 0, cancel)
                    .await?;
                self.mark_done(id, "", stat.size);
            }
            totals.files = 1;
            totals.bytes = stat.size;
            return Ok(totals);
        }
        // The whole tree first: totals for the progress.
        let mut files: Vec<(RemotePath, String, u64)> = Vec::new();
        let mut dirs: Vec<String> = Vec::new();
        let mut pending = vec![(source.clone(), String::new())];
        while let Some((dir, prefix)) = pending.pop() {
            if cancel.is_cancelled() {
                return Err(ConnectorError::cancelled());
            }
            for entry in fs.list(conn, &dir).await? {
                let name = entry
                    .relative
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                let relative = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                let Ok(path) = RemotePath::new(&entry.path) else {
                    continue;
                };
                match entry.kind {
                    EntryKind::Directory => {
                        dirs.push(relative.clone());
                        pending.push((path, relative));
                    }
                    EntryKind::File => files.push((path, relative, entry.size)),
                    EntryKind::Symlink => {}
                }
            }
        }
        self.update(id, |e| {
            e.dto.bytes_total = Some(files.iter().map(|f| f.2).sum());
            e.dto.items_total = Some(files.len() as u64);
        });
        tokio::fs::create_dir_all(&target)
            .await
            .map_err(|e| map_io_error(&e, &target.display().to_string()))?;
        dirs.sort();
        for dir in &dirs {
            let path = local_child(&target, dir);
            tokio::fs::create_dir_all(&path)
                .await
                .map_err(|e| map_io_error(&e, &path.display().to_string()))?;
            totals.dirs += 1;
        }
        for (remote, relative, size) in &files {
            if cancel.is_cancelled() {
                return Err(ConnectorError::cancelled());
            }
            if !self.is_done(id, relative) {
                let base = self.done_bytes(id);
                self.get_file(
                    id,
                    fs,
                    conn,
                    remote,
                    &local_child(&target, relative),
                    base,
                    cancel,
                )
                .await?;
                self.mark_done(id, relative, *size);
            }
            totals.files += 1;
            totals.bytes += size;
        }
        Ok(totals)
    }

    #[allow(clippy::too_many_arguments)]
    async fn get_file(
        self: &Arc<Self>,
        id: &str,
        fs: &dyn RemoteFs,
        conn: &ResolvedAccess,
        remote: &RemotePath,
        local: &Path,
        base: u64,
        cancel: &CancellationToken,
    ) -> Result<(), ConnectorError> {
        let reader = fs.read(conn, remote, None).await?;
        let reporter = Reporter {
            inner: Arc::clone(self),
            id: id.to_owned(),
            base,
            name: file_name(remote).to_owned(),
        };
        let progress = move |written: u64| reporter.report(written);
        local_write::write_atomic(
            local,
            WriteMeta::default(),
            FuturesRead(reader),
            &progress,
            cancel,
        )
        .await
        .map(drop)
        .map_err(map_engine_error)
    }

    async fn delete(
        self: &Arc<Self>,
        id: &str,
        fs: &dyn RemoteFs,
        conn: &ResolvedAccess,
        paths: &[RemotePath],
        cancel: &CancellationToken,
    ) -> Result<Totals, ConnectorError> {
        let mut totals = Totals::default();
        self.update(id, |e| e.dto.items_total = Some(paths.len() as u64));
        for path in paths {
            if cancel.is_cancelled() {
                return Err(ConnectorError::cancelled());
            }
            if self.is_done(id, path.as_str()) {
                continue;
            }
            let base = self.done_bytes(id);
            let reporter = Reporter {
                inner: Arc::clone(self),
                id: id.to_owned(),
                base,
                name: file_name(path).to_owned(),
            };
            let ctx = TransferContext::new(cancel.clone(), move |t| reporter.report(t.bytes));
            match fs.remove(conn, path, true, &ctx).await {
                Ok(stats) => {
                    totals.files += stats.files;
                    totals.dirs += stats.dirs;
                    totals.bytes += stats.bytes;
                    self.mark_done(id, path.as_str(), stats.bytes);
                }
                // Already gone (a retry, or someone else): nothing to do.
                Err(e) if e.is_not_found() => self.mark_done(id, path.as_str(), 0),
                Err(e) => return Err(e),
            }
        }
        Ok(totals)
    }
}

/// Forwards the bytes of one item to the job's progress.
struct Reporter {
    inner: Arc<Inner>,
    id: String,
    base: u64,
    name: String,
}

impl Reporter {
    fn report(&self, bytes: u64) {
        self.inner
            .progress(&self.id, self.base, bytes, Some(&self.name));
    }
}

/// The audit entry of a finished job (uploads and deletions; downloads stay on this computer).
fn message(e: &Entry, t: &Totals) -> Option<(&'static str, String)> {
    let size = format::bytes(ByteSize::new(t.bytes));
    match &e.job {
        TransferJob::Upload { .. } if t.skipped > 0 && t.files == 0 => None,
        TransferJob::Upload { .. } => Some((
            "files.uploaded",
            format!(
                "Subido a {}: {} ({size}, {} {})",
                e.dto.server_name,
                e.dto.to,
                t.files,
                if t.files == 1 { "fichero" } else { "ficheros" }
            ),
        )),
        TransferJob::Delete { paths, .. } => Some((
            "files.deleted",
            format!(
                "Eliminado en {}: {} ({} ficheros y {} carpetas, {size})",
                e.dto.server_name,
                paths
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
                t.files,
                t.dirs
            ),
        )),
        TransferJob::Download { .. } => None,
    }
}

fn remote_child(root: &RemotePath, relative: &str) -> Result<RemotePath, ConnectorError> {
    let mut path = root.clone();
    for part in relative.split('/').filter(|p| !p.is_empty()) {
        path = join(&path, part)
            .map_err(|e| ConnectorError::new(ConnectorErrorKind::InvalidInput, e.to_string()))?;
    }
    Ok(path)
}

/// `relative` under `root` on this computer: a name of the server that Windows would read as
/// something else (`a:b`, `..\x`) gets another one there.
fn local_child(root: &Path, relative: &str) -> PathBuf {
    local_name::local_path(relative)
        .as_deref()
        .unwrap_or(relative)
        .split('/')
        .filter(|p| !p.is_empty())
        .fold(root.to_path_buf(), |p, s| p.join(s))
}

/// The folder exists afterwards (an existing folder is fine; a file with its name is not).
async fn ensure_dir(
    fs: &dyn RemoteFs,
    conn: &ResolvedAccess,
    path: &RemotePath,
) -> Result<(), ConnectorError> {
    match fs.create_dir(conn, path).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind == ConnectorErrorKind::Conflict => match fs.stat(conn, path).await? {
            Some(s) if s.is_dir => Ok(()),
            _ => Err(e),
        },
        Err(e) => Err(e),
    }
}

/// "informe (1).pdf", "informe (2).pdf"… the first free name next to `path` on the server.
async fn free_remote(
    fs: &dyn RemoteFs,
    conn: &ResolvedAccess,
    path: &RemotePath,
) -> Result<RemotePath, ConnectorError> {
    let dir = parent(path).unwrap_or_else(|| path.clone());
    let name = file_name(path).to_owned();
    for n in 1..1000 {
        let candidate = join(&dir, &keep_both_name(&name, n))
            .map_err(|e| ConnectorError::new(ConnectorErrorKind::InvalidInput, e.to_string()))?;
        if fs.stat(conn, &candidate).await?.is_none() {
            return Ok(candidate);
        }
    }
    Err(ConnectorError::new(
        ConnectorErrorKind::Conflict,
        format!("no free name for {path}"),
    ))
}

/// The first free name for `name` in a folder of this computer.
async fn free_local(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if tokio::fs::symlink_metadata(&first).await.is_err() {
        return first;
    }
    for n in 1..1000 {
        let candidate = dir.join(keep_both_name(name, n));
        if tokio::fs::symlink_metadata(&candidate).await.is_err() {
            return candidate;
        }
    }
    dir.join(format!("{name}.arka-{}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows reads `\` and `:` of a server name as folders and streams (SDD §10.7).
    #[test]
    fn a_download_never_leaves_its_folder() {
        let root = Path::new("downloads");
        for (name, on_windows) in [
            (r"..\..\evil.txt", "..%5C..%5Cevil.txt"),
            ("mail.M1:2,S", "mail.M1%3A2,S"),
            ("plain.txt", "plain.txt"),
        ] {
            let expected = if cfg!(windows) { on_windows } else { name };
            let path = local_child(root, &format!("dir/{name}"));
            assert_eq!(path, root.join("dir").join(expected));
            assert_eq!(path.parent(), Some(root.join("dir").as_path()));
        }
    }
}
