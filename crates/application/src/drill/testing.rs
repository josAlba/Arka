//! In-memory fakes of the drill ports and [`DrillFakes`], wired over a [`TestEnv`].
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc
)]

use arka_time::Timestamp;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arka_domain::drill::{LastDrill, RestoreDrill};
use arka_domain::shared::{DrillId, PlanId};
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncReadExt};

use super::DrillContext;
use super::dto::DrillDto;
use super::pipeline::{DrillDeps, DrillPipeline};
use super::ports::{
    DrillFilter, DrillJob, DrillJournal, DrillReader, DrillRepository, DrillRunner, DrillSettings,
    DrillStore, FileDigester, JournalEntry, PlanDrillSettings,
};
use super::progress::DrillProgress;
use super::scheduler::{DrillScheduler, DrillSchedulerDeps};
use crate::AppError;
use crate::dto::{DbEngine, Page, timestamp};
use crate::ops::ports::ActivityRecorder;
use crate::ports::{
    ConnectorError, ConnectorErrorKind, ConversionReport, ConvertOptions, ConvertedTable,
    DumpConverter, DumpConverters, PageRequest, RepoError, StoreError, Transfer, TransferContext,
};
use crate::testing::{MemoryOutbox, MemoryStorage, TestEnv, fake_sha256, lock};

/// Settings in memory.
#[derive(Default)]
pub struct MemoryDrillStore {
    settings: Mutex<DrillSettings>,
    plans: Mutex<BTreeMap<PlanId, PlanDrillSettings>>,
}

#[async_trait]
impl DrillStore for MemoryDrillStore {
    async fn settings(&self) -> Result<DrillSettings, RepoError> {
        Ok(*lock(&self.settings))
    }

    async fn save_settings(&self, settings: &DrillSettings) -> Result<(), RepoError> {
        *lock(&self.settings) = *settings;
        Ok(())
    }

    async fn plans(&self) -> Result<BTreeMap<PlanId, PlanDrillSettings>, RepoError> {
        Ok(lock(&self.plans).clone())
    }

    async fn save_plan(&self, plan: PlanId, settings: &PlanDrillSettings) -> Result<(), RepoError> {
        let mut plans = lock(&self.plans);
        if settings.is_default() {
            plans.remove(&plan);
        } else {
            plans.insert(plan, *settings);
        }
        Ok(())
    }
}

/// Finished drills in memory; their events go to the outbox.
pub struct MemoryDrillRepository {
    outbox: Arc<MemoryOutbox>,
    drills: Mutex<Vec<RestoreDrill>>,
}

impl MemoryDrillRepository {
    #[must_use]
    pub fn new(outbox: Arc<MemoryOutbox>) -> Self {
        Self {
            outbox,
            drills: Mutex::default(),
        }
    }

    #[must_use]
    pub fn all(&self) -> Vec<RestoreDrill> {
        lock(&self.drills).clone()
    }

    /// Records a drill as if it had run (the cadence of the scheduler).
    pub fn seed(&self, drill: RestoreDrill) {
        lock(&self.drills).push(drill);
    }
}

#[async_trait]
impl DrillRepository for MemoryDrillRepository {
    async fn save(&self, drill: &mut RestoreDrill) -> Result<(), RepoError> {
        self.outbox.push(drill.pull_events());
        lock(&self.drills).push(drill.clone());
        Ok(())
    }

    async fn last_by_plan(&self) -> Result<BTreeMap<PlanId, LastDrill>, RepoError> {
        let mut out: BTreeMap<PlanId, LastDrill> = BTreeMap::new();
        for d in lock(&self.drills).iter() {
            let last = LastDrill {
                at: d.finished_at(),
                skipped: d.outcome().is_skipped(),
            };
            out.entry(d.plan())
                .and_modify(|l| {
                    if last.at > l.at {
                        *l = last;
                    }
                })
                .or_insert(last);
        }
        Ok(out)
    }
}

impl MemoryDrillRepository {
    fn dto(d: &RestoreDrill) -> DrillDto {
        DrillDto {
            id: d.id().to_string(),
            version_id: d.version().to_string(),
            plan_id: d.plan().to_string(),
            plan_name: String::new(),
            server_name: String::new(),
            trigger: d.trigger().as_str().to_owned(),
            method: d.method().as_str().to_owned(),
            outcome: d.outcome().kind().to_owned(),
            reason: d.outcome().detail(),
            checked: d.checked(),
            total: d.total(),
            reduced: d.is_reduced(),
            findings: d.findings().to_vec(),
            started_at: timestamp(d.started_at()),
            finished_at: timestamp(d.finished_at()),
            duration_ms: d.duration_ms(),
        }
    }
}

#[async_trait]
impl DrillReader for MemoryDrillRepository {
    async fn list(
        &self,
        filter: &DrillFilter,
        page: PageRequest,
    ) -> Result<Page<DrillDto>, RepoError> {
        let mut all: Vec<DrillDto> = lock(&self.drills)
            .iter()
            .filter(|d| filter.plan.is_none_or(|p| p == d.plan()))
            .filter(|d| filter.version.is_none_or(|v| v == d.version()))
            .map(Self::dto)
            .collect();
        all.reverse();
        let total = all.len() as u64;
        let items = all
            .into_iter()
            .skip(usize::try_from(page.offset()).unwrap_or(usize::MAX))
            .take(page.page_size as usize)
            .collect();
        Ok(Page {
            items,
            total,
            page: page.page,
            page_size: page.page_size,
        })
    }
}

/// The journal in memory.
#[derive(Default)]
pub struct MemoryDrillJournal {
    entries: Mutex<Vec<JournalEntry>>,
}

impl MemoryDrillJournal {
    #[must_use]
    pub fn entries(&self) -> Vec<JournalEntry> {
        lock(&self.entries).clone()
    }

    pub fn put(&self, entry: JournalEntry) {
        lock(&self.entries).push(entry);
    }
}

#[async_trait]
impl DrillJournal for MemoryDrillJournal {
    async fn begin(&self, entry: &JournalEntry) -> Result<(), RepoError> {
        lock(&self.entries).push(entry.clone());
        Ok(())
    }

    async fn end(&self, drill: DrillId) -> Result<(), RepoError> {
        lock(&self.entries).retain(|e| e.drill != drill);
        Ok(())
    }

    async fn leftovers(&self) -> Result<Vec<JournalEntry>, RepoError> {
        Ok(self.entries())
    }
}

/// The SHA-256 of the fakes ([`fake_sha256`]) of a file of the staging area.
pub struct FakeDigester {
    store: Arc<MemoryStorage>,
}

#[async_trait]
impl FileDigester for FakeDigester {
    async fn sha256(&self, path: &Path) -> Result<String, StoreError> {
        let bytes = self
            .store
            .read_staged(path)
            .ok_or_else(|| StoreError::NotFound(path.display().to_string()))?;
        Ok(fake_sha256(&bytes).to_string())
    }
}

/// Records the drills it is given (the command tests run the pipeline themselves).
#[derive(Default)]
pub struct RecordingDrillRunner {
    submitted: Mutex<Vec<DrillJob>>,
    cancelled: Mutex<Vec<DrillId>>,
}

impl RecordingDrillRunner {
    #[must_use]
    pub fn submitted(&self) -> Vec<DrillJob> {
        lock(&self.submitted).clone()
    }

    #[must_use]
    pub fn cancelled(&self) -> Vec<DrillId> {
        lock(&self.cancelled).clone()
    }
}

impl DrillRunner for RecordingDrillRunner {
    fn submit(&self, job: DrillJob) -> Result<(), AppError> {
        lock(&self.submitted).push(job);
        Ok(())
    }

    fn cancel(&self, drill: DrillId) -> bool {
        let known = lock(&self.submitted).iter().any(|j| j.id == drill);
        if known {
            lock(&self.cancelled).push(drill);
        }
        known
    }
}

/// A converter of fake dumps: every line `table=rows` is a table with that many rows. A
/// line `fail` makes the conversion fail.
#[derive(Default)]
pub struct FakeConverter {
    converted: Mutex<Vec<std::path::PathBuf>>,
}

impl FakeConverter {
    /// Where it wrote databases.
    #[must_use]
    pub fn targets(&self) -> Vec<std::path::PathBuf> {
        lock(&self.converted).clone()
    }
}

#[async_trait]
impl DumpConverter for FakeConverter {
    fn supports(&self, engine: DbEngine) -> bool {
        matches!(engine, DbEngine::Mysql | DbEngine::Postgres)
    }

    async fn convert(
        &self,
        mut sql: Box<dyn AsyncRead + Unpin + Send>,
        target: &Path,
        _opts: &ConvertOptions,
        ctx: &TransferContext,
    ) -> Result<ConversionReport, ConnectorError> {
        let mut text = String::new();
        sql.read_to_string(&mut text)
            .await
            .map_err(|e| ConnectorError::new(ConnectorErrorKind::Protocol, e.to_string()))?;
        ctx.check()?;
        lock(&self.converted).push(target.to_path_buf());
        let mut tables = Vec::new();
        for line in text.lines() {
            if line.trim() == "fail" {
                return Err(ConnectorError::new(
                    ConnectorErrorKind::Protocol,
                    "syntax error near line 1",
                ));
            }
            if let Some((name, rows)) = line.split_once('=') {
                tables.push(ConvertedTable {
                    name: name.trim().to_owned(),
                    columns: Vec::new(),
                    primary_key: Vec::new(),
                    indexes: Vec::new(),
                    rows: rows.trim().parse().unwrap_or(0),
                    sampled: false,
                    create_sql: String::new(),
                    warnings: Vec::new(),
                });
            }
        }
        ctx.report(Transfer {
            bytes: text.len() as u64,
            items: tables.iter().map(|t| t.rows).sum(),
            current_item: None,
        });
        Ok(ConversionReport {
            tables,
            objects: Vec::new(),
            warnings: Vec::new(),
            bytes_read: text.len() as u64,
        })
    }
}

/// Records the audit entries.
#[derive(Default)]
pub struct RecordingActivity {
    entries: Mutex<Vec<(&'static str, String)>>,
}

impl RecordingActivity {
    #[must_use]
    pub fn entries(&self) -> Vec<(&'static str, String)> {
        lock(&self.entries).clone()
    }
}

#[async_trait]
impl ActivityRecorder for RecordingActivity {
    async fn record(
        &self,
        _at: Timestamp,
        _category: crate::dto::ActivityCategory,
        _level: crate::dto::ActivityLevel,
        key: &'static str,
        message: String,
    ) -> Result<(), RepoError> {
        lock(&self.entries).push((key, message));
        Ok(())
    }
}

/// The drill fakes of a [`TestEnv`].
pub struct DrillFakes {
    pub store: Arc<MemoryDrillStore>,
    pub repository: Arc<MemoryDrillRepository>,
    pub journal: Arc<MemoryDrillJournal>,
    pub runner: Arc<RecordingDrillRunner>,
    pub converter: Arc<FakeConverter>,
    pub progress: Arc<DrillProgress>,
    pub activity: Arc<RecordingActivity>,
    pub ctx: DrillContext,
}

impl DrillFakes {
    #[must_use]
    pub fn new(env: &TestEnv) -> Self {
        let store = Arc::new(MemoryDrillStore::default());
        let repository = Arc::new(MemoryDrillRepository::new(env.outbox.clone()));
        let runner = Arc::new(RecordingDrillRunner::default());
        let progress = Arc::new(DrillProgress::new());
        let activity = Arc::new(RecordingActivity::default());
        let ctx = DrillContext {
            store: store.clone(),
            repository: repository.clone(),
            reader: repository.clone(),
            runner: runner.clone(),
            progress: progress.clone(),
            activity: activity.clone(),
        };
        Self {
            store,
            repository,
            journal: Arc::new(MemoryDrillJournal::default()),
            runner,
            converter: Arc::new(FakeConverter::default()),
            progress,
            activity,
            ctx,
        }
    }

    /// The pipeline over the fakes of `env`.
    #[must_use]
    pub fn pipeline(&self, env: &TestEnv) -> DrillPipeline {
        DrillPipeline::new(self.deps(env))
    }

    /// The ports of the pipeline over the fakes of `env`.
    #[must_use]
    pub fn deps(&self, env: &TestEnv) -> DrillDeps {
        DrillDeps {
            versions: env.versions.clone(),
            plans: env.plans.clone(),
            servers: env.servers.clone(),
            runs: env.runs.clone(),
            destination: env.store.clone(),
            staging: env.store.clone(),
            archives: env.restore.archives.clone(),
            index: env.restore.index.clone(),
            converters: Arc::new(DumpConverters::new().with(self.converter.clone())),
            restorers: env.restore.ctx.registry.clone(),
            secrets: env.secrets.clone(),
            slots: env.restore.slots.clone(),
            digester: Arc::new(FakeDigester {
                store: env.store.clone(),
            }),
            repository: self.repository.clone(),
            journal: self.journal.clone(),
            store: self.store.clone(),
            clock: env.clock.clone(),
            sleeper: env.sleeper.clone(),
            progress: self.progress.clone(),
            storage: None,
            busy_poll: Duration::from_secs(15),
            reader: None,
        }
    }

    /// The scheduler over the fakes of `env`.
    #[must_use]
    pub fn scheduler(&self, env: &TestEnv) -> DrillScheduler {
        DrillScheduler::new(DrillSchedulerDeps {
            plans: env.plans.clone(),
            versions: env.versions.clone(),
            settings: env.settings.clone(),
            store: self.store.clone(),
            repository: self.repository.clone(),
            progress: self.progress.clone(),
            runner: self.runner.clone(),
            clock: env.clock.clone(),
        })
    }
}
