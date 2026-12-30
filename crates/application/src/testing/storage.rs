//! In-memory staging area + destination, and a fake archiver that writes into the staging.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{ByteSize, RunId, Sha256};
use arka_domain::tasks::RepoSubdir;
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncReadExt, AsyncWrite, Cursor};

use super::lock;
use crate::ports::{
    ArchiveError, ArchiveOptions, ArchiveSummary, ArchiveWriter, Archiver, ConnectorError,
    ConnectorErrorKind, Delivery, DestinationStore, EntryMeta, EntryStats, RepositoryStatus,
    StagingArea, StoreError, StoredFile, Transfer, TransferContext, VerifiedArchive,
};

type Buffer = Arc<Mutex<Vec<u8>>>;

/// Parent of the fake `staging/<run>` folders.
const STAGING_ROOT: &str = "/Users/test/Library/Caches/Arka/staging";

#[derive(Default)]
struct StoreState {
    /// Delivered files and sidecars of the destination, by repository path.
    files: BTreeMap<String, Vec<u8>>,
    /// Leftovers of interrupted deliveries (`.partial`…), by repository path.
    orphans: Vec<String>,
    /// Streams written with [`StagingArea::writer`].
    staging: BTreeMap<(RunId, String), Buffer>,
    /// Names ever opened with [`StagingArea::writer`] (they survive `cleanup`, so a test
    /// can check that a temporary file was used without keeping it alive).
    staging_written: BTreeSet<(RunId, String)>,
    /// Files written by the archiver at a [`StagingArea::path`], by absolute path.
    staged: BTreeMap<PathBuf, Vec<u8>>,
    unmounted: bool,
    /// The destination cannot be read in place (`local_file` is `None`): restores copy the
    /// version to the staging area first.
    remote: bool,
    free: u64,
    fail_store: Option<StoreError>,
    /// The versions are kept only encrypted and this destination is locked: reading them
    /// answers `StoreError::Locked`.
    locked: Option<String>,
}

/// The staging area and the default destination (repository root
/// `/Users/test/ArkaBackups`; 500 GB free by default).
pub struct MemoryStorage {
    root: PathBuf,
    state: Mutex<StoreState>,
}

impl Default for MemoryStorage {
    fn default() -> Self {
        Self {
            root: PathBuf::from("/Users/test/ArkaBackups"),
            state: Mutex::new(StoreState {
                free: 500_000_000_000,
                ..StoreState::default()
            }),
        }
    }
}

impl MemoryStorage {
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The destination behaves like a remote one (no `local_file`).
    pub fn remote_only(&self) {
        lock(&self.state).remote = true;
    }

    /// The destination becomes unreachable (an external disk that is not mounted).
    pub fn unmount(&self) {
        lock(&self.state).unmounted = true;
    }

    pub fn set_free(&self, bytes: u64) {
        lock(&self.state).free = bytes;
    }

    /// Reading a version answers `Locked(destination)` and nothing is read in place (an
    /// encrypted destination whose password was not given).
    pub fn lock_reads(&self, destination: &str) {
        let mut state = lock(&self.state);
        state.locked = Some(destination.to_owned());
        state.remote = true;
    }

    /// The next delivery to the destination fails with `error`.
    pub fn fail_store(&self, error: StoreError) {
        lock(&self.state).fail_store = Some(error);
    }

    pub fn put_file(&self, path: &str, bytes: &[u8]) {
        lock(&self.state)
            .files
            .insert(path.to_owned(), bytes.to_vec());
    }

    pub fn put_staging(&self, run: RunId, name: &str, bytes: &[u8]) {
        lock(&self.state)
            .staging
            .insert((run, name.to_owned()), Arc::new(Mutex::new(bytes.to_vec())));
    }

    /// Names ever opened with [`StagingArea::writer`] for `run`, in order (they survive
    /// `cleanup`: this is how a test sees that a temporary file was used).
    #[must_use]
    pub fn staging_written(&self, run: RunId) -> Vec<String> {
        lock(&self.state)
            .staging_written
            .iter()
            .filter(|(r, _)| *r == run)
            .map(|(_, name)| name.clone())
            .collect()
    }

    /// Simulates a `.partial` left in a plan folder by a crash.
    pub fn put_orphan_partial(&self, path: &str) {
        lock(&self.state).orphans.push(path.to_owned());
    }

    #[must_use]
    pub fn has_file(&self, path: &str) -> bool {
        lock(&self.state).files.contains_key(path)
    }

    #[must_use]
    pub fn file(&self, path: &str) -> Option<Vec<u8>> {
        lock(&self.state).files.get(path).cloned()
    }

    /// Delivered versions (`.zip`), without sidecars.
    #[must_use]
    pub fn zip_files(&self) -> Vec<String> {
        lock(&self.state)
            .files
            .keys()
            .filter(|k| k.ends_with(".zip"))
            .cloned()
            .collect()
    }

    /// No leftovers of interrupted deliveries in the destination.
    #[must_use]
    pub fn partials_is_empty(&self) -> bool {
        lock(&self.state).orphans.is_empty()
    }

    /// Nothing in the staging area (streams nor archives).
    #[must_use]
    pub fn staging_is_empty(&self) -> bool {
        let state = lock(&self.state);
        state.staging.is_empty() && state.staged.keys().all(|p| !p.starts_with(STAGING_ROOT))
    }

    fn mounted(&self) -> Result<(), StoreError> {
        if lock(&self.state).unmounted {
            Err(StoreError::Unavailable(self.root.display().to_string()))
        } else {
            Ok(())
        }
    }

    fn run_dir(run: RunId) -> PathBuf {
        Path::new(STAGING_ROOT).join(run.to_string())
    }

    /// Creates or replaces a file of the staging area (a fake encryptor's output).
    pub fn insert_staged(&self, path: &Path, bytes: Vec<u8>) {
        lock(&self.state).staged.insert(path.to_path_buf(), bytes);
    }

    pub(crate) fn write_staged(&self, path: &Path, bytes: Vec<u8>) -> Result<(), ArchiveError> {
        let mut state = lock(&self.state);
        match state.staged.get_mut(path) {
            Some(slot) => {
                *slot = bytes;
                Ok(())
            }
            None => Err(ArchiveError::Io(format!(
                "{} does not exist",
                path.display()
            ))),
        }
    }

    /// A file of the staging area: written by the archiver at a path, or streamed with
    /// [`StagingArea::writer`] (the same file in a real staging area).
    pub fn read_staged(&self, path: &Path) -> Option<Vec<u8>> {
        let state = lock(&self.state);
        if let Some(bytes) = state.staged.get(path).filter(|b| !b.is_empty()) {
            return Some(bytes.clone());
        }
        let streamed = state
            .staging
            .iter()
            .find(|((run, name), _)| Self::run_dir(*run).join(name) == path)
            .map(|(_, buffer)| lock(buffer).clone());
        streamed
            .or_else(|| {
                // A version read in place from the destination (`local_file`).
                let rel = path.strip_prefix(&self.root).ok()?;
                let key = rel.to_string_lossy().replace('\\', "/");
                state.files.get(&key).cloned()
            })
            .or_else(|| state.staged.get(path).cloned())
    }
}

/// An `AsyncWrite` appending to a shared buffer.
struct BufferWriter(Buffer);

impl AsyncWrite for BufferWriter {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        lock(&self.0).extend_from_slice(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[async_trait]
impl StagingArea for MemoryStorage {
    async fn free_space(&self) -> Result<ByteSize, StoreError> {
        Ok(ByteSize::new(lock(&self.state).free))
    }

    async fn dir(&self, run: RunId) -> Result<PathBuf, StoreError> {
        Ok(Self::run_dir(run))
    }

    async fn path(&self, run: RunId, name: &str) -> Result<PathBuf, StoreError> {
        let path = Self::run_dir(run).join(name);
        lock(&self.state).staged.insert(path.clone(), Vec::new());
        Ok(path)
    }

    async fn writer(
        &self,
        run: RunId,
        name: &str,
    ) -> Result<Box<dyn AsyncWrite + Unpin + Send>, StoreError> {
        let buffer: Buffer = Arc::default();
        let mut state = lock(&self.state);
        state.staging.insert((run, name.to_owned()), buffer.clone());
        state.staging_written.insert((run, name.to_owned()));
        Ok(Box::new(BufferWriter(buffer)))
    }

    async fn reader(
        &self,
        run: RunId,
        name: &str,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let state = lock(&self.state);
        let buffer = state
            .staging
            .get(&(run, name.to_owned()))
            .ok_or_else(|| StoreError::NotFound(name.to_owned()))?;
        let bytes = lock(buffer).clone();
        Ok(Box::new(Cursor::new(bytes)))
    }

    async fn cleanup(&self, run: RunId) -> Result<(), StoreError> {
        let dir = Self::run_dir(run);
        let mut state = lock(&self.state);
        state.staging.retain(|(r, _), _| *r != run);
        state.staged.retain(|path, _| !path.starts_with(&dir));
        Ok(())
    }

    async fn sha256(&self, path: &Path) -> Result<Sha256, StoreError> {
        self.read_staged(path)
            .map(|bytes| fake_sha256(&bytes))
            .ok_or_else(|| StoreError::NotFound(path.display().to_string()))
    }
}

#[async_trait]
impl DestinationStore for MemoryStorage {
    async fn status(&self) -> Result<RepositoryStatus, StoreError> {
        let state = lock(&self.state);
        Ok(RepositoryStatus {
            root: self.root.clone(),
            mounted: !state.unmounted,
            total: ByteSize::new(1_000_000_000_000),
            free: ByteSize::new(if state.unmounted { 0 } else { state.free }),
        })
    }

    async fn free_space(&self) -> Result<ByteSize, StoreError> {
        self.mounted()?;
        Ok(ByteSize::new(lock(&self.state).free))
    }

    async fn store(
        &self,
        file: &Path,
        target: &RepositoryPath,
        sha256: &Sha256,
        delivery: Delivery,
        ctx: &TransferContext,
    ) -> Result<StoredFile, StoreError> {
        self.mounted()?;
        if ctx.is_cancelled() {
            return Err(StoreError::Io("delivery cancelled".into()));
        }
        let mut state = lock(&self.state);
        if let Some(e) = state.fail_store.take() {
            return Err(e);
        }
        if state.files.contains_key(target.as_str()) {
            return Err(StoreError::Io(format!("{target} already exists")));
        }
        let bytes = match delivery {
            Delivery::Move => state.staged.remove(file),
            Delivery::Copy => state.staged.get(file).cloned(),
        }
        .ok_or_else(|| StoreError::NotFound(file.display().to_string()))?;
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let line = format!("{sha256}  {}\n", target.file_name());
        state
            .files
            .insert(format!("{target}.sha256"), line.into_bytes());
        state.files.insert(target.to_string(), bytes);
        drop(state);
        ctx.report(Transfer {
            bytes: size,
            items: 1,
            current_item: Some(target.file_name().to_owned()),
        });
        Ok(StoredFile {
            path: target.clone(),
            size: ByteSize::new(size),
        })
    }

    async fn delete(&self, path: &RepositoryPath) -> Result<(), StoreError> {
        self.mounted()?;
        let mut state = lock(&self.state);
        state.files.remove(&format!("{path}.sha256"));
        state.files.remove(&index_path(path));
        state
            .files
            .remove(path.as_str())
            .map(drop)
            .ok_or_else(|| StoreError::NotFound(path.to_string()))
    }

    async fn exists(&self, path: &RepositoryPath) -> Result<bool, StoreError> {
        Ok(self.has_file(path.as_str()))
    }

    async fn remove_orphans(&self, subdir: &RepoSubdir) -> Result<u32, StoreError> {
        let mut state = lock(&self.state);
        let before = state.orphans.len();
        let prefix = format!("{subdir}/");
        state.orphans.retain(|p| !p.starts_with(&prefix));
        Ok(u32::try_from(before - state.orphans.len()).unwrap_or(u32::MAX))
    }

    async fn store_index(
        &self,
        file: &Path,
        version: &RepositoryPath,
        delivery: Delivery,
    ) -> Result<(), StoreError> {
        self.mounted()?;
        let mut state = lock(&self.state);
        let bytes = match delivery {
            Delivery::Move => state.staged.remove(file),
            Delivery::Copy => state.staged.get(file).cloned(),
        }
        .ok_or_else(|| StoreError::NotFound(file.display().to_string()))?;
        state.files.insert(index_path(version), bytes);
        Ok(())
    }

    fn index_file(&self, version: &RepositoryPath) -> Option<PathBuf> {
        if lock(&self.state).remote {
            None
        } else {
            Some(self.root.join(index_path(version)))
        }
    }

    fn local_file(&self, path: &RepositoryPath) -> Option<PathBuf> {
        if lock(&self.state).remote {
            None
        } else {
            Some(self.root.join(path.as_str()))
        }
    }

    async fn read_meta(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        self.mounted()?;
        Ok(self.file(&format!("{}/{name}", crate::ports::META_DIR)))
    }

    async fn write_meta(&self, name: &str, bytes: Vec<u8>) -> Result<(), StoreError> {
        self.mounted()?;
        if !crate::ports::valid_meta_name(name) {
            return Err(StoreError::Io(format!("invalid name {name}")));
        }
        self.put_file(&format!("{}/{name}", crate::ports::META_DIR), &bytes);
        Ok(())
    }

    async fn open(
        &self,
        path: &RepositoryPath,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        self.mounted()?;
        if let Some(id) = lock(&self.state).locked.clone() {
            return Err(StoreError::Locked(id));
        }
        let bytes = self
            .file(path.as_str())
            .ok_or_else(|| StoreError::NotFound(path.to_string()))?;
        Ok(Box::new(Cursor::new(bytes)))
    }
}

/// Repository path of the sidecar index of a version.
#[must_use]
pub fn index_path(version: &RepositoryPath) -> String {
    let name = crate::ports::index_sidecar_name(version.file_name(), false);
    match version.as_str().rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/{name}"),
        None => name,
    }
}

/// A fake per-entry digest: `fake_sha256` as bytes.
fn fake_digest(bytes: &[u8]) -> [u8; 32] {
    let hex = fake_sha256(bytes);
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = hex
            .as_str()
            .get(i * 2..i * 2 + 2)
            .and_then(|h| u8::from_str_radix(h, 16).ok())
            .unwrap_or(0);
    }
    out
}

/// A fake SHA-256: 64 hex chars derived from the content.
#[must_use]
pub fn fake_sha256(bytes: &[u8]) -> Sha256 {
    let mut hex = String::with_capacity(64);
    for seed in 0u8..4 {
        let mut h = DefaultHasher::new();
        (seed, bytes).hash(&mut h);
        hex.push_str(&format!("{:016x}", h.finish()));
    }
    Sha256::new(hex).unwrap_or_else(|_| unreachable!("64 hex chars"))
}

#[derive(Default)]
struct ArchiverState {
    corrupt: bool,
}

/// Writes a trivial "zip" (`name\0len\0bytes…`) into a [`MemoryStorage`] staging file.
pub struct FakeArchiver {
    store: Arc<MemoryStorage>,
    state: Mutex<ArchiverState>,
}

impl FakeArchiver {
    #[must_use]
    pub fn new(store: Arc<MemoryStorage>) -> Self {
        Self {
            store,
            state: Mutex::default(),
        }
    }

    /// The next verification reports a CRC error.
    pub fn corrupt_on_verify(&self) {
        lock(&self.state).corrupt = true;
    }
}

struct FakeWriter {
    store: Arc<MemoryStorage>,
    path: PathBuf,
    data: Vec<u8>,
    entries: u64,
    original: u64,
    /// Compressed size (half) of each entry.
    sizes: Vec<(String, u64)>,
}

impl FakeWriter {
    fn append(&mut self, name: &str, bytes: &[u8]) -> Result<(), ArchiveError> {
        self.data.extend_from_slice(name.as_bytes());
        self.data.push(0);
        self.data
            .extend_from_slice(bytes.len().to_string().as_bytes());
        self.data.push(0);
        // Store compressed by half, so stored < original as with a real zip.
        self.data.extend_from_slice(&bytes[..bytes.len() / 2]);
        self.entries += 1;
        self.original += u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        self.sizes
            .push((name.to_owned(), u64::try_from(bytes.len() / 2).unwrap_or(0)));
        self.store.write_staged(&self.path, self.data.clone())
    }
}

fn source_error(e: &io::Error) -> ArchiveError {
    let kind = if e.kind() == io::ErrorKind::NotFound {
        ConnectorErrorKind::NotFound
    } else {
        ConnectorErrorKind::Network
    };
    ArchiveError::Source(ConnectorError::new(kind, e.to_string()))
}

#[async_trait]
impl ArchiveWriter for FakeWriter {
    async fn add_entry(
        &mut self,
        name: &str,
        _meta: EntryMeta,
        mut reader: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
    ) -> Result<EntryStats, ArchiveError> {
        // Like the real writer: `a\b` is stored as `a%5Cb`, so both cannot be in one zip.
        let stored = |n: &str| n.replace('\\', "%5C");
        if self.sizes.iter().any(|(n, _)| stored(n) == stored(name)) {
            return Err(ArchiveError::Source(ConnectorError::new(
                ConnectorErrorKind::InvalidInput,
                format!("duplicate zip entry: {name}"),
            )));
        }
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            if ctx.is_cancelled() {
                return Err(ArchiveError::Cancelled);
            }
            let n = reader
                .read(&mut chunk)
                .await
                .map_err(|e| source_error(&e))?;
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..n]);
            ctx.report(Transfer {
                bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                items: 0,
                current_item: Some(name.to_owned()),
            });
        }
        self.append(name, &bytes)?;
        Ok(EntryStats {
            bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            crc32: Some(u32::try_from(bytes.len() % 65_521).unwrap_or(0)),
            sha256: Some(fake_digest(&bytes)),
        })
    }

    async fn entry_sizes(&mut self) -> Result<Vec<(String, u64)>, ArchiveError> {
        Ok(self.sizes.clone())
    }

    async fn add_bytes(&mut self, name: &str, bytes: Vec<u8>) -> Result<EntryStats, ArchiveError> {
        self.append(name, &bytes)?;
        Ok(EntryStats {
            bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            ..EntryStats::default()
        })
    }

    async fn finish(self: Box<Self>) -> Result<ArchiveSummary, ArchiveError> {
        Ok(ArchiveSummary {
            entries: self.entries,
            original_size: ByteSize::new(self.original),
            stored_size: ByteSize::new(u64::try_from(self.data.len()).unwrap_or(u64::MAX)),
        })
    }
}

#[async_trait]
impl Archiver for FakeArchiver {
    async fn begin(
        &self,
        path: &Path,
        _options: &ArchiveOptions,
    ) -> Result<Box<dyn ArchiveWriter>, ArchiveError> {
        self.store.write_staged(path, Vec::new())?;
        Ok(Box::new(FakeWriter {
            store: self.store.clone(),
            path: path.to_owned(),
            data: Vec::new(),
            entries: 0,
            original: 0,
            sizes: Vec::new(),
        }))
    }

    async fn verify(
        &self,
        path: &Path,
        ctx: &TransferContext,
    ) -> Result<VerifiedArchive, ArchiveError> {
        if ctx.is_cancelled() {
            return Err(ArchiveError::Cancelled);
        }
        let bytes = self
            .store
            .read_staged(path)
            .ok_or_else(|| ArchiveError::Io(format!("{} not found", path.display())))?;
        if std::mem::take(&mut lock(&self.state).corrupt) {
            return Err(ArchiveError::Corrupt("CRC mismatch in entry 1".into()));
        }
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        ctx.report(Transfer {
            bytes: size,
            items: 1,
            current_item: None,
        });
        Ok(VerifiedArchive {
            sha256: fake_sha256(&bytes),
            entries: u64::try_from(bytes.iter().filter(|b| **b == 0).count() / 2)
                .unwrap_or(u64::MAX),
            size: ByteSize::new(size),
        })
    }
}
