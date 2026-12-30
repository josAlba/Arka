//! One write of a deduplicated version (ADR-013 §3 and §9).
//!
//! - **Reading** a file: the bytes go from the source (async) through a bounded channel to a
//!   blocking thread that hashes the file and cuts it into chunks (keyed FastCDC). A chunk
//!   that is neither in the index cache nor earlier in this write is compressed into the
//!   open pack of the staging area.
//! - **Packs**: a full pack is closed, **verified** (its table re-read, every chunk
//!   decompressed and checked against its HMAC) and queued (4 at most) for an upload task
//!   that writes it atomically to the destination and records it in the cache as
//!   unconfirmed.
//! - **Commit**: the last pack, the presence check of every pack uploaded, the segment of
//!   this write and only then the `.sha256` and the tree. The tree is the commit point.
//! - **Cleanup** (abandoned, failed or cancelled write): stops the uploads and waits for the one
//!   in flight, deletes the packs uploaded without a segment, and releases the locks.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use arka_application::ports::{
    ArchiveError, Clock, IndexFile, IndexFileStatus, IndexMeta, StoreError, Transfer,
    TransferContext,
};
use arka_application::storage::dedup::{
    AddedFile, CommittedVersion, DedupCleanup, DedupWriter, TreeCheck, WriteStats,
};
use arka_application::storage::objects::{
    LockOutcome, LockOwner, ObjectKey, ObjectPrefix, RepositoryLockKind, RepositoryLocks,
    RepositoryObjects,
};
use arka_dedup::cache::IndexCache;
use arka_dedup::chunker::{ChunkRef, Chunker, chunk_file};
use arka_dedup::pack::{BlobCompressor, PackEntry, PackHeader, PackReader, PackWriter};
use arka_dedup::repo::{PACKS_DIR, pack_id_from_name, pack_path, uuid_text};
use arka_dedup::segment::{Segment, SegmentKind, SegmentPack};
use arka_dedup::tree::{TreeDedup, chunker_text, parse_chunks};
use arka_dedup::{ChunkId, DedupError, Keys, PackId};
use arka_domain::shared::DestinationId;

use super::service::SpaceCache;
use arka_domain::catalog::{DedupStats, DedupStatsParts, RepositoryPath};
use arka_domain::services::{LocalIdentity, PreviousFile};
use arka_domain::shared::{ByteSize, DedupKeyId, PlanId, Sha256, VersionId};
use arka_time::Timestamp;
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncReadExt};
use sqlx::SqliteConnection;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::repo::{Repo, blocking, dedup_error, key, lock};
use crate::connectors::map_io_error;
use crate::scheduling::DestinationLease;
use crate::version_index::{TreeColumns, create_tree, finish_tree, insert_tree_files};

/// Bytes read from the source per message to the chunking thread.
const READ_CHUNK: usize = 1024 * 1024;
/// Messages in flight to the chunking thread (8 MiB).
const READ_QUEUE: usize = 8;
/// Closed packs waiting for their upload (4 × 32 MiB of staging at most).
const UPLOAD_QUEUE: usize = 4;
/// Rows buffered before they go to the tree database.
const ROW_BATCH: usize = 2000;
/// Up to this many packs are checked one by one after the upload; more, with one listing.
const STAT_LIMIT: usize = 64;
/// How often the repository lock is renewed (it expires after 30 minutes).
const LOCK_REFRESH: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// A row of the previous tree (change detection and reuse).
#[derive(Debug, Clone)]
pub(crate) struct PreviousRow {
    pub size: u64,
    pub mtime: Option<i64>,
    pub mtime_nsec: Option<i64>,
    pub ctime: Option<i64>,
    pub ctime_nsec: Option<i64>,
    pub inode: Option<i64>,
    pub dev: Option<i64>,
    pub stored: bool,
    pub sha256: Option<String>,
    pub chunks: Vec<u8>,
    /// Some of its chunks cannot be read from the repository any more.
    pub lost: bool,
}

/// The tree of the last version of the plan.
#[derive(Debug, Clone)]
pub(crate) struct PreviousTree {
    pub version: VersionId,
    pub key: DedupKeyId,
    pub rows: HashMap<String, PreviousRow>,
}

/// A unix time with its nanoseconds (the rows of an older tree have none).
fn time(secs: Option<i64>, nanos: Option<i64>) -> Option<Timestamp> {
    let secs = secs?;
    arka_time::from_unix(secs, i32::try_from(nanos.unwrap_or(0)).unwrap_or(0))
}

fn to_i64(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn hex(bytes: &[u8]) -> String {
    arka_dedup::hex::encode(bytes)
}

// --- Packing (blocking side) ------------------------------------------------------------------

/// A closed, verified pack waiting for its upload.
struct ClosedPack {
    path: PathBuf,
    id: PackId,
    size: u64,
    entries: Vec<PackEntry>,
}

struct OpenPack {
    path: PathBuf,
    writer: PackWriter<BufWriter<File>>,
}

/// Everything the chunking thread needs; one write at a time holds it.
struct Packer {
    keys: Keys,
    chunker: Chunker,
    compressor: BlobCompressor,
    cache: Arc<Mutex<IndexCache>>,
    header: PackHeader,
    staging: PathBuf,
    counter: u64,
    open: Option<OpenPack>,
    /// Chunks packed by this write, with their uncompressed length.
    new_chunks: HashMap<ChunkId, u32>,
    queue: Option<mpsc::Sender<ClosedPack>>,
}

/// What the chunking thread reads: the bytes the async side sends.
enum Message {
    Data(Vec<u8>),
    End,
}

struct ChannelReader {
    rx: mpsc::Receiver<Message>,
    buf: Vec<u8>,
    pos: usize,
    ended: bool,
}

impl Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.buf.len() {
            if self.ended {
                return Ok(0);
            }
            match self.rx.blocking_recv() {
                Some(Message::Data(data)) => {
                    self.buf = data;
                    self.pos = 0;
                }
                Some(Message::End) => self.ended = true,
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "the source stopped sending",
                    ));
                }
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

fn cancelled_error() -> DedupError {
    DedupError::Io(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
}

impl Packer {
    /// Closes the open pack: table, verification, queue.
    fn close(&mut self) -> Result<(), DedupError> {
        let Some(open) = self.open.take() else {
            return Ok(());
        };
        let (out, summary) = open.writer.finish()?;
        let file = out
            .into_inner()
            .map_err(|e| DedupError::Io(e.into_error()))?;
        file.sync_all()?;
        drop(file);
        // Verified before it leaves this computer: table, zstd and the HMAC of every chunk.
        let mut reader = PackReader::open(BufReader::new(File::open(&open.path)?))?;
        reader.verify(Some(&self.keys))?;
        let pack = ClosedPack {
            path: open.path,
            id: PackId(summary.sha256),
            size: summary.size,
            entries: summary.entries,
        };
        let queue = self
            .queue
            .as_ref()
            .ok_or_else(|| DedupError::Invalid("the upload queue is closed".into()))?;
        queue
            .blocking_send(pack)
            .map_err(|_| DedupError::Io(io::Error::other("the upload of the packs stopped")))
    }

    fn add_chunk(&mut self, chunk: ChunkRef<'_>) -> Result<(), DedupError> {
        if self.new_chunks.contains_key(&chunk.id) || lock(&self.cache).contains(&chunk.id)? {
            return Ok(());
        }
        let blob = self.compressor.blob(chunk.data)?;
        if let Some(open) = &self.open
            && !open.writer.fits(blob.bytes.len())
        {
            self.close()?;
        }
        if self.open.is_none() {
            self.counter += 1;
            let path = self.staging.join(format!("pack-{}.tmp", self.counter));
            let writer = PackWriter::new(BufWriter::new(File::create(&path)?), self.header)?;
            self.open = Some(OpenPack { path, writer });
        }
        if let Some(open) = self.open.as_mut() {
            open.writer.add_blob(chunk.id, &blob)?;
        }
        self.new_chunks.insert(chunk.id, blob.raw_len);
        if self.open.as_ref().is_some_and(|o| o.writer.is_full()) {
            self.close()?;
        }
        Ok(())
    }

    fn chunk(
        &mut self,
        reader: ChannelReader,
        cancel: &CancellationToken,
    ) -> Result<arka_dedup::chunker::ChunkedFile, DedupError> {
        // `chunk_file` borrows the chunker and the keys; the rest goes through `state`.
        let mut chunker = std::mem::take(&mut self.chunker);
        let keys = self.keys.clone();
        let result = chunk_file(&mut chunker, &keys, reader, |c| {
            if cancel.is_cancelled() {
                return Err(cancelled_error());
            }
            self.add_chunk(c)
        });
        self.chunker = chunker;
        result
    }
}

// --- Uploads (async side) ---------------------------------------------------------------------

#[derive(Default)]
struct Uploads {
    /// Every pack key this write put (or started to put): what a cleanup deletes.
    keys: Vec<ObjectKey>,
    /// The packs uploaded and checked, for the segment.
    packs: Vec<SegmentPack>,
    bytes: u64,
    error: Option<StoreError>,
}

async fn upload_loop(
    mut rx: mpsc::Receiver<ClosedPack>,
    repo: Repo,
    uploads: Arc<Mutex<Uploads>>,
    key_id: arka_dedup::KeyId,
    cancel: CancellationToken,
) {
    let (objects, cache) = (repo.objects.clone(), repo.cache.clone());
    loop {
        let next = tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            next = rx.recv() => next,
        };
        let Some(mut pack) = next else {
            return;
        };
        if cancel.is_cancelled() {
            let _ = tokio::fs::remove_file(&pack.path).await;
            return;
        }
        let result: Result<(), StoreError> = async {
            // Encrypted for the public key of the destination: its name is the SHA-256 of
            // the encrypted file (format §5).
            if let Some((sealed, sha256, size)) = repo.crypto.seal_file(&pack.path).await? {
                let _ = tokio::fs::remove_file(&pack.path).await;
                pack.path = sealed;
                pack.id = PackId(sha256);
                pack.size = size;
            }
            let object = repo.pack_key(&pack.id)?;
            // Only a pack this write creates can be its leftover: one already in the
            // destination (a lost or partial local cache) belongs to older trees.
            if objects.stat(&object).await?.is_none() {
                lock(&uploads).keys.push(object.clone());
            }
            let ctx = TransferContext::detached(cancel.clone());
            let stored = objects.put(&object, &pack.path, &ctx).await?;
            if stored.size.bytes() != pack.size {
                return Err(StoreError::Io(format!(
                    "{object}: {} bytes written, {} expected",
                    stored.size.bytes(),
                    pack.size
                )));
            }
            let (c, id, size, entries) = (cache.clone(), pack.id, pack.size, pack.entries.clone());
            blocking(move || {
                lock(&c)
                    .record_pack(&id, size, &key_id, &entries)
                    .map_err(dedup_error)
            })
            .await?;
            let _ = tokio::fs::remove_file(&pack.path).await;
            let mut u = lock(&uploads);
            u.bytes += pack.size;
            u.packs.push(SegmentPack {
                pack_id: pack.id,
                stored_size: pack.size,
                key_id,
                entries: pack.entries,
            });
            Ok(())
        }
        .await;
        if let Err(e) = result {
            tracing::warn!(error = %e, "pack upload failed");
            lock(&uploads).error = Some(e);
            // Dropping the receiver stops the chunking thread at its next pack.
            return;
        }
    }
}

/// Keeps the clear tree `tree` of the last version of a plan in its folder of the local
/// cache (`0700`) as `stored` (the name it has in the destination), and only that one.
async fn keep_last_tree(dir: &std::path::Path, tree: &std::path::Path, stored: &str) {
    let (dir, tree) = (dir.to_path_buf(), tree.to_path_buf());
    let name = stored.replace(['/', '\\', ':'], "_");
    let kept = tokio::task::spawn_blocking(move || -> io::Result<()> {
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        let tmp = dir.join(format!("{name}.tmp"));
        std::fs::copy(&tree, &tmp)?;
        std::fs::rename(&tmp, dir.join(&name))?;
        for entry in std::fs::read_dir(&dir)?.flatten() {
            if entry.file_name().to_string_lossy() != name {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        Ok(())
    })
    .await;
    if !matches!(kept, Ok(Ok(()))) {
        tracing::warn!(
            "the last tree of the plan was not kept in the local cache (read from the destination next time)"
        );
    }
}

// --- Cleanup ----------------------------------------------------------------------------------

/// The locks of an operation on a repository: the destination in [`crate::scheduling::DestinationLocks`] and the
/// repository lock of this installation. Both are released on drop (RAII) — also when the
/// future holding them is abandoned (a cancelled run, `run_timeout`) or panics — and the
/// destination only after the repository lock is gone, so the next holder never sees its
/// fresh lock deleted. [`Self::release`] does the same, awaited.
pub(crate) struct Held {
    destination: Option<DestinationLease>,
    repository: Option<RepoLock>,
}

/// The repository lock of this installation, while it may exist. Released on drop too
/// (also when its own release is abandoned half way), and only then is `then` — the
/// destination — given back.
struct RepoLock {
    locks: Arc<dyn RepositoryLocks>,
    objects: Arc<dyn RepositoryObjects>,
    owner: LockOwner,
    /// Stops the renewal of the repository lock.
    refresher: CancellationToken,
    /// Released after the lock.
    then: Option<DestinationLease>,
    done: bool,
}

impl RepoLock {
    async fn delete(
        locks: &dyn RepositoryLocks,
        objects: &dyn RepositoryObjects,
        owner: &LockOwner,
    ) {
        if let Err(e) = locks.release(objects, owner).await {
            tracing::warn!(error = %e, "repository lock not released (it expires in 30 min)");
        }
    }

    async fn release(mut self) {
        self.refresher.cancel();
        Self::delete(&*self.locks, &*self.objects, &self.owner).await;
        self.done = true;
        drop(self.then.take());
    }
}

impl Drop for RepoLock {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        self.refresher.cancel();
        let then = self.then.take();
        let (locks, objects, owner) =
            (self.locks.clone(), self.objects.clone(), self.owner.clone());
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                Self::delete(&*locks, &*objects, &owner).await;
                drop(then);
            });
        } else {
            tracing::warn!("repository lock not released (it expires in 30 min)");
            drop(then);
        }
    }
}

impl Held {
    /// The locks of an operation that holds `destination` (or none: the caller holds it).
    pub(crate) const fn new(destination: Option<DestinationLease>) -> Self {
        Self {
            destination,
            repository: None,
        }
    }

    /// Takes the repository lock of this installation and keeps renewing it. It is armed
    /// before the request: abandoned while taking it, the drop still removes the lock file.
    pub(crate) async fn take_repository(
        &mut self,
        locks: &Arc<dyn RepositoryLocks>,
        objects: &Arc<dyn RepositoryObjects>,
        owner: &LockOwner,
        clock: &Arc<dyn Clock>,
        kind: RepositoryLockKind,
    ) -> Result<LockOutcome, StoreError> {
        if let Some(previous) = self.repository.take() {
            previous.release().await;
        }
        let refresher = CancellationToken::new();
        self.repository = Some(RepoLock {
            locks: locks.clone(),
            objects: objects.clone(),
            owner: owner.clone(),
            refresher: refresher.clone(),
            then: None,
            done: false,
        });
        let outcome = locks.acquire(&**objects, owner, kind, clock.now()).await;
        match &outcome {
            Ok(LockOutcome::Acquired) => spawn_refresher(
                locks.clone(),
                objects.clone(),
                owner.clone(),
                clock.clone(),
                kind,
                refresher,
            ),
            // Another installation holds it: this one wrote nothing (or removed its own).
            Ok(LockOutcome::Held(_)) => {
                if let Some(mut repository) = self.repository.take() {
                    repository.done = true;
                }
            }
            // It may have written its own before failing.
            Err(_) => {
                if let Some(repository) = self.repository.take() {
                    repository.release().await;
                }
            }
        }
        outcome
    }

    /// Releases the repository lock and then the destination.
    pub(crate) async fn release(mut self) {
        let destination = self.destination.take();
        match self.repository.take() {
            Some(mut repository) => {
                repository.then = destination;
                repository.release().await;
            }
            None => drop(destination),
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let destination = self.destination.take();
        match self.repository.take() {
            // Its own drop deletes the lock and then gives the destination back.
            Some(mut repository) => repository.then = destination,
            None => drop(destination),
        }
    }
}

/// Renews the repository lock every 5 minutes until `stop`.
pub(crate) fn spawn_refresher(
    locks: Arc<dyn RepositoryLocks>,
    objects: Arc<dyn RepositoryObjects>,
    owner: LockOwner,
    clock: Arc<dyn Clock>,
    kind: arka_application::storage::objects::RepositoryLockKind,
    stop: CancellationToken,
) {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                () = tokio::time::sleep(LOCK_REFRESH) => {}
            }
            let refreshed = locks.refresh(&*objects, &owner, kind, clock.now()).await;
            if let Err(e) = refreshed {
                tracing::warn!(error = %e, "repository lock not renewed");
            }
        }
    });
}

pub(crate) struct CleanupState {
    objects: Arc<dyn RepositoryObjects>,
    cache: Arc<Mutex<IndexCache>>,
    uploads: Arc<Mutex<Uploads>>,
    uploader: Mutex<Option<JoinHandle<()>>>,
    /// Stops the upload task.
    stop: CancellationToken,
    /// The segment naming the packs is in the destination: they are no longer leftovers.
    segmented: AtomicBool,
    held: Mutex<Option<Held>>,
}

impl CleanupState {
    async fn release(&self) {
        let held = lock(&self.held).take();
        if let Some(held) = held {
            held.release().await;
        }
    }

    /// Stops the upload task and waits for it to end. It is never aborted: an upload in
    /// flight runs on a blocking thread that an abort would not stop, and it could put its
    /// pack after the cleanup deleted the leftovers. Cancelled, the put stops at its next
    /// buffer or ends; either way its key is recorded before the cleanup reads them.
    async fn stop_uploads(&self) {
        self.stop.cancel();
        let handle = lock(&self.uploader).take();
        if let Some(handle) = handle {
            let _ = handle.await;
        }
    }
}

/// A write abandoned without its cleanup (its future dropped, a panic): the uploads stop and
/// [`Held`] releases the locks on its own drop.
impl Drop for CleanupState {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

#[async_trait]
impl DedupCleanup for CleanupState {
    async fn cleanup(&self) -> u32 {
        self.stop_uploads().await;
        let mut removed = 0;
        if !self.segmented.load(Ordering::SeqCst) {
            let keys = std::mem::take(&mut lock(&self.uploads).keys);
            let cache = self.cache.clone();
            // A pack another write confirmed in the meantime (the same content, the same
            // id) is not a leftover of this one.
            let candidates = keys.clone();
            let confirmed = match blocking(move || {
                let cache = lock(&cache);
                let mut confirmed = HashSet::new();
                for k in &candidates {
                    if let Some(id) = pack_id_from_name(k.as_str())
                        && cache.confirms_pack(&id).map_err(dedup_error)?
                    {
                        confirmed.insert(k.clone());
                    }
                }
                Ok::<_, StoreError>(confirmed)
            })
            .await
            {
                Ok(confirmed) => confirmed,
                Err(e) => {
                    tracing::warn!(error = %e, "the cache could not confirm the packs of an unfinished write");
                    HashSet::new()
                }
            };
            for k in keys {
                if confirmed.contains(&k) {
                    tracing::info!(pack = %k, "pack of an unfinished write kept: another segment names it");
                    continue;
                }
                match self.objects.delete(&k).await {
                    Ok(()) => removed += 1,
                    Err(e) => {
                        tracing::warn!(pack = %k, error = %e, "pack without segment not deleted (the compaction removes it)");
                    }
                }
            }
            if removed > 0 {
                tracing::info!(removed, "packs of an unfinished write deleted");
            }
        }
        self.release().await;
        removed
    }
}

// --- The writer -------------------------------------------------------------------------------

/// What [`DedupFileWriter::start`] needs.
pub(crate) struct WriterParts {
    pub repo: Repo,
    pub keys: Keys,
    pub plan: PlanId,
    pub staging: PathBuf,
    pub previous: Option<PreviousTree>,
    /// The folder of the plan in the local cache where its last clear tree is kept.
    pub tree_cache: PathBuf,
    pub held: Held,
    pub clock: Arc<dyn Clock>,
    pub destination: DestinationId,
    pub space_cache: SpaceCache,
}

pub(crate) struct DedupFileWriter {
    repo: Repo,
    key: DedupKeyId,
    plan: PlanId,
    staging: PathBuf,
    previous: Option<PreviousTree>,
    tree_cache: PathBuf,
    /// The packer of the file being chunked. `None` while the blocking thread of
    /// [`DedupWriter::add_file`] owns it: no async code ever waits on a `std::sync::Mutex`
    /// that a blocking send to the upload queue can hold.
    packer: Option<Packer>,
    cleanup: Arc<CleanupState>,
    tree: Option<SqliteConnection>,
    tree_path: PathBuf,
    rows: Vec<(IndexFile, TreeColumns)>,
    stats: WriteStats,
    /// The distinct chunks the tree names (after [`DedupWriter::verify`]).
    named: Option<HashSet<ChunkId>>,
    clock: Arc<dyn Clock>,
    destination: DestinationId,
    space_cache: SpaceCache,
}

impl DedupFileWriter {
    pub(crate) async fn start(parts: WriterParts) -> Result<Self, StoreError> {
        let WriterParts {
            repo,
            keys,
            plan,
            staging,
            previous,
            tree_cache,
            held,
            clock,
            destination,
            space_cache,
        } = parts;
        tokio::fs::create_dir_all(&staging)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", staging.display())))?;
        let tree_path = staging.join("tree.sqlite");
        let tree = create_tree(&tree_path)
            .await
            .map_err(|e| StoreError::Io(e.to_string()))?;
        let key_id = keys.key_id();
        let (tx, rx) = mpsc::channel(UPLOAD_QUEUE);
        let uploads = Arc::new(Mutex::new(Uploads::default()));
        let stop = CancellationToken::new();
        let uploader = tokio::spawn(upload_loop(
            rx,
            repo.clone(),
            uploads.clone(),
            key_id,
            stop.clone(),
        ));
        let packer = Packer {
            keys,
            chunker: Chunker::new(),
            compressor: BlobCompressor::new().map_err(dedup_error)?,
            cache: repo.cache.clone(),
            header: PackHeader {
                key_id,
                repo_id: repo.repo_id,
            },
            staging: staging.clone(),
            counter: 0,
            open: None,
            new_chunks: HashMap::new(),
            queue: Some(tx),
        };
        let cleanup = Arc::new(CleanupState {
            objects: repo.objects.clone(),
            cache: repo.cache.clone(),
            uploads,
            uploader: Mutex::new(Some(uploader)),
            stop,
            segmented: AtomicBool::new(false),
            held: Mutex::new(Some(held)),
        });
        Ok(Self {
            repo,
            key: DedupKeyId::from_bytes(key_id.0),
            plan,
            staging,
            previous,
            tree_cache,
            packer: Some(packer),
            cleanup,
            tree: Some(tree),
            tree_path,
            rows: Vec::new(),
            stats: WriteStats::default(),
            named: None,
            clock,
            destination,
            space_cache,
        })
    }

    fn upload_error(&self) -> Option<StoreError> {
        lock(&self.cleanup.uploads).error.clone()
    }

    async fn push(&mut self, row: IndexFile, columns: TreeColumns) -> Result<(), StoreError> {
        self.rows.push((row, columns));
        if self.rows.len() >= ROW_BATCH {
            self.flush().await?;
        }
        Ok(())
    }

    async fn flush(&mut self) -> Result<(), StoreError> {
        if self.rows.is_empty() {
            return Ok(());
        }
        let conn = self
            .tree
            .as_mut()
            .ok_or_else(|| StoreError::Io("the tree is already closed".into()))?;
        insert_tree_files(conn, &self.rows)
            .await
            .map_err(|e| StoreError::Io(e.to_string()))?;
        self.rows.clear();
        Ok(())
    }

    fn columns(
        row: &IndexFile,
        local: Option<LocalIdentity>,
        chunks: Option<Vec<u8>>,
        reused: bool,
    ) -> TreeColumns {
        TreeColumns {
            chunks,
            inode: local.map(|l| to_i64(l.inode)),
            dev: local.map(|l| to_i64(l.device)),
            reused,
            mtime_nsec: row.mtime.map(|t| i64::from(t.subsec_nanosecond())),
            ctime_nsec: row.ctime.map(|t| i64::from(t.subsec_nanosecond())),
        }
    }

    /// The distinct chunks named by the rows of the tree.
    async fn named_chunks(&mut self) -> Result<HashSet<ChunkId>, StoreError> {
        self.flush().await?;
        let conn = self
            .tree
            .as_mut()
            .ok_or_else(|| StoreError::Io("the tree is already closed".into()))?;
        let blobs: Vec<Vec<u8>> =
            sqlx::query_scalar("SELECT chunks FROM files WHERE chunks IS NOT NULL")
                .fetch_all(&mut *conn)
                .await
                .map_err(|e| StoreError::Io(e.to_string()))?;
        let mut named = HashSet::new();
        for blob in blobs {
            named.extend(parse_chunks(&blob).map_err(dedup_error)?);
        }
        Ok(named)
    }

    /// The new chunks the tree names and their uncompressed bytes.
    fn new_of(&self, named: &HashSet<ChunkId>) -> (u64, u64) {
        let Some(packer) = self.packer.as_ref() else {
            return (0, 0);
        };
        named
            .iter()
            .filter_map(|id| packer.new_chunks.get(id))
            .fold((0, 0), |(n, b), len| (n + 1, b + u64::from(*len)))
    }

    /// Every pack uploaded is in the destination with its size.
    async fn check_presence(&self, packs: &[SegmentPack]) -> Result<(), StoreError> {
        let objects = &self.repo.objects;
        if packs.len() <= STAT_LIMIT {
            for p in packs {
                let k = self.repo.pack_key(&p.pack_id)?;
                match objects.stat(&k).await? {
                    Some(o) if o.size.bytes() == p.stored_size => {}
                    _ => {
                        return Err(StoreError::Io(format!(
                            "the pack {k} is not in the destination after its upload"
                        )));
                    }
                }
            }
            return Ok(());
        }
        let listed: HashMap<String, u64> = objects
            .list(&ObjectPrefix::new(PACKS_DIR)?)
            .await?
            .into_iter()
            .map(|o| (o.key.as_str().to_owned(), o.size.bytes()))
            .collect();
        for p in packs {
            let k = pack_path(&p.pack_id, self.repo.crypto.encrypted);
            if listed.get(&k) != Some(&p.stored_size) {
                return Err(StoreError::Io(format!(
                    "the pack {k} is not in the destination after its upload"
                )));
            }
        }
        Ok(())
    }
}

#[async_trait]
impl DedupWriter for DedupFileWriter {
    fn key(&self) -> DedupKeyId {
        self.key
    }

    fn previous(&self, path: &str) -> Option<PreviousFile> {
        let previous = self.previous.as_ref()?;
        let row = previous.rows.get(path)?;
        let local = match (row.inode, row.dev, time(row.ctime, row.ctime_nsec)) {
            (Some(inode), Some(dev), Some(ctime)) => Some(LocalIdentity {
                inode: u64::try_from(inode).unwrap_or(0),
                device: u64::try_from(dev).unwrap_or(0),
                ctime,
            }),
            _ => None,
        };
        Some(PreviousFile {
            stored: row.stored,
            size: ByteSize::new(row.size),
            mtime: time(row.mtime, row.mtime_nsec),
            local,
            whole_seconds: row.mtime_nsec.is_none(),
            key: previous.key,
            chunks_lost: row.lost,
        })
    }

    fn cleanup(&self) -> Arc<dyn DedupCleanup> {
        self.cleanup.clone()
    }

    fn stats(&self) -> WriteStats {
        let mut stats = self.stats;
        stats.uploaded_bytes = lock(&self.cleanup.uploads).bytes;
        stats
    }

    async fn add_file(
        &mut self,
        mut row: IndexFile,
        local: Option<LocalIdentity>,
        mut data: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
    ) -> Result<AddedFile, ArchiveError> {
        if let Some(e) = self.upload_error() {
            return Err(ArchiveError::Io(e.to_string()));
        }
        let (tx, rx) = mpsc::channel::<Message>(READ_QUEUE);
        // The packer goes with the blocking thread (and comes back with its result): no
        // async code holds a lock it could wait on while a chunking thread waits for room
        // in the upload queue.
        let packer = self
            .packer
            .take()
            .ok_or_else(|| ArchiveError::Io("the write was abandoned while chunking".to_owned()))?;
        let cancel = ctx.cancel.clone();
        let job = tokio::task::spawn_blocking(move || {
            let reader = ChannelReader {
                rx,
                buf: Vec::new(),
                pos: 0,
                ended: false,
            };
            let mut packer = packer;
            let result = packer.chunk(reader, &cancel);
            (packer, result)
        });
        let mut buf = vec![0u8; READ_CHUNK];
        let mut done = 0u64;
        let mut source_error = None;
        loop {
            if ctx.is_cancelled() {
                break;
            }
            let n = match data.read(&mut buf).await {
                Ok(0) => {
                    let _ = tx.send(Message::End).await;
                    break;
                }
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    source_error = Some(map_io_error(&e, &row.path));
                    break;
                }
            };
            if tx
                .send(Message::Data(buf.get(..n).unwrap_or_default().to_vec()))
                .await
                .is_err()
            {
                // The chunking thread stopped (an error): its result says why.
                break;
            }
            done += n as u64;
            ctx.report(Transfer {
                bytes: done,
                items: 0,
                current_item: Some(row.path.clone()),
            });
        }
        drop(tx);
        let (packer, chunked) = job
            .await
            .map_err(|e| ArchiveError::Io(format!("chunking failed: {e}")))?;
        self.packer = Some(packer);
        if let Some(source) = source_error {
            // Whatever was packed of it is garbage for the compaction; the write goes on.
            return Err(ArchiveError::Source(source));
        }
        if ctx.is_cancelled() {
            return Err(ArchiveError::Cancelled);
        }
        let chunked = match chunked {
            Ok(c) => c,
            Err(e) => {
                if let Some(upload) = self.upload_error() {
                    return Err(ArchiveError::Io(upload.to_string()));
                }
                return Err(match e {
                    DedupError::Io(io) if io.kind() == io::ErrorKind::StorageFull => {
                        ArchiveError::DiskFull(io.to_string())
                    }
                    other => ArchiveError::Io(other.to_string()),
                });
            }
        };
        let chunks = chunked.chunks.len() as u64;
        let new_chunks = {
            let packer = self
                .packer
                .as_ref()
                .ok_or_else(|| ArchiveError::Io("the write was abandoned".to_owned()))?;
            chunked
                .chunks
                .iter()
                .filter(|id| packer.new_chunks.contains_key(id))
                .count() as u64
        };
        let sha256 = hex(&chunked.sha256);
        if chunked.size != row.size {
            row.status = IndexFileStatus::Changed;
        }
        row.size = chunked.size;
        row.sha256 = Some(sha256.clone());
        let blob: Vec<u8> = chunked.chunks.iter().flat_map(|c| c.0).collect();
        self.stats.files_read += 1;
        self.stats.read_bytes += chunked.size;
        self.stats.logical_bytes += chunked.size;
        let columns = Self::columns(&row, local, Some(blob), false);
        self.push(row, columns)
            .await
            .map_err(|e| ArchiveError::Io(e.to_string()))?;
        Ok(AddedFile {
            size: chunked.size,
            sha256,
            chunks,
            new_chunks,
        })
    }

    async fn reuse(
        &mut self,
        mut row: IndexFile,
        local: Option<LocalIdentity>,
    ) -> Result<(), StoreError> {
        let previous = self
            .previous
            .as_ref()
            .and_then(|p| p.rows.get(&row.path))
            .cloned()
            .ok_or_else(|| StoreError::Io(format!("{}: not in the previous tree", row.path)))?;
        row.size = previous.size;
        row.sha256 = previous.sha256;
        row.status = IndexFileStatus::Stored;
        self.stats.files_reused += 1;
        self.stats.logical_bytes += previous.size;
        let columns = Self::columns(&row, local, Some(previous.chunks), true);
        self.push(row, columns).await
    }

    async fn add_entry(&mut self, row: IndexFile) -> Result<(), StoreError> {
        self.push(row, TreeColumns::default()).await
    }

    async fn finish_packs(&mut self, ctx: &TransferContext) -> Result<(), StoreError> {
        let Some(packer) = self.packer.take() else {
            return Ok(());
        };
        let (packer, closed) = blocking(move || {
            let mut packer = packer;
            let closed = packer.close().map_err(dedup_error);
            // No more packs: the upload task ends once the queue is empty.
            packer.queue = None;
            Ok((packer, closed))
        })
        .await?;
        self.packer = Some(packer);
        closed?;
        let handle = lock(&self.cleanup.uploader).take();
        if let Some(mut handle) = handle {
            tokio::select! {
                joined = &mut handle => {
                    joined.map_err(|e| StoreError::Io(format!("pack upload task failed: {e}")))?;
                }
                () = ctx.cancel.cancelled() => {
                    // The cleanup waits for it: an upload still running must not outlive it.
                    *lock(&self.cleanup.uploader) = Some(handle);
                    return Err(StoreError::Io("cancelled".into()));
                }
            }
        }
        if let Some(e) = self.upload_error() {
            return Err(e);
        }
        let uploads = lock(&self.cleanup.uploads);
        self.stats.packs = uploads.packs.len() as u64;
        self.stats.uploaded_bytes = uploads.bytes;
        Ok(())
    }

    async fn verify(&mut self) -> Result<TreeCheck, StoreError> {
        let named = self.named_chunks().await?;
        let ours: HashSet<ChunkId> = {
            let Some(packer) = self.packer.as_ref() else {
                return Err(StoreError::Io("the write was abandoned".into()));
            };
            named
                .iter()
                .filter(|id| packer.new_chunks.contains_key(id))
                .copied()
                .collect()
        };
        let others: Vec<ChunkId> = named.difference(&ours).copied().collect();
        let cache = self.repo.cache.clone();
        let missing = blocking(move || {
            let cache = lock(&cache);
            let mut missing = 0u64;
            for id in &others {
                if !cache.contains(id).map_err(dedup_error)? {
                    missing += 1;
                }
            }
            Ok(missing)
        })
        .await?;
        if missing > 0 {
            return Err(StoreError::Io(format!(
                "the tree names {missing} chunks that are not in the repository"
            )));
        }
        let conn = self
            .tree
            .as_mut()
            .ok_or_else(|| StoreError::Io("the tree is already closed".into()))?;
        let (files, bytes): (i64, Option<i64>) =
            sqlx::query_as("SELECT COUNT(*), SUM(size) FROM files WHERE chunks IS NOT NULL")
                .fetch_one(&mut *conn)
                .await
                .map_err(|e| StoreError::Io(e.to_string()))?;
        if u64::try_from(bytes.unwrap_or(0)).unwrap_or(0) != self.stats.logical_bytes {
            return Err(StoreError::Io(
                "the sizes of the files of the tree do not add up".into(),
            ));
        }
        let (chunks_new, new_raw) = self.new_of(&named);
        self.stats.chunks_total = named.len() as u64;
        self.stats.chunks_new = chunks_new;
        self.stats.new_raw_bytes = new_raw;
        let check = TreeCheck {
            files: u64::try_from(files).unwrap_or(0),
            chunks: named.len() as u64,
        };
        self.named = Some(named);
        Ok(check)
    }

    async fn commit(
        mut self: Box<Self>,
        meta: IndexMeta,
        target: &RepositoryPath,
        ctx: &TransferContext,
    ) -> Result<CommittedVersion, StoreError> {
        // A query that runs while the commit writes must not keep the old space.
        self.space_cache.forget(self.destination).await;
        if self.named.is_none() {
            self.verify().await?;
        }
        let objects = self.repo.objects.clone();
        // 1. Every pack is there before anything names it (not after: a segment and cache
        // entry confirming a pack that the destination does not have would make the next
        // write deduplicate against a chunk nobody can read).
        let packs = lock(&self.cleanup.uploads).packs.clone();
        self.check_presence(&packs).await?;
        // 2. The segment of the packs of this write.
        let mut segment_bytes = 0u64;
        if !packs.is_empty() {
            let now = self.clock.now();
            let segment = Segment {
                repo_id: self.repo.repo_id,
                kind: SegmentKind::Write,
                created_at: now.as_second(),
                packs: packs.clone(),
            };
            let bytes = segment.encode().map_err(dedup_error)?;
            let name = self.repo.segment_name(now.as_second());
            ctx.check()
                .map_err(|_| StoreError::Io("cancelled".into()))?;
            segment_bytes = self
                .repo
                .put_plain(&key(&arka_dedup::repo::segment_path(&name))?, bytes)
                .await?;
            self.cleanup.segmented.store(true, Ordering::SeqCst);
            let cache = self.repo.cache.clone();
            blocking(move || {
                lock(&cache)
                    .apply_segment(&name, &segment)
                    .map_err(dedup_error)
            })
            .await?;
        }
        // 3. The tree: `.sha256`, then the tree itself (the commit point).
        self.flush().await?;
        let stats_so_far = self.stats();
        let parent = self.previous.as_ref().map(|p| p.version);
        let partial_stored = stats_so_far.uploaded_bytes + segment_bytes;
        let dedup = TreeDedup {
            repo_id: uuid_text(&self.repo.repo_id),
            key_id: self.key.to_hex(),
            parent_version: parent.map(|v| v.to_string()),
            chunker: chunker_text(),
            chunks_total: to_i64(stats_so_far.chunks_total),
            chunks_new: to_i64(stats_so_far.chunks_new),
            logical_bytes: to_i64(stats_so_far.logical_bytes),
            new_raw_bytes: to_i64(stats_so_far.new_raw_bytes),
            new_stored_bytes: to_i64(partial_stored),
            files_read: to_i64(stats_so_far.files_read),
            files_reused: to_i64(stats_so_far.files_reused),
        };
        let conn = self
            .tree
            .take()
            .ok_or_else(|| StoreError::Io("the tree is already closed".into()))?;
        finish_tree(conn, meta, &dedup)
            .await
            .map_err(|e| StoreError::Io(e.to_string()))?;
        let sealed_path = self.staging.join("tree.zst");
        let (db, out) = (self.tree_path.clone(), sealed_path.clone());
        let sealed = blocking(move || {
            let sealed = arka_dedup::tree::seal_file(&db, &out).map_err(dedup_error)?;
            let _ = std::fs::remove_file(&db);
            Ok(sealed)
        })
        .await?;
        let sha_hex = hex(&sealed.sha256);
        // The tree as stored: `<version>.tree.zst`, or its `.age` when the destination
        // encrypts (the `.sha256` is the one of the file as stored, format §7).
        let clear_target = target.unsealed();
        let (target, upload, stored_sha, stored_size) =
            match self.repo.crypto.seal_file(&sealed_path).await? {
                Some((path, sha, size)) => (clear_target.sealed(), path, hex(&sha), size),
                None => (
                    clear_target,
                    sealed_path.clone(),
                    sha_hex.clone(),
                    sealed.size,
                ),
            };
        let sidecar = key(&format!("{}.sha256", target.as_str()))?;
        objects
            .put_bytes(
                &sidecar,
                format!("{stored_sha}  {}\n", target.file_name()).into_bytes(),
            )
            .await?;
        let tree_key = key(target.as_str())?;
        let stored = objects.put(&tree_key, &upload, ctx).await?;
        if stored.size.bytes() != stored_size {
            let _ = objects.delete(&tree_key).await;
            return Err(StoreError::Io(format!(
                "{tree_key}: {} bytes written, {} expected",
                stored.size.bytes(),
                stored_size
            )));
        }
        if upload != sealed_path {
            let _ = tokio::fs::remove_file(&upload).await;
        }
        // The clear tree stays in the local cache: the next copy of the plan detects its
        // changes without the password (ADR-013 §4).
        keep_last_tree(&self.tree_cache, &sealed_path, target.as_str()).await;
        let _ = tokio::fs::remove_file(&sealed_path).await;
        // 4. The references of the tree, for the space and the compaction.
        let named = self.named.take().unwrap_or_default();
        let cache = self.repo.cache.clone();
        let (tree_name, owner) = (target.as_str().to_owned(), self.plan.to_string());
        if let Err(e) = blocking(move || {
            lock(&cache)
                .add_tree(&tree_name, Some(&owner), named)
                .map_err(dedup_error)
        })
        .await
        {
            tracing::warn!(error = %e, "references of the tree not counted (rebuilt later)");
        }
        self.cleanup.release().await;
        let stats = DedupStats::new(DedupStatsParts {
            logical_bytes: ByteSize::new(stats_so_far.logical_bytes),
            new_raw_bytes: ByteSize::new(stats_so_far.new_raw_bytes),
            new_stored_bytes: ByteSize::new(partial_stored + stored_size),
            reused_bytes: ByteSize::new(
                stats_so_far
                    .logical_bytes
                    .saturating_sub(stats_so_far.new_raw_bytes),
            ),
            files_read: stats_so_far.files_read,
            files_reused: stats_so_far.files_reused,
            chunks_total: stats_so_far.chunks_total,
            chunks_new: stats_so_far.chunks_new,
            key: self.key,
            parent,
        })
        .map_err(|e| StoreError::Io(e.to_string()))?;
        let sha = |hex: &str| Sha256::new(hex).map_err(|e| StoreError::Io(e.to_string()));
        self.space_cache.forget(self.destination).await;
        Ok(CommittedVersion {
            file: target,
            tree_size: ByteSize::new(stored_size),
            sha256: sha(&sha_hex)?,
            stored_sha256: sha(&stored_sha)?,
            key: self.repo.crypto.seal_key(),
            stats,
        })
    }
}
