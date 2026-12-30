//! One restore drill (SDD §10.11), from the version to its record:
//!
//! ```text
//! (locked? → skipped) ─▶ Waiting (no copy writes to its destination) ─▶ space check
//!   ─▶ Fetching (in place, or copied to staging/<drill>) ─▶ Restoring ─▶ Checking ─▶ Cleanup
//! ```
//!
//! - **Database**: the dump is restored into `arka_drill_<id>` on the test server (when the
//!   task or the settings name one) and its rows counted, then dropped; otherwise it is
//!   converted to a temporary SQLite with the data explorer's converter. Either way every
//!   table is compared with the rows of the index (or of the manifest).
//! - **Files**: a sample (5 %, at least 50, the largest always included) is extracted to the
//!   staging folder and every SHA-256 compared with the index.
//! - A version without index, or of an engine without converter, gets the reduced check:
//!   every entry of the zip is read to its end (its CRC).
//! - Everything lives in `staging/<drill id>` and goes away at the end, whatever happens; a
//!   journal entry, written first, lets the start-up purge clean what a crash left (the
//!   folder and the test database).
//! - A locked encrypted destination, a lack of space or a version that is gone skip the
//!   drill (no alert); only what is restored and does not match is a failure.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use arka_domain::catalog::BackupVersion;
use arka_domain::drill::{
    DrillMethod, DrillOutcome, DrillParts, DrillSkipReason, RestoreDrill, check_test_server,
    choose_sample, compare_tables, drill_database, is_drill_database,
};
use arka_domain::inventory::AccessKind;
use arka_domain::restore::DbRestoreMode;
use arka_domain::shared::{DrillId, RunId, ServerId};
use arka_domain::tasks::{SourceKind, TableFilter};
use futures::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use super::ports::{
    DrillJob, DrillJournal, DrillRepository, DrillStore, FileDigester, JournalEntry, TestDatabase,
};
use super::progress::{DrillPhase, DrillProgress};
use crate::dto::DbEngine;
use crate::error::AppError;
use crate::explorer::estimate_table;
use crate::ports::{
    ArchiveEntries, ArchiveEntryKind, ArchiveError, ArchiveReader, Clock, ConnectorError,
    ConvertOptions, DestinationStore, DumpConverters, FilePattern, IndexError, IndexFileKind,
    IndexReport, PlanRepository, RestoreRegistry, RunRepository, SecretStore, ServerRepository,
    ServerSlots, Sleeper, StagingArea, StoreError, TransferContext, VersionIndexReader,
    VersionRepository,
};
use crate::support::resolve_access;

/// How long to wait to connect to the test server.
const TEST_SERVER_TIMEOUT: Duration = Duration::from_secs(20);
/// Name of the copy of a version that is not on this computer, in `staging/<drill>`.
const VERSION_COPY: &str = "version.zip";
/// Name of the temporary SQLite of a database drill.
const SQLITE_NAME: &str = "drill.sqlite";

/// The ports a drill uses.
#[derive(Clone)]
pub struct DrillDeps {
    pub versions: Arc<dyn VersionRepository>,
    pub plans: Arc<dyn PlanRepository>,
    pub servers: Arc<dyn ServerRepository>,
    pub runs: Arc<dyn RunRepository>,
    /// Reads a version from whichever destination holds it.
    pub destination: Arc<dyn DestinationStore>,
    pub staging: Arc<dyn StagingArea>,
    pub archives: Arc<dyn ArchiveReader>,
    pub index: Arc<dyn VersionIndexReader>,
    pub converters: Arc<DumpConverters>,
    pub restorers: Arc<RestoreRegistry>,
    pub secrets: Arc<dyn SecretStore>,
    /// The slot of the test server (never at the same time as a copy of it).
    pub slots: Arc<dyn ServerSlots>,
    pub digester: Arc<dyn FileDigester>,
    pub repository: Arc<dyn DrillRepository>,
    pub journal: Arc<dyn DrillJournal>,
    pub store: Arc<dyn DrillStore>,
    pub clock: Arc<dyn Clock>,
    pub sleeper: Arc<dyn Sleeper>,
    pub progress: Arc<DrillProgress>,
    /// Whether an encrypted copy can be read (SDD §16.1); `None`: not checked up front.
    pub storage: Option<crate::storage::StorageContext>,
    /// How often it looks again while a copy writes to the destination.
    pub busy_poll: Duration,
    /// Reads deduplicated versions from their repository (ADR-013 §7).
    pub reader: Option<Arc<dyn crate::ports::VersionReader>>,
}

/// Why a drill did not pass.
#[derive(Debug)]
enum Stop {
    Cancelled,
    Skipped(DrillSkipReason, String),
    Failed(String),
}

impl From<ConnectorError> for Stop {
    fn from(e: ConnectorError) -> Self {
        if e.is_cancelled() {
            Self::Cancelled
        } else {
            Self::Failed(e.message)
        }
    }
}

impl From<StoreError> for Stop {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Locked(id) => Self::Skipped(
                DrillSkipReason::DestinationLocked,
                format!("El destino {id} está bloqueado: hace falta su contraseña"),
            ),
            StoreError::Unavailable(m) => Self::Skipped(
                DrillSkipReason::VersionUnavailable,
                format!("El destino de la copia no está disponible: {m}"),
            ),
            other => Self::Failed(format!("No se pudo leer la copia: {other}")),
        }
    }
}

impl From<ArchiveError> for Stop {
    fn from(e: ArchiveError) -> Self {
        match e {
            ArchiveError::Cancelled => Self::Cancelled,
            ArchiveError::Source(c) => c.into(),
            ArchiveError::Locked(id) => {
                AppError::Crypto(crate::error::CryptoProblem::Locked(id)).into()
            }
            other => Self::Failed(format!("La copia está dañada: {other}")),
        }
    }
}

/// An index that cannot be read: the drill skips a locked destination and otherwise goes
/// on with the reduced check.
fn index_unreadable(e: IndexError) -> Result<(), Stop> {
    match e {
        IndexError::Unavailable(m) if m.starts_with("destination_locked") => Err(Stop::Skipped(
            DrillSkipReason::DestinationLocked,
            "El índice está cifrado y su destino bloqueado: hace falta su contraseña".into(),
        )),
        other => {
            tracing::info!(error = %other, "index not readable: reduced check");
            Ok(())
        }
    }
}

impl From<AppError> for Stop {
    fn from(e: AppError) -> Self {
        match e {
            AppError::Crypto(crate::error::CryptoProblem::Locked(id)) => Self::Skipped(
                DrillSkipReason::DestinationLocked,
                format!("El destino {id} está bloqueado: hace falta su contraseña"),
            ),
            other => Self::Failed(other.to_string()),
        }
    }
}

impl From<std::io::Error> for Stop {
    fn from(e: std::io::Error) -> Self {
        Self::Failed(e.to_string())
    }
}

/// What a drill checked.
#[derive(Debug, Default)]
struct Checked {
    method: Option<DrillMethod>,
    checked: u64,
    total: u64,
    reduced: bool,
    findings: Vec<String>,
}

impl Checked {
    fn method(&self) -> DrillMethod {
        self.method.unwrap_or(DrillMethod::Archive)
    }
}

/// The test server of a database drill.
struct TestTarget {
    server: ServerId,
    access: AccessKind,
}

/// Runs drills (see the module docs).
pub struct DrillPipeline {
    d: DrillDeps,
}

fn run_of(drill: DrillId) -> RunId {
    RunId::from_uuid(*drill.as_uuid())
}

const fn access_of(engine: DbEngine) -> Option<AccessKind> {
    match engine {
        DbEngine::Mysql => Some(AccessKind::MySql),
        DbEngine::Postgres => Some(AccessKind::Postgres),
        // A SQLite file has no server; MongoDB and Redis are only checked as an archive.
        DbEngine::Sqlite | DbEngine::Mongodb | DbEngine::Redis => None,
    }
}

impl DrillPipeline {
    #[must_use]
    pub const fn new(deps: DrillDeps) -> Self {
        Self { d: deps }
    }

    #[must_use]
    pub fn progress(&self) -> &Arc<DrillProgress> {
        &self.d.progress
    }

    /// Runs `job`. `Ok(Some)`: the recorded drill; `Ok(None)`: cancelled (nothing recorded)
    /// or its version does not exist at all.
    ///
    /// # Errors
    /// The drill could not be recorded.
    pub async fn run(
        &self,
        job: DrillJob,
        cancel: CancellationToken,
    ) -> Result<Option<RestoreDrill>, AppError> {
        let started_at = self.d.clock.now();
        self.d.progress.started(job.id, started_at);
        let Some(version) = self.d.versions.get(job.version).await? else {
            tracing::warn!(drill = %job.id, version = %job.version, "drill of an unknown version");
            return Ok(None);
        };
        let mut checked = Checked::default();
        let mut test_db: Option<TestDatabase> = None;
        let outcome = if version.status().is_available() {
            let test = self.test_target(&version).await;
            match test {
                Ok(test) => {
                    if let Some(t) = &test {
                        test_db = Some(TestDatabase {
                            server: t.server,
                            access: t.access,
                            database: drill_database(job.id)?,
                        });
                    }
                    let entry = JournalEntry {
                        drill: job.id,
                        version: version.id(),
                        test_database: test_db.clone(),
                        started_at,
                    };
                    self.d.journal.begin(&entry).await?;
                    let result = self
                        .execute(job.id, &version, test_db.as_ref(), &mut checked, &cancel)
                        .await;
                    self.cleanup(job.id, test_db.as_ref()).await;
                    if let Err(e) = self.d.journal.end(job.id).await {
                        tracing::warn!(drill = %job.id, error = %e, "drill journal not closed");
                    }
                    result
                }
                Err(stop) => Err(stop),
            }
        } else {
            Err(Stop::Skipped(
                DrillSkipReason::VersionUnavailable,
                format!("La versión está {}", version.status().as_str()),
            ))
        };
        // A read cut by the cancellation (or by closing Arka) says nothing about the copy.
        let outcome = if cancel.is_cancelled() {
            Err(Stop::Cancelled)
        } else {
            outcome
        };
        let (outcome, mut findings) = match outcome {
            Ok(()) if checked.findings.is_empty() => (DrillOutcome::Passed, Vec::new()),
            Ok(()) => {
                let reason = if checked.findings.len() == 1 {
                    checked.findings[0].clone()
                } else {
                    format!(
                        "{} (y {} diferencias más)",
                        checked.findings[0],
                        checked.findings.len() - 1
                    )
                };
                (
                    DrillOutcome::Failed { reason },
                    std::mem::take(&mut checked.findings),
                )
            }
            Err(Stop::Cancelled) => {
                tracing::info!(drill = %job.id, "drill cancelled");
                return Ok(None);
            }
            Err(Stop::Skipped(reason, detail)) => {
                checked.checked = 0;
                (DrillOutcome::Skipped { reason }, vec![detail])
            }
            Err(Stop::Failed(reason)) => (DrillOutcome::Failed { reason }, Vec::new()),
        };
        findings.extend(std::mem::take(&mut checked.findings));
        let mut drill = RestoreDrill::record(DrillParts {
            id: job.id,
            version: version.id(),
            version_created_at: version.created_at(),
            plan: version.plan_id(),
            server: version.server_id(),
            trigger: job.trigger,
            method: checked.method(),
            outcome,
            checked: checked.checked,
            total: checked.total.max(checked.checked),
            reduced: checked.reduced,
            findings,
            started_at,
            finished_at: self.d.clock.now().max(started_at),
        })?;
        self.d.repository.save(&mut drill).await?;
        tracing::info!(
            drill = %job.id,
            version = %version.id(),
            outcome = drill.outcome().kind(),
            method = drill.method().as_str(),
            checked = drill.checked(),
            "drill finished"
        );
        Ok(Some(drill))
    }

    /// The test server of a database version: the task's own or the global one, checked.
    async fn test_target(&self, version: &BackupVersion) -> Result<Option<TestTarget>, Stop> {
        if version.kind() != SourceKind::Database {
            return Ok(None);
        }
        let settings = self.d.store.settings().await.map_err(AppError::from)?;
        let own = self
            .d
            .store
            .plans()
            .await
            .map_err(AppError::from)?
            .get(&version.plan_id())
            .copied()
            .unwrap_or_default();
        let Some(server_id) = own.test_server.resolve(settings.test_server) else {
            return Ok(None);
        };
        if check_test_server(server_id, version.server_id()).is_err() {
            tracing::warn!(version = %version.id(), "test server is the source: SQLite instead");
            return Ok(None);
        }
        let report = self.d.index.report(version.file()).await.ok().flatten();
        let engine =
            crate::explorer::version_engine(&*self.d.plans, version, report.as_ref()).await;
        let Some(access) = engine.and_then(access_of) else {
            return Ok(None);
        };
        let Some(server) = self
            .d
            .servers
            .get(server_id)
            .await
            .map_err(AppError::from)?
        else {
            return Ok(None);
        };
        if server.access(access).is_none() || self.d.restorers.restorer(access).is_err() {
            return Ok(None);
        }
        Ok(Some(TestTarget {
            server: server_id,
            access,
        }))
    }

    async fn execute(
        &self,
        id: DrillId,
        version: &BackupVersion,
        test: Option<&TestDatabase>,
        checked: &mut Checked,
        cancel: &CancellationToken,
    ) -> Result<(), Stop> {
        if let Some(storage) = &self.d.storage {
            crate::storage::support::ensure_readable(storage, version).await?;
        }
        self.wait_idle(id, version, cancel).await?;
        check(cancel)?;
        let run = run_of(id);

        // What will be checked (the index), to know the space it needs.
        let report = match self.d.index.report(version.file()).await {
            Ok(r) => r,
            Err(e) => {
                index_unreadable(e)?;
                None
            }
        };
        let sample = if version.kind() == SourceKind::Files && report.is_some() {
            self.sample_of(id, version).await?
        } else {
            None
        };
        // A deduplicated version is read from its repository, chunk by chunk.
        let dedup = version.format().is_dedup();
        let local = if dedup {
            None
        } else {
            self.d.destination.local_file(version.file())
        };
        let mut needed = match (&sample, version.kind(), test) {
            (Some((files, _)), _, _) => files.iter().map(|f| f.size).sum(),
            (None, SourceKind::Database, None) => sqlite_bytes(report.as_ref(), version),
            _ => 0,
        };
        if local.is_none() && !dedup {
            needed = needed.saturating_add(version.stored_size().bytes());
        }
        let free = self.d.staging.free_space().await?.bytes();
        if free < needed {
            return Err(Stop::Skipped(
                DrillSkipReason::InsufficientSpace,
                format!(
                    "Hacen falta {} para la prueba y quedan {}",
                    crate::format::bytes(arka_domain::shared::ByteSize::new(needed)),
                    crate::format::bytes(arka_domain::shared::ByteSize::new(free))
                ),
            ));
        }

        let archive = if dedup {
            let reader = self.d.reader.clone().ok_or_else(|| {
                Stop::Failed("Esta instalación no puede leer copias incrementales".into())
            })?;
            let ctx = crate::ports::TransferContext::detached(cancel.clone());
            reader.open(version, None, &ctx).await?
        } else {
            // Fetching.
            self.d.progress.phase(
                id,
                DrillPhase::Fetching,
                Some(version.stored_size().bytes()),
            );
            let file = if let Some(local) = local {
                local
            } else {
                let mut reader = self.d.destination.open(version.file()).await?;
                let mut out = self.d.staging.writer(run, VERSION_COPY).await?;
                let mut buf = vec![0u8; 256 * 1024];
                let mut done = 0u64;
                loop {
                    check(cancel)?;
                    let n = reader.read(&mut buf).await?;
                    if n == 0 {
                        break;
                    }
                    out.write_all(&buf[..n]).await?;
                    done += n as u64;
                    self.d.progress.advance(id, done);
                }
                out.close().await?;
                drop(out);
                self.d.staging.path(run, VERSION_COPY).await?
            };
            check(cancel)?;
            self.d.archives.open(&file).await?
        };

        match (version.kind(), sample) {
            (SourceKind::Database, _) => {
                self.database(
                    id,
                    version,
                    report.as_ref(),
                    &*archive,
                    test,
                    checked,
                    cancel,
                )
                .await
            }
            (SourceKind::Files, Some((files, total))) => {
                checked.total = total;
                self.files(id, &*archive, &files, checked, cancel).await
            }
            (SourceKind::Files, None) => self.whole_archive(id, &*archive, checked, cancel).await,
        }
    }

    /// Waits while a copy writes to a destination that holds the version.
    async fn wait_idle(
        &self,
        id: DrillId,
        version: &BackupVersion,
        cancel: &CancellationToken,
    ) -> Result<(), Stop> {
        let holders = version.readable_in();
        let mut waiting = false;
        loop {
            check(cancel)?;
            let active = self.d.runs.list_active().await.map_err(AppError::from)?;
            let busy = active.iter().any(|run| {
                holders.is_empty()
                    || run
                        .plan()
                        .targets()
                        .iter()
                        .any(|t| holders.contains(&t.destination()))
            });
            if !busy {
                return Ok(());
            }
            if !waiting {
                waiting = true;
                self.d.progress.phase(id, DrillPhase::Waiting, None);
                tracing::info!(drill = %id, "a copy writes to the destination: the drill waits");
            }
            sleep_or_cancel(&*self.d.sleeper, self.d.busy_poll, cancel).await?;
        }
    }

    /// The files of the index to extract (`None`: the version has no searchable index).
    async fn sample_of(
        &self,
        id: DrillId,
        version: &BackupVersion,
    ) -> Result<Option<(Vec<SampleFile>, u64)>, Stop> {
        match self.d.index.has_index(version.file()).await {
            Ok(true) => {}
            Ok(false) => return Ok(None),
            Err(e) => {
                index_unreadable(e)?;
                return Ok(None);
            }
        }
        let found = self
            .d
            .index
            .search(
                version.file(),
                &FilePattern::Contains(String::new()),
                u32::MAX,
            )
            .await;
        let all = match found {
            Ok(Some(all)) => all,
            Ok(None) => return Ok(None),
            Err(e) => {
                index_unreadable(e)?;
                return Ok(None);
            }
        };
        // The tree of a deduplicated version has no zip entries: its reader serves each
        // file as `files/<path>`, like a zip version.
        let dedup = version.format().is_dedup();
        let files: Vec<SampleFile> = all
            .into_iter()
            .filter(|f| f.kind == IndexFileKind::File && f.status.is_in_zip())
            .filter_map(|f| {
                let zip_entry = match f.zip_entry {
                    Some(entry) => entry,
                    None if dedup => format!("files/{}", f.path),
                    None => return None,
                };
                Some(SampleFile {
                    zip_entry,
                    sha256: f.sha256?,
                    size: f.size,
                    path: f.path,
                })
            })
            .collect();
        let sizes: Vec<u64> = files.iter().map(|f| f.size).collect();
        let seed = id.as_uuid().as_u64_pair().1;
        let chosen = choose_sample(&sizes, seed);
        let total = files.len();
        let mut out: Vec<SampleFile> = Vec::with_capacity(chosen.len());
        let mut files: Vec<Option<SampleFile>> = files.into_iter().map(Some).collect();
        for i in chosen {
            if let Some(f) = files.get_mut(i).and_then(Option::take) {
                out.push(f);
            }
        }
        tracing::info!(drill = %id, files = total, sample = out.len(), "files sample chosen");
        Ok(Some((out, total as u64)))
    }

    #[allow(clippy::too_many_arguments)]
    async fn database(
        &self,
        id: DrillId,
        version: &BackupVersion,
        report: Option<&IndexReport>,
        archive: &dyn ArchiveEntries,
        test: Option<&TestDatabase>,
        checked: &mut Checked,
        cancel: &CancellationToken,
    ) -> Result<(), Stop> {
        let manifest = archive.manifest().await.ok().flatten().unwrap_or_default();
        let expected = expected_tables(report, &manifest);
        // The `.sql` dump, the consistent copy of a SQLite file, or a MongoDB / Redis dump.
        let Some((index, entry)) = archive.entries().iter().enumerate().find(|(_, e)| {
            e.kind == ArchiveEntryKind::File && crate::support::is_database_entry(&e.path)
        }) else {
            return Err(Stop::Failed(
                "La versión no contiene un volcado de base de datos".into(),
            ));
        };
        let total_sql = entry.size;
        checked.total = expected.len() as u64;
        checked.reduced = expected.iter().all(|(_, rows)| rows.is_none());

        if let Some(test) = test {
            checked.method = Some(DrillMethod::TestServer);
            let actual = self
                .restore_on_test_server(id, version, archive, index, total_sql, test, cancel)
                .await?;
            let comparison = compare_tables(&expected, &actual, &manifest.excluded_data);
            checked.checked = comparison.checked;
            checked.findings = comparison
                .mismatches
                .iter()
                .map(arka_domain::drill::TableMismatch::describe)
                .collect();
            return Ok(());
        }

        let engine = crate::explorer::version_engine(&*self.d.plans, version, report).await;
        let Some(converter) = engine.and_then(|e| self.d.converters.get(e)) else {
            // No converter for this engine: the reduced check.
            return self.whole_archive(id, archive, checked, cancel).await;
        };
        checked.method = Some(DrillMethod::Sqlite);
        self.d
            .progress
            .phase(id, DrillPhase::Restoring, Some(total_sql));
        let sql = archive.read(index).await?;
        let target = self.d.staging.path(run_of(id), SQLITE_NAME).await?;
        let progress = self.d.progress.clone();
        let ctx = TransferContext::new(cancel.clone(), move |t| progress.advance(id, t.bytes));
        let converted = converter
            .convert(sql, &target, &ConvertOptions::default(), &ctx)
            .await?;
        check(cancel)?;
        self.d.progress.phase(id, DrillPhase::Checking, None);
        let actual: Vec<(String, u64)> = converted
            .tables
            .iter()
            .map(|t| (t.name.clone(), t.rows))
            .collect();
        let expected = align_names(&expected, report, &actual);
        let comparison = compare_tables(&expected, &actual, &manifest.excluded_data);
        checked.checked = comparison.checked;
        checked.findings = comparison
            .mismatches
            .iter()
            .map(arka_domain::drill::TableMismatch::describe)
            .collect();
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn restore_on_test_server(
        &self,
        id: DrillId,
        version: &BackupVersion,
        archive: &dyn ArchiveEntries,
        index: usize,
        total_sql: u64,
        test: &TestDatabase,
        cancel: &CancellationToken,
    ) -> Result<Vec<(String, u64)>, Stop> {
        // Never the source: checked again here, whatever the settings say.
        check_test_server(test.server, version.server_id())
            .map_err(|e| Stop::Failed(e.to_string()))?;
        let server = self
            .d
            .servers
            .get(test.server)
            .await
            .map_err(AppError::from)?
            .ok_or_else(|| Stop::Failed("El servidor de pruebas ya no existe".into()))?;
        let access = server.access(test.access).cloned().ok_or_else(|| {
            Stop::Failed(format!(
                "El servidor de pruebas {} ya no tiene acceso {}",
                server.name(),
                test.access
            ))
        })?;
        let conn = resolve_access(
            &*self.d.secrets,
            test.server,
            server.host(),
            &access,
            TEST_SERVER_TIMEOUT,
        )
        .await
        .map_err(|e| Stop::Failed(e.to_string()))?;
        let restorer = self.d.restorers.restorer(test.access)?;
        let _slot = self.d.slots.acquire(test.server).await;
        check(cancel)?;
        if restorer.database_exists(&conn, &test.database).await? {
            return Err(Stop::Failed(format!(
                "La base de datos `{}` ya existe en el servidor de pruebas",
                test.database
            )));
        }
        self.d
            .progress
            .phase(id, DrillPhase::Restoring, Some(total_sql));
        let sql = archive.read(index).await?;
        let progress = self.d.progress.clone();
        let ctx = TransferContext::new(cancel.clone(), move |t| progress.advance(id, t.bytes));
        let stats = restorer
            .restore(
                &conn,
                &test.database,
                &DbRestoreMode::CreateNew,
                &TableFilter::All,
                sql,
                &ctx,
            )
            .await?;
        check(cancel)?;
        self.d.progress.phase(id, DrillPhase::Checking, None);
        Ok(restorer
            .count_rows(&conn, &test.database, &stats.tables)
            .await?)
    }

    async fn files(
        &self,
        id: DrillId,
        archive: &dyn ArchiveEntries,
        sample: &[SampleFile],
        checked: &mut Checked,
        cancel: &CancellationToken,
    ) -> Result<(), Stop> {
        checked.method = Some(DrillMethod::FileSample);
        let entries: HashMap<&str, usize> = archive
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, e)| e.kind == ArchiveEntryKind::File)
            .map(|(i, e)| (e.path.as_str(), i))
            .collect();
        self.d
            .progress
            .phase(id, DrillPhase::Restoring, Some(sample.len() as u64));
        let run = run_of(id);
        for (n, file) in sample.iter().enumerate() {
            check(cancel)?;
            let Some(&index) = entries.get(file.zip_entry.as_str()) else {
                checked
                    .findings
                    .push(format!("El fichero `{}` no está en la copia", file.path));
                checked.checked += 1;
                continue;
            };
            let name = format!("sample-{n:06}");
            let mut reader = archive.read(index).await?;
            let mut out = self.d.staging.writer(run, &name).await?;
            let mut buf = vec![0u8; 128 * 1024];
            let read: Result<(), Stop> = async {
                loop {
                    check(cancel)?;
                    let k = reader.read(&mut buf).await?;
                    if k == 0 {
                        break;
                    }
                    out.write_all(&buf[..k]).await?;
                }
                out.close().await?;
                Ok(())
            }
            .await;
            drop(out);
            match read {
                Ok(()) => {}
                Err(Stop::Failed(reason)) => {
                    checked.findings.push(format!(
                        "El fichero `{}` no se ha podido extraer: {reason}",
                        file.path
                    ));
                    checked.checked += 1;
                    continue;
                }
                Err(other) => return Err(other),
            }
            let path = self.d.staging.path(run, &name).await?;
            let digest = self.d.digester.sha256(&path).await?;
            if !digest.eq_ignore_ascii_case(&file.sha256) {
                checked.findings.push(format!(
                    "El fichero `{}` no coincide con su huella del índice",
                    file.path
                ));
            }
            checked.checked += 1;
            self.d.progress.advance(id, n as u64 + 1);
        }
        Ok(())
    }

    /// The reduced check: every file entry read to its end (the zip checks its CRC).
    async fn whole_archive(
        &self,
        id: DrillId,
        archive: &dyn ArchiveEntries,
        checked: &mut Checked,
        cancel: &CancellationToken,
    ) -> Result<(), Stop> {
        checked.method = Some(DrillMethod::Archive);
        checked.reduced = true;
        let files: Vec<(usize, String)> = archive
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, e)| e.kind == ArchiveEntryKind::File)
            .map(|(i, e)| (i, e.path.clone()))
            .collect();
        checked.total = files.len() as u64;
        self.d
            .progress
            .phase(id, DrillPhase::Checking, Some(files.len() as u64));
        let mut buf = vec![0u8; 128 * 1024];
        for (n, (index, path)) in files.iter().enumerate() {
            check(cancel)?;
            let mut reader = archive.read(*index).await?;
            loop {
                check(cancel)?;
                match reader.read(&mut buf).await {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(e) => {
                        checked
                            .findings
                            .push(format!("La entrada `{path}` está dañada: {e}"));
                        break;
                    }
                }
            }
            checked.checked += 1;
            self.d.progress.advance(id, n as u64 + 1);
        }
        Ok(())
    }

    /// Deletes the staging folder and the test database of a drill (always).
    async fn cleanup(&self, id: DrillId, test: Option<&TestDatabase>) {
        self.d.progress.phase(id, DrillPhase::Cleanup, None);
        if let Err(e) = self.d.staging.cleanup(run_of(id)).await {
            tracing::warn!(drill = %id, error = %e, "drill staging not deleted");
        }
        if let Some(test) = test {
            self.drop_test_database(test).await;
        }
    }

    async fn drop_test_database(&self, test: &TestDatabase) {
        if !is_drill_database(test.database.as_str()) {
            return;
        }
        let Ok(Some(server)) = self.d.servers.get(test.server).await else {
            return;
        };
        let Some(access) = server.access(test.access).cloned() else {
            return;
        };
        let (Ok(conn), Ok(restorer)) = (
            resolve_access(
                &*self.d.secrets,
                test.server,
                server.host(),
                &access,
                TEST_SERVER_TIMEOUT,
            )
            .await,
            self.d.restorers.restorer(test.access),
        ) else {
            return;
        };
        match restorer.database_exists(&conn, &test.database).await {
            Ok(false) => {}
            Ok(true) => {
                if let Err(e) = restorer.drop_database(&conn, &test.database).await {
                    tracing::warn!(database = %test.database, error = %e, "drill database not dropped");
                }
            }
            Err(e) => {
                tracing::warn!(database = %test.database, error = %e, "drill database unknown");
            }
        }
    }

    /// What a previous process left (start-up): the staging folders and test databases of
    /// the drills that never ended. Returns how many were cleaned.
    pub async fn purge_leftovers(&self) -> usize {
        let leftovers = match self.d.journal.leftovers().await {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!(error = %e, "drill journal unreadable");
                return 0;
            }
        };
        for entry in &leftovers {
            if let Err(e) = self.d.staging.cleanup(run_of(entry.drill)).await {
                tracing::warn!(drill = %entry.drill, error = %e, "leftover drill folder kept");
            }
            if let Some(test) = &entry.test_database {
                self.drop_test_database(test).await;
            }
            if let Err(e) = self.d.journal.end(entry.drill).await {
                tracing::warn!(drill = %entry.drill, error = %e, "drill journal not closed");
            }
        }
        if !leftovers.is_empty() {
            tracing::info!(
                drills = leftovers.len(),
                "leftovers of interrupted drills purged"
            );
        }
        leftovers.len()
    }
}

/// A file of the sample, from the index.
#[derive(Debug, Clone)]
struct SampleFile {
    path: String,
    zip_entry: String,
    sha256: String,
    size: u64,
}

/// Bytes the temporary SQLite needs (the explorer's estimate).
fn sqlite_bytes(report: Option<&IndexReport>, version: &BackupVersion) -> u64 {
    let tables: Vec<_> = report
        .map(|r| r.meta.tables.iter().filter(|t| t.kind != "view").collect())
        .unwrap_or_default();
    if tables.iter().any(|t| t.dump_bytes.is_some()) {
        tables
            .iter()
            .map(|t| estimate_table(t.dump_bytes.unwrap_or(0), t.rows, None))
            .sum()
    } else {
        estimate_table(version.original_size().bytes(), None, None)
    }
}

/// The tables and rows a restore must give: from the index, else from the manifest.
fn expected_tables(
    report: Option<&IndexReport>,
    manifest: &crate::ports::VersionManifest,
) -> Vec<(String, Option<u64>)> {
    if let Some(r) = report
        && r.meta.tables.iter().any(|t| t.kind != "view")
    {
        return r
            .meta
            .tables
            .iter()
            .filter(|t| t.kind != "view")
            .map(|t| (t.name.clone(), t.rows))
            .collect();
    }
    manifest
        .tables
        .iter()
        .map(|t| (t.name.clone(), t.rows))
        .collect()
}

/// PostgreSQL tables of another schema are `schema.table` in the SQLite conversion.
fn align_names(
    expected: &[(String, Option<u64>)],
    report: Option<&IndexReport>,
    actual: &[(String, u64)],
) -> Vec<(String, Option<u64>)> {
    expected
        .iter()
        .map(|(name, rows)| {
            if actual.iter().any(|(a, _)| a == name) {
                return (name.clone(), *rows);
            }
            let qualified = report.and_then(|r| {
                r.meta
                    .tables
                    .iter()
                    .find(|t| &t.name == name)
                    .and_then(|t| t.schema.as_ref())
                    .map(|s| format!("{s}.{name}"))
            });
            match qualified {
                Some(q) if actual.iter().any(|(a, _)| a == &q) => (q, *rows),
                _ => (name.clone(), *rows),
            }
        })
        .collect()
}

fn check(cancel: &CancellationToken) -> Result<(), Stop> {
    if cancel.is_cancelled() {
        Err(Stop::Cancelled)
    } else {
        Ok(())
    }
}

/// Sleeps `duration` unless cancelled first.
async fn sleep_or_cancel(
    sleeper: &dyn Sleeper,
    duration: Duration,
    cancel: &CancellationToken,
) -> Result<(), Stop> {
    let sleep = sleeper.sleep(duration);
    futures::pin_mut!(sleep);
    let cancelled = cancel.cancelled();
    futures::pin_mut!(cancelled);
    match futures::future::select(sleep, cancelled).await {
        futures::future::Either::Left(_) => Ok(()),
        futures::future::Either::Right(_) => Err(Stop::Cancelled),
    }
}
