//! In-memory fakes of the file explorer ports and [`FilesTestEnv`], the explorer wired over
//! the application [`TestEnv`].
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use arka_domain::inventory::AccessKind;
use arka_domain::tasks::RemotePath;
use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use futures::io::{AsyncRead, AsyncReadExt, Cursor};

use super::FilesContext;
use super::dto::{FsTransferDto, FsTransferKindDto, FsTransferStateDto};
use super::ports::{
    ByteRange, ContentHasher, LocalFileInspector, LocalItem, Precondition, RemoteFs,
    RemoteFsRegistry, RemoveStats, TransferJob, TransferQueue,
};
use crate::bus::{CommandBus, QueryBus};
use crate::dto::{EntryKind, timestamp};
use crate::error::AppError;
use crate::ops::testing::RecordingActivity;
use crate::ports::{
    ConnectorError, ConnectorErrorKind, EntryMeta, FileStat, RemoteEntry, RemoteStat,
    ResolvedAccess, TransferContext,
};
use crate::testing::TestEnv;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// FNV-1a 64, hex: a stand-in for SHA-256 in the tests.
#[derive(Debug, Clone, Copy, Default)]
pub struct FakeHasher;

impl ContentHasher for FakeHasher {
    fn sha256(&self, bytes: &[u8]) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        format!("{h:016x}")
    }
}

#[derive(Debug, Clone)]
enum Node {
    Dir {
        mtime: DateTime<Utc>,
    },
    File {
        bytes: Vec<u8>,
        mtime: DateTime<Utc>,
        mode: u32,
    },
}

#[derive(Debug, Default)]
struct FsState {
    nodes: BTreeMap<String, Node>,
    /// The next call fails with this error.
    fail_next: Option<ConnectorError>,
    /// Bumped by every write, so two writes never share a modification time.
    tick: i64,
}

/// A whole server in memory: `/` and `/home/deploy` exist.
#[derive(Debug, Clone)]
pub struct MemoryFs {
    kind: AccessKind,
    state: Arc<Mutex<FsState>>,
}

fn epoch() -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp(1_764_000_000, 0).unwrap()
}

fn parent_of(path: &str) -> String {
    match path.rsplit_once('/') {
        Some(("", _)) | None => "/".to_owned(),
        Some((dir, _)) => dir.to_owned(),
    }
}

fn err(kind: ConnectorErrorKind, message: impl Into<String>) -> ConnectorError {
    ConnectorError::new(kind, message)
}

impl MemoryFs {
    #[must_use]
    pub fn new(kind: AccessKind) -> Self {
        let fs = Self {
            kind,
            state: Arc::new(Mutex::new(FsState::default())),
        };
        fs.mkdir_p("/home/deploy");
        fs
    }

    pub fn mkdir_p(&self, path: &str) {
        let mut s = lock(&self.state);
        s.nodes.insert("/".into(), Node::Dir { mtime: epoch() });
        let mut current = String::new();
        for part in path.split('/').filter(|p| !p.is_empty()) {
            current.push('/');
            current.push_str(part);
            s.nodes
                .entry(current.clone())
                .or_insert(Node::Dir { mtime: epoch() });
        }
    }

    /// Writes a file as someone else on the server would (a new modification time).
    pub fn put(&self, path: &str, bytes: &[u8]) {
        self.mkdir_p(&parent_of(path));
        let mut s = lock(&self.state);
        s.tick += 1;
        let mtime = epoch() + TimeDelta::seconds(s.tick);
        s.nodes.insert(
            path.into(),
            Node::File {
                bytes: bytes.to_vec(),
                mtime,
                mode: 0o644,
            },
        );
    }

    pub fn chmod(&self, path: &str, new_mode: u32) {
        if let Some(Node::File { mode, .. }) = lock(&self.state).nodes.get_mut(path) {
            *mode = new_mode;
        }
    }

    #[must_use]
    pub fn get(&self, path: &str) -> Option<Vec<u8>> {
        match lock(&self.state).nodes.get(path) {
            Some(Node::File { bytes, .. }) => Some(bytes.clone()),
            _ => None,
        }
    }

    #[must_use]
    pub fn mode(&self, path: &str) -> Option<u32> {
        match lock(&self.state).nodes.get(path) {
            Some(Node::File { mode, .. }) => Some(*mode),
            _ => None,
        }
    }

    #[must_use]
    pub fn exists(&self, path: &str) -> bool {
        lock(&self.state).nodes.contains_key(path)
    }

    /// Every path (temporary files included), sorted.
    #[must_use]
    pub fn paths(&self) -> Vec<String> {
        lock(&self.state).nodes.keys().cloned().collect()
    }

    pub fn fail_next(&self, kind: ConnectorErrorKind) {
        lock(&self.state).fail_next = Some(err(kind, "injected"));
    }

    fn check(&self) -> Result<(), ConnectorError> {
        match lock(&self.state).fail_next.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn stat_of(node: &Node) -> RemoteStat {
        match node {
            Node::Dir { mtime } => RemoteStat {
                is_dir: true,
                size: 0,
                modified: Some(*mtime),
            },
            Node::File { bytes, mtime, .. } => RemoteStat {
                is_dir: false,
                size: bytes.len() as u64,
                modified: Some(*mtime),
            },
        }
    }

    fn children(nodes: &BTreeMap<String, Node>, dir: &str) -> Vec<String> {
        nodes
            .keys()
            .filter(|k| k.as_str() != "/" && k.as_str() != dir && parent_of(k) == dir)
            .cloned()
            .collect()
    }
}

#[async_trait]
impl RemoteFs for MemoryFs {
    fn supports(&self, access: AccessKind) -> bool {
        access == self.kind
    }

    async fn home(&self, _conn: &ResolvedAccess) -> Result<RemotePath, ConnectorError> {
        self.check()?;
        Ok(RemotePath::new("/home/deploy").unwrap())
    }

    async fn list(
        &self,
        _conn: &ResolvedAccess,
        dir: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError> {
        self.check()?;
        let s = lock(&self.state);
        match s.nodes.get(dir.as_str()) {
            Some(Node::Dir { .. }) => {}
            Some(_) => return Err(err(ConnectorErrorKind::InvalidInput, "not a folder")),
            None => return Err(err(ConnectorErrorKind::NotFound, dir.as_str())),
        }
        Ok(Self::children(&s.nodes, dir.as_str())
            .into_iter()
            .map(|path| {
                let node = &s.nodes[&path];
                let st = Self::stat_of(node);
                let mode = match node {
                    Node::File { mode, .. } => Some(*mode),
                    Node::Dir { .. } => Some(0o755),
                };
                RemoteEntry {
                    relative: path.rsplit('/').next().unwrap_or_default().to_owned(),
                    path,
                    kind: if st.is_dir {
                        EntryKind::Directory
                    } else {
                        EntryKind::File
                    },
                    size: st.size,
                    modified: st.modified,
                    mode,
                    stat: FileStat {
                        mode,
                        ..FileStat::default()
                    },
                }
            })
            .collect())
    }

    async fn stat(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Option<RemoteStat>, ConnectorError> {
        self.check()?;
        Ok(lock(&self.state)
            .nodes
            .get(path.as_str())
            .map(Self::stat_of))
    }

    async fn read(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
        range: Option<ByteRange>,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError> {
        self.check()?;
        let s = lock(&self.state);
        let bytes = match s.nodes.get(path.as_str()) {
            Some(Node::File { bytes, .. }) => bytes.clone(),
            Some(Node::Dir { .. }) => {
                return Err(err(ConnectorErrorKind::InvalidInput, "a folder"));
            }
            None => return Err(err(ConnectorErrorKind::NotFound, path.as_str())),
        };
        let slice = match range {
            None => bytes,
            Some(r) => {
                let start = usize::try_from(r.offset)
                    .unwrap_or(usize::MAX)
                    .min(bytes.len());
                let end = r.length.map_or(bytes.len(), |l| {
                    start
                        .saturating_add(usize::try_from(l).unwrap_or(usize::MAX))
                        .min(bytes.len())
                });
                bytes[start..end].to_vec()
            }
        };
        Ok(Box::new(Cursor::new(slice)))
    }

    async fn write_atomic(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
        meta: &EntryMeta,
        mut data: Box<dyn AsyncRead + Unpin + Send>,
        expect: Precondition,
        ctx: &TransferContext,
    ) -> Result<RemoteStat, ConnectorError> {
        self.check()?;
        let parent = parent_of(path.as_str());
        let previous = {
            let s = lock(&self.state);
            if !matches!(s.nodes.get(&parent), Some(Node::Dir { .. })) {
                return Err(err(ConnectorErrorKind::NotFound, parent));
            }
            s.nodes.get(path.as_str()).cloned()
        };
        check_precondition(previous.as_ref(), &expect)?;
        let mut bytes = Vec::new();
        data.read_to_end(&mut bytes)
            .await
            .map_err(|e| err(ConnectorErrorKind::Network, e.to_string()))?;
        ctx.check()?;
        let mut s = lock(&self.state);
        // Checked again right before the rename.
        check_precondition(s.nodes.get(path.as_str()), &expect)?;
        s.tick += 1;
        let mtime = meta
            .modified
            .unwrap_or_else(|| epoch() + TimeDelta::seconds(s.tick));
        let mode = meta.unix_mode.unwrap_or(match &previous {
            Some(Node::File { mode, .. }) => *mode,
            _ => 0o644,
        });
        let node = Node::File { bytes, mtime, mode };
        let stat = Self::stat_of(&node);
        s.nodes.insert(path.to_string(), node);
        Ok(stat)
    }

    async fn create_dir(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<(), ConnectorError> {
        self.check()?;
        let mut s = lock(&self.state);
        if s.nodes.contains_key(path.as_str()) {
            return Err(err(ConnectorErrorKind::Conflict, "exists"));
        }
        if !matches!(
            s.nodes.get(&parent_of(path.as_str())),
            Some(Node::Dir { .. })
        ) {
            return Err(err(ConnectorErrorKind::NotFound, "no parent"));
        }
        s.nodes
            .insert(path.to_string(), Node::Dir { mtime: epoch() });
        Ok(())
    }

    async fn rename(
        &self,
        _conn: &ResolvedAccess,
        from: &RemotePath,
        to: &RemotePath,
        overwrite: bool,
    ) -> Result<(), ConnectorError> {
        self.check()?;
        let mut s = lock(&self.state);
        if !s.nodes.contains_key(from.as_str()) {
            return Err(err(ConnectorErrorKind::NotFound, from.as_str()));
        }
        if s.nodes.contains_key(to.as_str()) && !overwrite {
            return Err(err(ConnectorErrorKind::Conflict, "exists"));
        }
        let prefix = format!("{}/", from.as_str());
        let moved: Vec<String> = s
            .nodes
            .keys()
            .filter(|k| k.as_str() == from.as_str() || k.starts_with(&prefix))
            .cloned()
            .collect();
        for key in moved {
            let node = s.nodes.remove(&key).unwrap();
            let new_key = format!("{}{}", to.as_str(), &key[from.as_str().len()..]);
            s.nodes.insert(new_key, node);
        }
        Ok(())
    }

    async fn remove(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
        recursive: bool,
        ctx: &TransferContext,
    ) -> Result<RemoveStats, ConnectorError> {
        self.check()?;
        let mut s = lock(&self.state);
        let Some(node) = s.nodes.get(path.as_str()).cloned() else {
            return Err(err(ConnectorErrorKind::NotFound, path.as_str()));
        };
        let prefix = format!("{}/", path.as_str());
        let inside: Vec<String> = s
            .nodes
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        if matches!(node, Node::Dir { .. }) && !inside.is_empty() && !recursive {
            return Err(err(ConnectorErrorKind::InvalidInput, "not empty"));
        }
        let mut stats = RemoveStats::default();
        for key in inside
            .iter()
            .rev()
            .chain(std::iter::once(&path.to_string()))
        {
            ctx.check()?;
            match s.nodes.remove(key) {
                Some(Node::Dir { .. }) => stats.dirs += 1,
                Some(Node::File { bytes, .. }) => {
                    stats.files += 1;
                    stats.bytes += bytes.len() as u64;
                }
                None => {}
            }
        }
        Ok(stats)
    }
}

fn check_precondition(current: Option<&Node>, expect: &Precondition) -> Result<(), ConnectorError> {
    let conflict = || Err(err(ConnectorErrorKind::Conflict, "the file changed"));
    match (expect, current) {
        (Precondition::Any, _) | (Precondition::NotExists, None) => Ok(()),
        (Precondition::NotExists, Some(_)) => conflict(),
        (Precondition::Unchanged { .. }, None | Some(Node::Dir { .. })) => conflict(),
        (
            Precondition::Unchanged {
                size,
                modified,
                sha256,
            },
            Some(Node::File { bytes, mtime, .. }),
        ) => {
            let same = bytes.len() as u64 == *size
                && modified.is_none_or(|m| m == *mtime)
                && sha256
                    .as_ref()
                    .is_none_or(|h| *h == FakeHasher.sha256(bytes));
            if same { Ok(()) } else { conflict() }
        }
    }
}

/// Every job queued, in order (nothing runs).
#[derive(Debug, Default)]
pub struct RecordingQueue {
    jobs: Mutex<Vec<(String, TransferJob)>>,
    cancelled: Mutex<Vec<String>>,
}

impl RecordingQueue {
    #[must_use]
    pub fn jobs(&self) -> Vec<TransferJob> {
        lock(&self.jobs).iter().map(|(_, j)| j.clone()).collect()
    }

    #[must_use]
    pub fn cancelled(&self) -> Vec<String> {
        lock(&self.cancelled).clone()
    }
}

impl TransferQueue for RecordingQueue {
    fn enqueue(&self, _server_name: &str, job: TransferJob) -> String {
        let mut jobs = lock(&self.jobs);
        let id = format!("job-{}", jobs.len() + 1);
        jobs.push((id.clone(), job));
        id
    }

    fn list(&self) -> Vec<FsTransferDto> {
        lock(&self.jobs)
            .iter()
            .map(|(id, job)| FsTransferDto {
                id: id.clone(),
                server_id: match job {
                    TransferJob::Upload { conn, .. }
                    | TransferJob::Download { conn, .. }
                    | TransferJob::Delete { conn, .. } => conn.server_id.to_string(),
                },
                server_name: String::new(),
                kind: match job {
                    TransferJob::Upload { .. } => FsTransferKindDto::Upload,
                    TransferJob::Download { .. } => FsTransferKindDto::Download,
                    TransferJob::Delete { .. } => FsTransferKindDto::Delete,
                },
                label: id.clone(),
                from: String::new(),
                to: String::new(),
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
                created_at: timestamp(epoch()),
                finished_at: None,
            })
            .collect()
    }

    fn cancel(&self, id: &str) -> bool {
        let known = lock(&self.jobs).iter().any(|(j, _)| j == id);
        if known {
            lock(&self.cancelled).push(id.to_owned());
        }
        known
    }

    fn retry(&self, id: &str) -> Result<(), AppError> {
        if lock(&self.jobs).iter().any(|(j, _)| j == id) {
            Ok(())
        } else {
            Err(AppError::not_found("transfer", id))
        }
    }

    fn clear_finished(&self) {}
}

/// Dropped items by path.
#[derive(Debug, Default)]
pub struct FakeLocalInspector {
    items: Mutex<BTreeMap<PathBuf, LocalItem>>,
}

impl FakeLocalInspector {
    pub fn add(&self, path: &str, is_dir: bool, size: u64, files: u64) {
        let path = PathBuf::from(path);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        lock(&self.items).insert(
            path.clone(),
            LocalItem {
                path,
                name,
                is_dir,
                size,
                files,
            },
        );
    }
}

#[async_trait]
impl LocalFileInspector for FakeLocalInspector {
    async fn inspect(&self, path: &Path) -> Result<LocalItem, ConnectorError> {
        lock(&self.items)
            .get(path)
            .cloned()
            .ok_or_else(|| err(ConnectorErrorKind::NotFound, path.display().to_string()))
    }
}

/// The explorer over the application fakes: an SFTP server (`sftp`) and this computer
/// (`local`) in memory.
pub struct FilesTestEnv {
    pub env: TestEnv,
    pub sftp: MemoryFs,
    pub local_fs: MemoryFs,
    pub queue: Arc<RecordingQueue>,
    pub local: Arc<FakeLocalInspector>,
    pub activity: Arc<RecordingActivity>,
    pub ctx: FilesContext,
    pub commands: CommandBus,
    pub queries: QueryBus,
}

impl Default for FilesTestEnv {
    fn default() -> Self {
        Self::new()
    }
}

impl FilesTestEnv {
    #[must_use]
    pub fn new() -> Self {
        let env = TestEnv::new();
        let sftp = MemoryFs::new(AccessKind::Sftp);
        let local_fs = MemoryFs::new(AccessKind::Local);
        let queue = Arc::new(RecordingQueue::default());
        let local = Arc::new(FakeLocalInspector::default());
        let activity = Arc::new(RecordingActivity::default());
        let ctx = FilesContext {
            servers: env.servers.clone(),
            plans: env.plans.clone(),
            secrets: env.secrets.clone(),
            fs: Arc::new(
                RemoteFsRegistry::new()
                    .with(Arc::new(sftp.clone()))
                    .with(Arc::new(local_fs.clone())),
            ),
            transfers: queue.clone(),
            local: local.clone(),
            hasher: Arc::new(FakeHasher),
            activity: activity.clone(),
            catalog: env.catalog.clone(),
            versions: env.versions.clone(),
            index: env.restore.index.clone(),
            archives: env.restore.archives.clone(),
            destination: env.store.clone(),
            clock: env.clock.clone(),
        };
        let commands =
            super::register_commands(CommandBus::builder_without_transactions(), &ctx).build();
        let queries = super::register_queries(QueryBus::builder(), &ctx).build();
        Self {
            env,
            sftp,
            local_fs,
            queue,
            local,
            activity,
            ctx,
            commands,
            queries,
        }
    }
}
