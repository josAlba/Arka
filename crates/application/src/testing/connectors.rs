//! Programmable connectors: a MySQL-like dumper, a file tree and an access tester.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use arka_domain::inventory::AccessKind;
use arka_domain::shared::ByteSize;
use arka_domain::tasks::{DbName, RemotePath, TableSelection};
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncWrite, AsyncWriteExt, Cursor};
use futures::stream;
use tokio_util::sync::CancellationToken;

use super::lock;
use crate::dto::{DbEngine, EntryKind, TableKind};
use crate::ports::{
    AccessTestReport, AccessTester, ConnectorError, ConnectorErrorKind, DatabaseDumper,
    DatabaseInfo, DbCatalog, DumpStats, FileFilter, FileListing, FileSource, RemoteEntry,
    ResolvedAccess, TableDumpStats, TableInfo, Transfer, TransferContext,
};

struct DumperState {
    sql: Vec<u8>,
    tables: Vec<(String, u64)>,
    estimate: Option<u64>,
    failures: VecDeque<ConnectorError>,
    /// Dumps that hang forever (a stuck server), one per call.
    hangs: u32,
    dumps: u32,
}

/// Dumps a fixed SQL text. Failures can be scripted per call.
pub struct FakeDumper {
    state: Mutex<DumperState>,
}

impl Default for FakeDumper {
    fn default() -> Self {
        Self {
            state: Mutex::new(DumperState {
                sql: b"-- Arka dump\nCREATE TABLE orders (id INT);\nINSERT INTO orders VALUES (1),(2);\n"
                    .repeat(50),
                tables: vec![("orders".into(), 4096), ("users".into(), 1024)],
                estimate: None,
                failures: VecDeque::new(),
                hangs: 0,
                dumps: 0,
            }),
        }
    }
}

impl FakeDumper {
    pub fn set_tables(&self, tables: &[(&str, u64)]) {
        lock(&self.state).tables = tables.iter().map(|(n, s)| ((*n).to_owned(), *s)).collect();
    }

    pub fn set_estimate(&self, bytes: u64) {
        lock(&self.state).estimate = Some(bytes);
    }

    /// The next dump fails with `error` (queue: one failure per call).
    pub fn fail_next_dump(&self, error: ConnectorError) {
        lock(&self.state).failures.push_back(error);
    }

    /// The next dump writes a little and then never finishes (ignoring the cancellation).
    pub fn hang_next_dump(&self) {
        lock(&self.state).hangs += 1;
    }

    #[must_use]
    pub fn dumps(&self) -> u32 {
        lock(&self.state).dumps
    }

    #[must_use]
    pub fn sql_len(&self) -> u64 {
        u64::try_from(lock(&self.state).sql.len()).unwrap_or(u64::MAX)
    }
}

#[async_trait]
impl DatabaseDumper for FakeDumper {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::MySql
    }

    async fn list_databases(
        &self,
        _conn: &ResolvedAccess,
    ) -> Result<Vec<DatabaseInfo>, ConnectorError> {
        let tables = lock(&self.state).tables.clone();
        Ok(vec![DatabaseInfo {
            name: "shop".into(),
            size: Some(ByteSize::new(tables.iter().map(|(_, s)| s).sum())),
            tables: u32::try_from(tables.len()).ok(),
        }])
    }

    async fn inspect(
        &self,
        _conn: &ResolvedAccess,
        _db: &DbName,
    ) -> Result<DbCatalog, ConnectorError> {
        Ok(DbCatalog {
            engine: DbEngine::Mysql,
            server_version: "8.4.3".into(),
            tables: lock(&self.state)
                .tables
                .iter()
                .map(|(name, size)| TableInfo {
                    name: name.clone(),
                    kind: TableKind::Table,
                    rows: Some(size / 100),
                    size: ByteSize::new(*size),
                })
                .collect(),
        })
    }

    async fn estimate(
        &self,
        _conn: &ResolvedAccess,
        _db: &DbName,
        _selection: &TableSelection,
    ) -> Result<ByteSize, ConnectorError> {
        let state = lock(&self.state);
        let sql = u64::try_from(state.sql.len()).unwrap_or(u64::MAX);
        Ok(ByteSize::new(state.estimate.unwrap_or(sql)))
    }

    async fn dump(
        &self,
        _conn: &ResolvedAccess,
        _db: &DbName,
        _selection: &TableSelection,
        out: &mut (dyn AsyncWrite + Unpin + Send),
        ctx: &TransferContext,
    ) -> Result<DumpStats, ConnectorError> {
        let (sql, tables, failure, hang) = {
            let mut state = lock(&self.state);
            state.dumps += 1;
            let hang = state.hangs > 0;
            state.hangs = state.hangs.saturating_sub(1);
            (
                state.sql.clone(),
                state.tables.clone(),
                state.failures.pop_front(),
                hang,
            )
        };
        ctx.check()?;
        if hang {
            let _ = out.write_all(&sql[..sql.len() / 3]).await;
            futures::future::pending::<()>().await;
        }
        if let Some(error) = failure {
            // Write something first: the staging must still be cleaned.
            let _ = out.write_all(&sql[..sql.len() / 3]).await;
            return Err(error);
        }
        for (i, chunk) in sql.chunks(512).enumerate() {
            ctx.check()?;
            out.write_all(chunk)
                .await
                .map_err(|e| ConnectorError::new(ConnectorErrorKind::DiskFull, e.to_string()))?;
            ctx.report(Transfer {
                bytes: u64::try_from((i + 1) * 512)
                    .unwrap_or(u64::MAX)
                    .min(sql.len() as u64),
                items: 0,
                current_item: Some("orders".into()),
            });
        }
        let bytes = u64::try_from(sql.len()).unwrap_or(u64::MAX);
        let count = u64::try_from(tables.len()).unwrap_or(1).max(1);
        let per_table = tables
            .iter()
            .map(|(name, _)| TableDumpStats {
                name: name.clone(),
                rows: 100 / count,
                bytes: bytes / count,
                detail: crate::ports::TableDumpDetail {
                    engine: Some("InnoDB".into()),
                    sha256: Some(format!("{:064x}", name.len())),
                    ..crate::ports::TableDumpDetail::default()
                },
            })
            .collect();
        Ok(DumpStats {
            engine: DbEngine::Mysql,
            server_version: "8.4.3".into(),
            tables: u32::try_from(tables.len()).unwrap_or(u32::MAX),
            rows: 100,
            bytes,
            per_table,
            objects: Vec::new(),
        })
    }
}

#[derive(Default)]
struct FilesState {
    files: BTreeMap<String, Vec<u8>>,
    /// Listed but gone when opened.
    vanish_on_open: BTreeSet<String>,
    /// Opened, but gone while being read.
    vanish_on_read: BTreeSet<String>,
    /// Network failures on open, one per call.
    open_failures: VecDeque<ConnectorError>,
    /// Paths the listing cannot read: yielded as error items after the entries.
    listing_errors: Vec<ConnectorError>,
    /// Content served when opened, different from the listed one (changed while copied).
    changed: BTreeMap<String, Vec<u8>>,
    read_failures: BTreeSet<String>,
    opened: BTreeMap<String, usize>,
    reject_prefetch: bool,
}

/// A file tree in memory (absolute paths).
#[derive(Default)]
pub struct FakeFileSource {
    state: Mutex<FilesState>,
}

impl FakeFileSource {
    pub fn reject_prefetch(&self) {
        lock(&self.state).reject_prefetch = true;
    }
    pub fn fail_read_once(&self, path: &str) {
        lock(&self.state).read_failures.insert(path.to_owned());
    }

    pub fn opened(&self, path: &str) -> usize {
        lock(&self.state).opened.get(path).copied().unwrap_or(0)
    }
    pub fn add_file(&self, path: &str, bytes: &[u8]) {
        lock(&self.state)
            .files
            .insert(path.to_owned(), bytes.to_vec());
    }

    /// The file is listed but deleted before it is opened.
    pub fn vanish_on_open(&self, path: &str) {
        lock(&self.state).vanish_on_open.insert(path.to_owned());
    }

    /// The file disappears while it is being read.
    pub fn vanish_on_read(&self, path: &str) {
        lock(&self.state).vanish_on_read.insert(path.to_owned());
    }

    /// The file changes between the listing and the copy: `bytes` are what is read.
    pub fn change_on_read(&self, path: &str, bytes: &[u8]) {
        lock(&self.state)
            .changed
            .insert(path.to_owned(), bytes.to_vec());
    }

    pub fn fail_next_open(&self, error: ConnectorError) {
        lock(&self.state).open_failures.push_back(error);
    }

    /// The listing meets a path it cannot read (e.g. a folder without permission): the
    /// error is an item of the stream and the listing goes on.
    pub fn fail_in_listing(&self, error: ConnectorError) {
        lock(&self.state).listing_errors.push(error);
    }
}

fn entry(root: &str, path: &str, kind: EntryKind, size: u64) -> RemoteEntry {
    let relative = path
        .strip_prefix(root)
        .unwrap_or(path)
        .trim_start_matches('/')
        .to_owned();
    RemoteEntry {
        path: path.to_owned(),
        relative,
        kind,
        size,
        modified: None,
        mode: Some(0o644),
        stat: crate::ports::FileStat {
            uid: Some(501),
            gid: Some(20),
            owner: Some("ana".into()),
            group: Some("staff".into()),
            mode: Some(0o644),
            ..crate::ports::FileStat::default()
        },
    }
}

/// A reader that fails with `NotFound` after the first bytes.
struct VanishingReader(bool);

struct BrokenReader(bool);

impl AsyncRead for BrokenReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        if !self.0 {
            self.0 = true;
            let n = buf.len().min(3);
            buf[..n].fill(b'x');
            return Poll::Ready(Ok(n));
        }
        Poll::Ready(Err(io::Error::new(
            io::ErrorKind::ConnectionReset,
            "injected source disconnect",
        )))
    }
}

impl AsyncRead for VanishingReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        if self.0 {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::NotFound,
                "file vanished",
            )));
        }
        self.0 = true;
        let n = buf.len().min(3);
        buf[..n].fill(b'x');
        Poll::Ready(Ok(n))
    }
}

#[async_trait]
impl FileSource for FakeFileSource {
    fn prepare_entries(
        &self,
        _: &ResolvedAccess,
        entries: Arc<[RemoteEntry]>,
        _: &CancellationToken,
    ) -> Option<crate::ports::PreparedEntries> {
        if !lock(&self.state).reject_prefetch {
            return None;
        }
        let entries = entries
            .iter()
            .cloned()
            .map(|entry| {
                (
                    entry,
                    Err(ConnectorError::new(
                        ConnectorErrorKind::Protocol,
                        "server limits open handles",
                    )),
                )
            })
            .collect::<Vec<_>>();
        Some(Box::pin(stream::iter(entries)))
    }
    fn supports(&self, access: AccessKind) -> bool {
        matches!(access, AccessKind::Sftp | AccessKind::Local)
    }

    async fn list(
        &self,
        _conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        _cancel: &CancellationToken,
    ) -> Result<FileListing, ConnectorError> {
        let state = lock(&self.state);
        let prefix = if root.is_root() {
            "/".to_owned()
        } else {
            format!("{root}/")
        };
        // The ignore files first (like a walker reading each folder before its entries).
        let mut tracker = crate::ignore::IgnoreTracker::new(filter.ignore);
        let names = tracker.file_names().to_vec();
        for name in &names {
            for (path, bytes) in &state.files {
                let Some(relative) = path.strip_prefix(&prefix) else {
                    continue;
                };
                let (dir, file) = relative.rsplit_once('/').unwrap_or(("", relative));
                if file == name {
                    tracker.load(
                        dir,
                        name,
                        crate::ignore::IgnoreFileLoad::Read {
                            bytes: bytes.clone(),
                            sha256: None,
                        },
                    );
                }
            }
        }
        let mut dirs = BTreeSet::new();
        let mut pruned: BTreeSet<String> = BTreeSet::new();
        let mut entries = Vec::new();
        'files: for (path, bytes) in &state.files {
            let Some(relative) = path.strip_prefix(&prefix) else {
                continue;
            };
            let included =
                filter.include.is_empty() || filter.include.iter().any(|g| g.is_match(relative));
            let excluded = filter.exclude.iter().any(|g| g.is_match(relative));
            if !included || excluded {
                continue;
            }
            let mut dir = String::new();
            let segments: Vec<&str> = relative.split('/').collect();
            for segment in &segments[..segments.len() - 1] {
                dir = if dir.is_empty() {
                    (*segment).to_owned()
                } else {
                    format!("{dir}/{segment}")
                };
                if pruned.contains(&dir) {
                    continue 'files;
                }
                if !dirs.contains(&dir) {
                    if tracker.check(&dir, true, 0) {
                        pruned.insert(dir.clone());
                        continue 'files;
                    }
                    dirs.insert(dir.clone());
                    entries.push(entry(
                        root.as_str(),
                        &format!("{prefix}{dir}"),
                        EntryKind::Directory,
                        0,
                    ));
                }
            }
            let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
            if tracker.check(relative, false, size) {
                continue;
            }
            entries.push(entry(root.as_str(), path, EntryKind::File, size));
        }
        let errors = state.listing_errors.clone();
        Ok(FileListing {
            entries: Box::pin(stream::iter(
                entries
                    .into_iter()
                    .map(Ok)
                    .chain(errors.into_iter().map(Err)),
            )),
            ignore: tracker.into_report(),
        })
    }

    async fn read_dir(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError> {
        let state = lock(&self.state);
        let prefix = if path.is_root() {
            "/".to_owned()
        } else {
            format!("{path}/")
        };
        let mut out: BTreeMap<String, RemoteEntry> = BTreeMap::new();
        for (file, bytes) in &state.files {
            let Some(rest) = file.strip_prefix(&prefix) else {
                continue;
            };
            match rest.split_once('/') {
                None => {
                    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                    out.insert(
                        rest.to_owned(),
                        entry(path.as_str(), file, EntryKind::File, size),
                    );
                }
                Some((dir, _)) => {
                    out.entry(dir.to_owned()).or_insert_with(|| {
                        entry(
                            path.as_str(),
                            &format!("{prefix}{dir}"),
                            EntryKind::Directory,
                            0,
                        )
                    });
                }
            }
        }
        if out.is_empty() {
            return Err(ConnectorError::new(
                ConnectorErrorKind::NotFound,
                path.to_string(),
            ));
        }
        Ok(out.into_values().collect())
    }

    async fn open(
        &self,
        _conn: &ResolvedAccess,
        path: &str,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError> {
        let mut state = lock(&self.state);
        *state.opened.entry(path.to_owned()).or_default() += 1;
        if let Some(error) = state.open_failures.pop_front() {
            return Err(error);
        }
        if state.vanish_on_open.contains(path) {
            return Err(ConnectorError::new(ConnectorErrorKind::NotFound, path));
        }
        if state.vanish_on_read.contains(path) {
            return Ok(Box::new(VanishingReader(false)));
        }
        if state.read_failures.remove(path) {
            return Ok(Box::new(BrokenReader(false)));
        }
        if let Some(bytes) = state.changed.get(path) {
            return Ok(Box::new(Cursor::new(bytes.clone())));
        }
        let bytes = state
            .files
            .get(path)
            .cloned()
            .ok_or_else(|| ConnectorError::new(ConnectorErrorKind::NotFound, path))?;
        Ok(Box::new(Cursor::new(bytes)))
    }
}

/// Answers access tests with a programmed result.
pub struct FakeAccessTester {
    response: Mutex<Result<AccessTestReport, ConnectorError>>,
    last_secrets: Mutex<usize>,
}

impl Default for FakeAccessTester {
    fn default() -> Self {
        Self {
            response: Mutex::new(Ok(AccessTestReport {
                latency_ms: 1,
                server_version: None,
                host_key: None,
            })),
            last_secrets: Mutex::default(),
        }
    }
}

impl FakeAccessTester {
    pub fn respond(&self, response: Result<AccessTestReport, ConnectorError>) {
        *lock(&self.response) = response;
    }

    /// How many secrets the last tested access carried.
    #[must_use]
    pub fn last_secret_count(&self) -> usize {
        *lock(&self.last_secrets)
    }
}

#[async_trait]
impl AccessTester for FakeAccessTester {
    fn supports(&self, _access: AccessKind) -> bool {
        true
    }

    async fn test(&self, conn: &ResolvedAccess) -> Result<AccessTestReport, ConnectorError> {
        *lock(&self.last_secrets) = crate::ports::secret_refs(&conn.access)
            .iter()
            .filter(|r| conn.secret(r).is_some())
            .count();
        lock(&self.response).clone()
    }
}
