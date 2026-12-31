//! Fakes of the restore ports and the restore helpers of [`TestEnv`].

use arka_time::{SignedDuration, Timestamp};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};

use arka_domain::catalog::{BackupVersion, ContentsSummary, NewVersion, RepositoryPath};
use arka_domain::execution::{BackupRun, ErrorCode, PlanSnapshot, RunError, RunPhase, RunTrigger};
use arka_domain::inventory::AccessKind;
use arka_domain::restore::{DbRestoreMode, RestoreJob, RestorePhase};
use arka_domain::services::VersionNamer;
use arka_domain::shared::{ByteSize, PlanId, RestoreId, RunId, ServerId, VersionId};
use arka_domain::tasks::{BackupPlan, DbName, RemotePath, TableFilter};
use async_trait::async_trait;
use futures::executor::block_on;
use futures::io::{AsyncRead, AsyncReadExt, Cursor};

use super::{
    MemoryOutbox, MemoryPlanRepository, MemoryRunRepository, MemoryServerRepository, MemoryStorage,
    MemoryVersionRepository, TestEnv, fake_sha256, lock,
};
use crate::bus::{CommandBus, QueryBus};
use crate::dto::{RestoreStateDto, RestoreSummaryDto};
use crate::error::{AppError, ConflictKind};
use crate::execution::{RestoreContext, RestoreDeps, RestorePipeline, RestoreProgress};
use crate::ports::{
    ArchiveEntries, ArchiveEntryInfo, ArchiveEntryKind, ArchiveError, ArchiveReader,
    BackupLauncher, ConnectorError, ConnectorErrorKind, DatabaseCreation, DatabaseRestorer,
    DbRestoreStats, EntryMeta, FileWriter, PageRequest, PlanRepository, RemoteStat, RepoError,
    ResolvedAccess, RestoreExecutor, RestoreReader, RestoreRegistry, RestoreRepository,
    RunRepository, ServerRepository, ServerSlot, ServerSlots, Transfer, TransferContext,
    VersionManifest, VersionRepository,
};

// --- Repository --------------------------------------------------------------------------------

/// Restore jobs in memory; `save` puts the events in the outbox.
pub struct MemoryRestoreRepository {
    items: Mutex<Vec<RestoreJob>>,
    outbox: Arc<MemoryOutbox>,
    cancel_on_phase: Mutex<Option<(RestorePhase, tokio_util::sync::CancellationToken)>>,
}

impl MemoryRestoreRepository {
    #[must_use]
    pub fn new(outbox: Arc<MemoryOutbox>) -> Self {
        Self {
            items: Mutex::default(),
            outbox,
            cancel_on_phase: Mutex::default(),
        }
    }

    /// Cancels `token` as soon as a job is saved with an item in `phase`.
    pub fn cancel_on_phase(&self, phase: RestorePhase, token: tokio_util::sync::CancellationToken) {
        *lock(&self.cancel_on_phase) = Some((phase, token));
    }

    #[must_use]
    pub fn all(&self) -> Vec<RestoreJob> {
        lock(&self.items).clone()
    }

    #[must_use]
    pub fn get_sync(&self, id: RestoreId) -> Option<RestoreJob> {
        lock(&self.items).iter().find(|j| j.id() == id).cloned()
    }
}

#[async_trait]
impl RestoreRepository for MemoryRestoreRepository {
    async fn get(&self, id: RestoreId) -> Result<Option<RestoreJob>, RepoError> {
        Ok(self.get_sync(id))
    }

    async fn list_active(&self) -> Result<Vec<RestoreJob>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .filter(|j| !j.state().is_terminal())
            .cloned()
            .collect())
    }

    async fn save(&self, job: &mut RestoreJob) -> Result<(), RepoError> {
        if let Some((phase, token)) = lock(&self.cancel_on_phase).as_ref()
            && job.items().iter().any(|i| {
                i.phases()
                    .iter()
                    .any(|p| p.phase() == *phase && p.is_open())
            })
        {
            token.cancel();
        }
        self.outbox.push(job.pull_events());
        let mut items = lock(&self.items);
        match items.iter_mut().find(|j| j.id() == job.id()) {
            Some(slot) => *slot = job.clone(),
            None => items.push(job.clone()),
        }
        Ok(())
    }
}

/// History rows in memory.
#[derive(Default)]
pub struct StaticRestoreReader {
    rows: Mutex<Vec<RestoreSummaryDto>>,
}

impl StaticRestoreReader {
    pub fn push(&self, row: RestoreSummaryDto) {
        lock(&self.rows).push(row);
    }
}

#[async_trait]
impl RestoreReader for StaticRestoreReader {
    async fn list(
        &self,
        server: Option<ServerId>,
        page: PageRequest,
    ) -> Result<(Vec<RestoreSummaryDto>, u64), RepoError> {
        let rows: Vec<RestoreSummaryDto> = lock(&self.rows)
            .iter()
            .filter(|r| server.is_none_or(|s| r.servers.iter().any(|x| x.id == s.to_string())))
            .cloned()
            .collect();
        let total = rows.len() as u64;
        let start = (page.page as usize) * (page.page_size as usize);
        Ok((
            rows.into_iter()
                .skip(start)
                .take(page.page_size as usize)
                .collect(),
            total,
        ))
    }

    async fn get(&self, id: RestoreId) -> Result<Option<RestoreSummaryDto>, RepoError> {
        Ok(lock(&self.rows)
            .iter()
            .find(|r| r.id == id.to_string())
            .cloned())
    }
}

// --- Runtime ------------------------------------------------------------------------------

/// Records submissions and cancellations of restore jobs.
#[derive(Default)]
pub struct RecordingRestoreExecutor {
    submitted: Mutex<Vec<RestoreId>>,
    cancelled: Mutex<Vec<RestoreId>>,
    reject: Mutex<bool>,
}

impl RecordingRestoreExecutor {
    #[must_use]
    pub fn submitted(&self) -> Vec<RestoreId> {
        lock(&self.submitted).clone()
    }

    #[must_use]
    pub fn cancelled(&self) -> Vec<RestoreId> {
        lock(&self.cancelled).clone()
    }

    pub fn reject_submissions(&self) {
        *lock(&self.reject) = true;
    }
}

impl RestoreExecutor for RecordingRestoreExecutor {
    fn submit(&self, restore: RestoreId) -> Result<(), AppError> {
        if *lock(&self.reject) {
            return Err(AppError::Unavailable("executor stopped".into()));
        }
        lock(&self.submitted).push(restore);
        Ok(())
    }

    fn cancel(&self, restore: RestoreId) -> bool {
        if lock(&self.submitted).contains(&restore) {
            lock(&self.cancelled).push(restore);
            true
        } else {
            false
        }
    }
}

/// Hands out slots at once and records the order.
#[derive(Default)]
pub struct FakeServerSlots {
    acquired: Mutex<Vec<ServerId>>,
}

impl FakeServerSlots {
    #[must_use]
    pub fn acquired(&self) -> Vec<ServerId> {
        lock(&self.acquired).clone()
    }
}

#[async_trait]
impl ServerSlots for FakeServerSlots {
    async fn acquire(&self, server: ServerId) -> ServerSlot {
        lock(&self.acquired).push(server);
        ServerSlot::new(())
    }
}

/// What the fake backup of a plan does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeBackup {
    Succeed,
    Fail,
    /// The plan "already has a run": the launcher answers `AlreadyRunning`.
    AlreadyRunning,
}

/// Runs the safety backups synchronously: the run ends `Succeeded` (with a version in the
/// store) or `Failed` before `launch` returns.
pub struct FakeBackupLauncher {
    servers: Arc<MemoryServerRepository>,
    plans: Arc<MemoryPlanRepository>,
    runs: Arc<MemoryRunRepository>,
    versions: Arc<MemoryVersionRepository>,
    store: Arc<MemoryStorage>,
    clock: Arc<super::FixedClock>,
    behaviour: Mutex<HashMap<PlanId, FakeBackup>>,
    launched: Mutex<Vec<PlanId>>,
}

impl FakeBackupLauncher {
    pub fn set(&self, plan: PlanId, behaviour: FakeBackup) {
        lock(&self.behaviour).insert(plan, behaviour);
    }

    #[must_use]
    pub fn launched(&self) -> Vec<PlanId> {
        lock(&self.launched).clone()
    }
}

#[async_trait]
impl BackupLauncher for FakeBackupLauncher {
    async fn launch(&self, plan_id: PlanId) -> Result<RunId, AppError> {
        lock(&self.launched).push(plan_id);
        let behaviour = lock(&self.behaviour)
            .get(&plan_id)
            .copied()
            .unwrap_or(FakeBackup::Succeed);
        if behaviour == FakeBackup::AlreadyRunning {
            return Err(AppError::Conflict(ConflictKind::AlreadyRunning));
        }
        let plan = self
            .plans
            .get(plan_id)
            .await?
            .ok_or_else(|| AppError::not_found("plan", plan_id))?;
        let server = self
            .servers
            .get(plan.server_id())
            .await?
            .ok_or_else(|| AppError::not_found("server", plan.server_id()))?;
        let now = self.clock.now();
        let snapshot = PlanSnapshot::capture(&plan, &server)?;
        let mut run = BackupRun::queue(RunId::new(), snapshot, RunTrigger::Manual, now);
        run.start(now)?;
        if behaviour == FakeBackup::Fail {
            run.fail(
                RunError::permanent(ErrorCode::new("AuthFailed")?, "Credenciales rechazadas"),
                now,
            )?;
            self.runs.save(&mut run).await?;
            return Ok(run.id());
        }
        let bytes = fake_archive(&[], None).0;
        let mut version = version_file(&self.store, &self.versions, &plan, now, &bytes);
        self.versions.save(&mut version).await?;
        for phase in [RunPhase::Verifying, RunPhase::Storing, RunPhase::Cataloging] {
            run.begin_phase(phase, now)?;
            run.complete_phase(phase, ByteSize::new(1), 1, now)?;
        }
        run.succeed(version.id(), now)?;
        self.runs.save(&mut run).await?;
        Ok(run.id())
    }
}

// --- Versions ------------------------------------------------------------------------------

/// An entry of a fake version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeEntry {
    pub path: String,
    pub kind: ArchiveEntryKind,
    pub data: Vec<u8>,
}

impl FakeEntry {
    #[must_use]
    pub fn file(path: &str, data: &[u8]) -> Self {
        Self {
            path: path.to_owned(),
            kind: ArchiveEntryKind::File,
            data: data.to_vec(),
        }
    }

    #[must_use]
    pub fn dir(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            kind: ArchiveEntryKind::Dir,
            data: Vec::new(),
        }
    }

    #[must_use]
    pub fn link(path: &str, target: &str) -> Self {
        Self {
            path: path.to_owned(),
            kind: ArchiveEntryKind::Symlink {
                target: target.to_owned(),
            },
            data: Vec::new(),
        }
    }
}

const MAGIC: &[u8] = b"ARKA-FAKE-ZIP\n";

/// The bytes of a fake version (`kind\0path\0len\0data…`) and its manifest.
#[must_use]
pub fn fake_archive(
    entries: &[FakeEntry],
    manifest: Option<VersionManifest>,
) -> (Vec<u8>, Option<VersionManifest>) {
    let mut out = MAGIC.to_vec();
    for e in entries {
        let (kind, data) = match &e.kind {
            ArchiveEntryKind::File => (b'f', e.data.clone()),
            ArchiveEntryKind::Dir => (b'd', Vec::new()),
            ArchiveEntryKind::Symlink { target } => (b'l', target.clone().into_bytes()),
        };
        out.push(kind);
        out.push(0);
        out.extend_from_slice(e.path.as_bytes());
        out.push(0);
        out.extend_from_slice(data.len().to_string().as_bytes());
        out.push(0);
        out.extend_from_slice(&data);
    }
    (out, manifest)
}

fn parse_archive(bytes: &[u8]) -> Result<Vec<FakeEntry>, ArchiveError> {
    let corrupt = |m: &str| ArchiveError::Corrupt(m.to_owned());
    let mut rest = bytes
        .strip_prefix(MAGIC)
        .ok_or_else(|| corrupt("not a version"))?;
    let mut out = Vec::new();
    while !rest.is_empty() {
        let kind = rest[0];
        rest = rest.get(2..).ok_or_else(|| corrupt("truncated"))?;
        let end = rest
            .iter()
            .position(|b| *b == 0)
            .ok_or_else(|| corrupt("truncated"))?;
        let path = String::from_utf8_lossy(&rest[..end]).into_owned();
        rest = &rest[end + 1..];
        let end = rest
            .iter()
            .position(|b| *b == 0)
            .ok_or_else(|| corrupt("truncated"))?;
        let len: usize = String::from_utf8_lossy(&rest[..end])
            .parse()
            .map_err(|_| corrupt("bad length"))?;
        rest = &rest[end + 1..];
        let data = rest
            .get(..len)
            .ok_or_else(|| corrupt("truncated"))?
            .to_vec();
        rest = &rest[len..];
        if path.starts_with('/') || path.split('/').any(|p| p == "..") {
            return Err(corrupt(&format!("unsafe entry {path:?}")));
        }
        out.push(FakeEntry {
            kind: match kind {
                b'd' => ArchiveEntryKind::Dir,
                b'l' => ArchiveEntryKind::Symlink {
                    target: String::from_utf8_lossy(&data).into_owned(),
                },
                _ => ArchiveEntryKind::File,
            },
            data: if kind == b'f' { data } else { Vec::new() },
            path,
        });
    }
    Ok(out)
}

/// A version of `plan` whose file in the store holds `bytes` (not saved yet).
pub(crate) fn version_file(
    store: &MemoryStorage,
    versions: &MemoryVersionRepository,
    plan: &BackupPlan,
    created_at: Timestamp,
    bytes: &[u8],
) -> BackupVersion {
    let existing: Vec<String> = versions
        .all()
        .iter()
        .filter(|v| v.plan_id() == plan.id())
        .map(|v| v.file().file_name().to_owned())
        .collect();
    let file = RepositoryPath::in_subdir(
        plan.repo_subdir(),
        &VersionNamer::name(created_at, &existing),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    store.put_file(file.as_str(), bytes);
    let mut version = BackupVersion::record(
        NewVersion {
            id: VersionId::new(),
            plan: plan.id(),
            server: plan.server_id(),
            run: RunId::new(),
            kind: plan.source().kind(),
            created_at,
            file,
            original_size: ByteSize::new(bytes.len() as u64),
            stored_size: ByteSize::new(bytes.len() as u64),
            sha256: fake_sha256(bytes),
            contents: ContentsSummary::Files {
                files: 0,
                directories: 0,
                breakdown: vec![],
            },
            warnings: 0,
            dedup: None,
        },
        created_at,
    );
    version.pull_events();
    version
}

/// Opens fake versions from the staging area of a [`MemoryStorage`].
pub struct FakeArchiveReader {
    store: Arc<MemoryStorage>,
    manifests: Mutex<HashMap<String, VersionManifest>>,
}

impl FakeArchiveReader {
    #[must_use]
    pub fn new(store: Arc<MemoryStorage>) -> Self {
        Self {
            store,
            manifests: Mutex::default(),
        }
    }

    /// The manifest of the version with these bytes.
    pub fn set_manifest(&self, bytes: &[u8], manifest: VersionManifest) {
        lock(&self.manifests).insert(fake_sha256(bytes).to_string(), manifest);
    }
}

struct FakeOpened {
    infos: Vec<ArchiveEntryInfo>,
    data: Vec<Vec<u8>>,
    manifest: Option<VersionManifest>,
}

#[async_trait]
impl ArchiveEntries for FakeOpened {
    fn entries(&self) -> &[ArchiveEntryInfo] {
        &self.infos
    }

    async fn read(&self, index: usize) -> Result<Box<dyn AsyncRead + Unpin + Send>, ArchiveError> {
        let data = self
            .data
            .get(index)
            .cloned()
            .ok_or_else(|| ArchiveError::Io(format!("no entry #{index}")))?;
        Ok(Box::new(Cursor::new(data)))
    }

    async fn manifest(&self) -> Result<Option<VersionManifest>, ArchiveError> {
        Ok(self.manifest.clone())
    }
}

#[async_trait]
impl ArchiveReader for FakeArchiveReader {
    async fn open(&self, version: &Path) -> Result<Box<dyn ArchiveEntries>, ArchiveError> {
        let bytes = self
            .store
            .read_staged(version)
            .ok_or_else(|| ArchiveError::Io(format!("{} not found", version.display())))?;
        let entries = parse_archive(&bytes)?;
        let manifest = lock(&self.manifests)
            .get(&fake_sha256(&bytes).to_string())
            .cloned();
        Ok(Box::new(FakeOpened {
            infos: entries
                .iter()
                .map(|e| ArchiveEntryInfo {
                    path: e.path.clone(),
                    kind: e.kind.clone(),
                    size: e.data.len() as u64,
                    modified: None,
                    unix_mode: Some(0o644),
                })
                .collect(),
            data: entries.into_iter().map(|e| e.data).collect(),
            manifest,
        }))
    }
}

// --- Writing back --------------------------------------------------------------------------

#[derive(Default)]
struct RestorerState {
    existing: HashSet<String>,
    restored: Vec<(String, String, String)>,
    dropped: Vec<String>,
    rows: HashMap<String, u64>,
    fail_restore: Option<ConnectorError>,
    cancel_during_restore: Option<tokio_util::sync::CancellationToken>,
    /// Created by "someone else" right after the next existence check.
    appear_after_check: Vec<String>,
}

/// A database server in memory: `restore` records the SQL; `CreateNew` creates the database
/// (even when the restore then fails, like a real one) and refuses an existing name without
/// creating anything.
#[derive(Default)]
pub struct FakeDatabaseRestorer {
    state: Mutex<RestorerState>,
}

impl FakeDatabaseRestorer {
    pub fn set_existing(&self, dbs: &[&str]) {
        lock(&self.state).existing = dbs.iter().map(|d| (*d).to_owned()).collect();
    }

    #[must_use]
    pub fn exists(&self, db: &str) -> bool {
        lock(&self.state).existing.contains(db)
    }

    /// `(database, mode, sql)` of every restore.
    #[must_use]
    pub fn restored(&self) -> Vec<(String, String, String)> {
        lock(&self.state).restored.clone()
    }

    #[must_use]
    pub fn dropped(&self) -> Vec<String> {
        lock(&self.state).dropped.clone()
    }

    pub fn set_rows(&self, table: &str, rows: u64) {
        lock(&self.state).rows.insert(table.to_owned(), rows);
    }

    /// The next restore fails (after creating the database of a `CreateNew`).
    pub fn fail_next_restore(&self, error: ConnectorError) {
        lock(&self.state).fail_restore = Some(error);
    }

    /// `db` is created by someone else right after the next existence check (between
    /// `Preparing` and `Restoring`).
    pub fn create_after_check(&self, db: &str) {
        lock(&self.state).appear_after_check.push(db.to_owned());
    }

    /// The next restore cancels `token` half way.
    pub fn cancel_during_restore(&self, token: tokio_util::sync::CancellationToken) {
        lock(&self.state).cancel_during_restore = Some(token);
    }
}

#[async_trait]
impl DatabaseRestorer for FakeDatabaseRestorer {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::MySql
    }

    async fn database_exists(
        &self,
        _conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<bool, ConnectorError> {
        let mut state = lock(&self.state);
        let exists = state.existing.contains(db.as_str());
        let appearing = std::mem::take(&mut state.appear_after_check);
        state.existing.extend(appearing);
        Ok(exists)
    }

    async fn restore_tracked(
        &self,
        _conn: &ResolvedAccess,
        db: &DbName,
        mode: &DbRestoreMode,
        tables: &TableFilter,
        mut sql: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
        created: &DatabaseCreation,
    ) -> Result<DbRestoreStats, ConnectorError> {
        if !mode.replaces() {
            if !lock(&self.state).existing.insert(db.to_string()) {
                return Err(ConnectorError::new(
                    ConnectorErrorKind::InvalidInput,
                    format!("the database {db} already exists"),
                ));
            }
            created.mark_created();
        }
        let mut text = String::new();
        sql.read_to_string(&mut text)
            .await
            .map_err(|e| ConnectorError::new(ConnectorErrorKind::Internal, e.to_string()))?;
        if let Some(token) = lock(&self.state).cancel_during_restore.take() {
            token.cancel();
        }
        ctx.check()?;
        if let Some(e) = lock(&self.state).fail_restore.take() {
            return Err(e);
        }
        let statements = text.matches(';').count() as u64;
        ctx.report(Transfer {
            bytes: text.len() as u64,
            items: statements,
            current_item: None,
        });
        let all: Vec<String> = text
            .lines()
            .filter_map(|l| l.strip_prefix("-- Table structure for table `"))
            .filter_map(|l| l.strip_suffix('`'))
            .map(str::to_owned)
            .collect();
        let restored_tables = match tables {
            TableFilter::All => all,
            TableFilter::Only(list) => list.iter().map(ToString::to_string).collect(),
        };
        lock(&self.state)
            .restored
            .push((db.to_string(), mode.as_str().to_owned(), text.clone()));
        Ok(DbRestoreStats {
            statements,
            bytes: text.len() as u64,
            tables: restored_tables,
            warnings: if text.contains("DEFINER=`ghost`") {
                vec!["Se quitó DEFINER=`ghost`@`%`".into()]
            } else {
                vec![]
            },
        })
    }

    async fn count_rows(
        &self,
        _conn: &ResolvedAccess,
        _db: &DbName,
        tables: &[String],
    ) -> Result<Vec<(String, u64)>, ConnectorError> {
        let state = lock(&self.state);
        Ok(tables
            .iter()
            .map(|t| (t.clone(), state.rows.get(t).copied().unwrap_or(0)))
            .collect())
    }

    async fn drop_database(
        &self,
        _conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<(), ConnectorError> {
        let mut state = lock(&self.state);
        state.existing.remove(db.as_str());
        state.dropped.push(db.to_string());
        Ok(())
    }
}

#[derive(Default)]
struct WriterState {
    files: BTreeMap<String, (Vec<u8>, EntryMeta)>,
    dirs: HashSet<String>,
    read_only: HashSet<String>,
    writes: u64,
    windows_names: bool,
}

/// A file tree in memory (SFTP and local).
#[derive(Default)]
pub struct MemoryFileWriter {
    state: Mutex<WriterState>,
}

impl MemoryFileWriter {
    pub fn put(&self, path: &str, data: &[u8]) {
        lock(&self.state)
            .files
            .insert(path.to_owned(), (data.to_vec(), EntryMeta::default()));
    }

    #[must_use]
    pub fn file(&self, path: &str) -> Option<Vec<u8>> {
        lock(&self.state).files.get(path).map(|(d, _)| d.clone())
    }

    #[must_use]
    pub fn meta(&self, path: &str) -> Option<EntryMeta> {
        lock(&self.state).files.get(path).map(|(_, m)| m.clone())
    }

    #[must_use]
    pub fn paths(&self) -> Vec<String> {
        lock(&self.state).files.keys().cloned().collect()
    }

    /// Writing under `dir` is refused.
    pub fn read_only(&self, dir: &str) {
        lock(&self.state).read_only.insert(dir.to_owned());
    }

    /// From now on a `:` in a name is written as `%3A`, like on Windows.
    pub fn windows_names(&self) {
        lock(&self.state).windows_names = true;
    }

    #[must_use]
    pub fn writes(&self) -> u64 {
        lock(&self.state).writes
    }

    fn denied(&self, path: &str) -> Option<ConnectorError> {
        lock(&self.state)
            .read_only
            .iter()
            .any(|d| path.starts_with(d.as_str()))
            .then(|| {
                ConnectorError::new(
                    ConnectorErrorKind::PermissionDenied,
                    format!("{path}: read only"),
                )
            })
    }
}

#[async_trait]
impl FileWriter for MemoryFileWriter {
    fn supports(&self, access: AccessKind) -> bool {
        matches!(access, AccessKind::Sftp | AccessKind::Local)
    }

    async fn check_writable(
        &self,
        _conn: &ResolvedAccess,
        dir: &RemotePath,
    ) -> Result<(), ConnectorError> {
        if let Some(e) = self.denied(dir.as_str()) {
            return Err(e);
        }
        lock(&self.state).dirs.insert(dir.to_string());
        Ok(())
    }

    async fn exists(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Option<RemoteStat>, ConnectorError> {
        let state = lock(&self.state);
        if let Some((data, _)) = state.files.get(path.as_str()) {
            return Ok(Some(RemoteStat {
                is_dir: false,
                size: data.len() as u64,
                modified: None,
            }));
        }
        Ok(state.dirs.contains(path.as_str()).then_some(RemoteStat {
            is_dir: true,
            size: 0,
            modified: None,
        }))
    }

    async fn create_dir_all(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<(), ConnectorError> {
        lock(&self.state).dirs.insert(path.to_string());
        Ok(())
    }

    async fn write_atomic(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
        meta: &EntryMeta,
        mut data: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
    ) -> Result<u64, ConnectorError> {
        if let Some(e) = self.denied(path.as_str()) {
            return Err(e);
        }
        let mut bytes = Vec::new();
        data.read_to_end(&mut bytes).await.map_err(|e: io::Error| {
            ConnectorError::new(ConnectorErrorKind::Internal, e.to_string())
        })?;
        ctx.check()?;
        ctx.report(Transfer {
            bytes: bytes.len() as u64,
            items: 1,
            current_item: None,
        });
        let n = bytes.len() as u64;
        let mut state = lock(&self.state);
        state.files.insert(path.to_string(), (bytes, meta.clone()));
        state.writes += 1;
        Ok(n)
    }

    fn renamed(&self, _conn: &ResolvedAccess, relative: &str) -> Option<String> {
        (lock(&self.state).windows_names && relative.contains(':'))
            .then(|| relative.replace(':', "%3A"))
    }
}

// --- TestEnv -------------------------------------------------------------------------------

/// The restore fakes of a [`TestEnv`].
pub struct RestoreFakes {
    pub executor: Arc<RecordingRestoreExecutor>,
    pub restorer: Arc<FakeDatabaseRestorer>,
    pub writer: Arc<MemoryFileWriter>,
    pub archives: Arc<FakeArchiveReader>,
    pub reader: Arc<StaticRestoreReader>,
    pub slots: Arc<FakeServerSlots>,
    pub launcher: Arc<FakeBackupLauncher>,
    pub progress: Arc<RestoreProgress>,
    /// The index of the versions (reader of the queries, writer of the pipeline).
    pub index: Arc<super::MemoryVersionIndex>,
    pub ctx: RestoreContext,
}

impl RestoreFakes {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        servers: Arc<MemoryServerRepository>,
        plans: Arc<MemoryPlanRepository>,
        runs: Arc<MemoryRunRepository>,
        versions: Arc<MemoryVersionRepository>,
        store: Arc<MemoryStorage>,
        clock: Arc<super::FixedClock>,
    ) -> Self {
        let executor = Arc::new(RecordingRestoreExecutor::default());
        let restorer = Arc::new(FakeDatabaseRestorer::default());
        let writer = Arc::new(MemoryFileWriter::default());
        let archives = Arc::new(FakeArchiveReader::new(store.clone()));
        let reader = Arc::new(StaticRestoreReader::default());
        let index = Arc::new(super::MemoryVersionIndex::default());
        let ctx = RestoreContext {
            space: None,
            executor: executor.clone(),
            registry: Arc::new(
                RestoreRegistry::new()
                    .with_restorer(restorer.clone())
                    .with_writer(writer.clone()),
            ),
            archives: archives.clone(),
            reader: reader.clone(),
            index: index.clone(),
        };
        Self {
            executor,
            restorer,
            writer,
            archives,
            reader,
            slots: Arc::new(FakeServerSlots::default()),
            launcher: Arc::new(FakeBackupLauncher {
                servers,
                plans,
                runs,
                versions,
                store,
                clock: clock.clone(),
                behaviour: Mutex::default(),
                launched: Mutex::default(),
            }),
            progress: Arc::new(RestoreProgress::new(clock)),
            index,
            ctx,
        }
    }
}

impl TestEnv {
    /// Every MVP command plus the restore commands.
    #[must_use]
    pub fn restore_commands(&self) -> CommandBus {
        let builder =
            crate::commands::register_all(CommandBus::builder_without_transactions(), &self.ctx);
        crate::commands::register_restore(builder, &self.ctx, &self.restore.ctx).build()
    }

    /// Every MVP query plus the restore queries.
    #[must_use]
    pub fn restore_queries(&self) -> QueryBus {
        let builder = crate::queries::register_all(QueryBus::builder(), &self.ctx);
        crate::queries::register_restore(builder, &self.ctx, &self.restore.ctx).build()
    }

    /// The restore pipeline over the fakes.
    #[must_use]
    pub fn restore_pipeline(&self) -> RestorePipeline {
        self.restore_pipeline_with_space(None)
    }

    /// The restore pipeline, measuring the free space with `space`.
    #[must_use]
    pub fn restore_pipeline_with_space(
        &self,
        space: Option<Arc<dyn crate::space::ports::SpaceGauge>>,
    ) -> RestorePipeline {
        RestorePipeline::new(RestoreDeps {
            space,
            restores: self.restores.clone(),
            versions: self.versions.clone(),
            servers: self.servers.clone(),
            runs: self.runs.clone(),
            secrets: self.secrets.clone(),
            registry: self.restore.ctx.registry.clone(),
            archives: self.restore.archives.clone(),
            archiver: self.archiver.clone(),
            destination: self.store.clone(),
            staging: self.store.clone(),
            clock: self.clock.clone(),
            sleeper: self.sleeper.clone(),
            slots: self.restore.slots.clone(),
            launcher: self.restore.launcher.clone(),
            run_executor: self.executor.clone(),
            progress: self.restore.progress.clone(),
            power: self.power.clone(),
            reader: None,
        })
    }

    #[must_use]
    pub fn restore_job(&self, id: RestoreId) -> RestoreJob {
        self.restores
            .get_sync(id)
            .unwrap_or_else(|| panic!("restore {id}"))
    }

    /// An available version of `plan` (created now) made of `entries`.
    pub fn seed_restorable_version(
        &self,
        plan: &BackupPlan,
        entries: &[FakeEntry],
    ) -> BackupVersion {
        self.seed_restorable_version_with(plan, entries, None)
    }

    /// Same, with a manifest.
    pub fn seed_restorable_version_with(
        &self,
        plan: &BackupPlan,
        entries: &[FakeEntry],
        manifest: Option<VersionManifest>,
    ) -> BackupVersion {
        let (bytes, manifest) = fake_archive(entries, manifest);
        if let Some(m) = &manifest {
            self.restore.archives.set_manifest(&bytes, m.clone());
        }
        // A different instant per version (version names are unique per second).
        let n = self.versions.all().len() as i64;
        let at = self.clock.now() - SignedDuration::from_mins(n + 1);
        let mut version = version_file(&self.store, &self.versions, plan, at, &bytes);
        block_on(self.versions.save(&mut version)).unwrap_or_else(|e| panic!("{e}"));
        version
    }

    /// A history row.
    #[must_use]
    pub fn sample_summary(&self, title: &str) -> RestoreSummaryDto {
        RestoreSummaryDto {
            id: RestoreId::new().to_string(),
            created_at: "2026-11-26T03:15:00Z".into(),
            started_at: None,
            finished_at: None,
            duration_ms: None,
            state: RestoreStateDto::Succeeded,
            point_in_time: None,
            servers: vec![],
            kinds: vec![],
            items: 1,
            succeeded: 1,
            failed: 0,
            title: title.into(),
            safety_version_ids: vec![],
        }
    }
}
