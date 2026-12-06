//! In-memory fakes of the space ports and [`SpaceEnv`], a wired space context for tests
//! (feature `testing`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc
)]

use arka_time::Timestamp;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use arka_domain::DomainEvent;
use arka_domain::inventory::{AccessKind, Server};
use arka_domain::ops::{SpacePath, SpaceReading, SpaceSubject, SpaceWatch, SpaceWatchParts};
use arka_domain::shared::{ByteSize, ServerId};
use async_trait::async_trait;
use futures::executor::block_on;

use super::SpaceContext;
use super::ports::{
    DataDirProbe, SpaceMethod, SpacePathRow, SpaceProbe, SpaceProbes, SpaceReader,
    SpaceWatchRepository,
};
use super::{register_commands, register_queries};
use crate::bus::{CommandBus, QueryBus};
use crate::ports::{
    ConnectorError, ConnectorErrorKind, RepoError, ResolvedAccess, SecretStore, ServerSlot,
    ServerSlots, TransferContext,
};
use crate::source_control::ports::{ExecCapability, ExecCapabilityStore};
use crate::source_control::testing::MemoryCapabilities;
use crate::testing::{InstantSleeper, TestEnv, lock, sftp_access};

fn copy(w: &SpaceWatch, version: u64) -> SpaceWatch {
    SpaceWatch::restore(SpaceWatchParts {
        subject: w.subject(),
        enabled: w.enabled(),
        policy: w.policy(),
        paths: w.paths().to_vec(),
        observed_at: w.observed_at(),
        version,
    })
}

/// `space_watch` and, at once, `rm_space` (the paths of the saved watches).
#[derive(Default)]
pub struct MemorySpaceWatches {
    items: Mutex<Vec<SpaceWatch>>,
    events: Mutex<Vec<DomainEvent>>,
    saves: AtomicUsize,
}

impl MemorySpaceWatches {
    #[must_use]
    pub fn saves(&self) -> usize {
        self.saves.load(Ordering::SeqCst)
    }

    #[must_use]
    pub fn events(&self) -> Vec<DomainEvent> {
        lock(&self.events).clone()
    }
}

#[async_trait]
impl SpaceWatchRepository for MemorySpaceWatches {
    async fn get(&self, subject: SpaceSubject) -> Result<Option<SpaceWatch>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .find(|w| w.subject() == subject)
            .map(|w| copy(w, w.version())))
    }

    async fn list(&self) -> Result<Vec<SpaceWatch>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .map(|w| copy(w, w.version()))
            .collect())
    }

    async fn save(&self, watch: &mut SpaceWatch) -> Result<(), RepoError> {
        let version = watch.version() + 1;
        let stored = copy(watch, version);
        let mut items = lock(&self.items);
        match items.iter_mut().find(|w| w.subject() == watch.subject()) {
            Some(existing) => *existing = stored,
            None => items.push(stored),
        }
        watch.set_version(version);
        lock(&self.events).extend(watch.pull_events());
        self.saves.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[async_trait]
impl SpaceReader for MemorySpaceWatches {
    async fn paths(&self, subject: Option<SpaceSubject>) -> Result<Vec<SpacePathRow>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .filter(|w| subject.is_none_or(|s| s == w.subject()))
            .filter(|w| w.enabled())
            .flat_map(|w| {
                let observed_at = w.observed_at().unwrap_or_default();
                w.paths().iter().map(move |p| SpacePathRow {
                    subject: w.subject(),
                    path: p.path.clone(),
                    level: p.level,
                    reading: p.reading,
                    shortfall: p.shortfall.clone(),
                    unavailable: p.unavailable.clone(),
                    measured_at: p.measured_at,
                    observed_at,
                })
            })
            .collect())
    }
}

/// What a fake probe answers for a path.
#[derive(Debug, Clone)]
pub enum ProbeAnswer {
    Free { total: Option<u64>, free: u64 },
    Unsupported,
    Fail(ConnectorErrorKind),
}

/// A probe of one method: answers by path (default: 50 % of 100 GB) and counts its calls.
pub struct FakeSpaceProbe {
    method: SpaceMethod,
    access: AccessKind,
    answers: Mutex<HashMap<String, ProbeAnswer>>,
    default: Mutex<ProbeAnswer>,
    calls: AtomicUsize,
}

impl FakeSpaceProbe {
    #[must_use]
    pub fn new(method: SpaceMethod, access: AccessKind) -> Self {
        Self {
            method,
            access,
            answers: Mutex::default(),
            default: Mutex::new(ProbeAnswer::Free {
                total: Some(100_000_000_000),
                free: 50_000_000_000,
            }),
            calls: AtomicUsize::new(0),
        }
    }

    pub fn answer(&self, path: &str, answer: ProbeAnswer) {
        lock(&self.answers).insert(path.to_owned(), answer);
    }

    pub fn answer_all(&self, answer: ProbeAnswer) {
        *lock(&self.default) = answer;
    }

    /// Every measure (each one is a connection to the server).
    #[must_use]
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl SpaceProbe for FakeSpaceProbe {
    fn method(&self) -> SpaceMethod {
        self.method
    }

    fn supports(&self, access: AccessKind) -> bool {
        access == self.access
    }

    async fn measure(
        &self,
        _conn: &ResolvedAccess,
        path: &SpacePath,
        _ctx: &TransferContext,
    ) -> Result<SpaceReading, ConnectorError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let answer = lock(&self.answers)
            .get(path.as_str())
            .cloned()
            .unwrap_or_else(|| lock(&self.default).clone());
        match answer {
            ProbeAnswer::Free { total, free } => {
                Ok(SpaceReading::new(total.map(ByteSize::new), ByteSize::new(free)).unwrap())
            }
            ProbeAnswer::Unsupported => Err(ConnectorError::new(
                ConnectorErrorKind::Unsupported,
                "not reported",
            )),
            ProbeAnswer::Fail(kind) => Err(ConnectorError::new(kind, "boom")),
        }
    }
}

/// `@@datadir` of every MySQL access.
#[derive(Default)]
pub struct FakeDataDir {
    pub dir: Mutex<Option<String>>,
}

#[async_trait]
impl DataDirProbe for FakeDataDir {
    fn supports(&self, access: AccessKind) -> bool {
        matches!(access, AccessKind::MySql | AccessKind::Postgres)
    }

    async fn data_dir(&self, _conn: &ResolvedAccess) -> Result<Option<String>, ConnectorError> {
        Ok(lock(&self.dir).clone())
    }
}

/// Slots that can be held by a "backup" (`hold`) so a measure waits for them.
#[derive(Default)]
pub struct HeldSlots {
    held: Mutex<Vec<ServerId>>,
    acquired: AtomicUsize,
}

impl HeldSlots {
    pub fn hold(&self, server: ServerId) {
        lock(&self.held).push(server);
    }

    pub fn release(&self, server: ServerId) {
        lock(&self.held).retain(|s| *s != server);
    }

    #[must_use]
    pub fn acquired(&self) -> usize {
        self.acquired.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ServerSlots for HeldSlots {
    async fn acquire(&self, server: ServerId) -> ServerSlot {
        if lock(&self.held).contains(&server) {
            // Held by a backup for longer than the wait of a measure.
            futures::future::pending::<()>().await;
        }
        self.acquired.fetch_add(1, Ordering::SeqCst);
        ServerSlot::new(())
    }
}

/// A space context over a [`TestEnv`], with one fake probe per method.
pub struct SpaceEnv {
    pub base: TestEnv,
    pub watches: Arc<MemorySpaceWatches>,
    pub df: Arc<FakeSpaceProbe>,
    pub statvfs: Arc<FakeSpaceProbe>,
    pub avbl: Arc<FakeSpaceProbe>,
    pub local: Arc<FakeSpaceProbe>,
    pub data_dir: Arc<FakeDataDir>,
    pub capabilities: Arc<MemoryCapabilities>,
    pub slots: Arc<HeldSlots>,
    pub ctx: SpaceContext,
}

impl Default for SpaceEnv {
    fn default() -> Self {
        Self::new()
    }
}

impl SpaceEnv {
    #[must_use]
    pub fn new() -> Self {
        let base = TestEnv::new();
        let watches = Arc::new(MemorySpaceWatches::default());
        let df = Arc::new(FakeSpaceProbe::new(SpaceMethod::Df, AccessKind::Sftp));
        let statvfs = Arc::new(FakeSpaceProbe::new(
            SpaceMethod::SftpStatvfs,
            AccessKind::Sftp,
        ));
        let avbl = Arc::new(FakeSpaceProbe::new(SpaceMethod::FtpAvbl, AccessKind::Ftp));
        let local = Arc::new(FakeSpaceProbe::new(SpaceMethod::Local, AccessKind::Local));
        let data_dir = Arc::new(FakeDataDir::default());
        let capabilities = Arc::new(MemoryCapabilities::default());
        let slots = Arc::new(HeldSlots::default());
        let ctx = SpaceContext {
            servers: base.servers.clone(),
            plans: base.plans.clone(),
            schematic: base.reader.clone(),
            settings: base.settings.clone(),
            watches: watches.clone(),
            reader: watches.clone(),
            probes: SpaceProbes::new(vec![
                df.clone(),
                statvfs.clone(),
                avbl.clone(),
                local.clone(),
            ]),
            data_dirs: vec![data_dir.clone()],
            capabilities: capabilities.clone(),
            secrets: base.secrets.clone(),
            destination: base.store.clone(),
            slots: slots.clone(),
            sleeper: Arc::new(InstantSleeper::default()),
            clock: base.clock.clone(),
            storage: None,
        };
        Self {
            base,
            watches,
            df,
            statvfs,
            avbl,
            local,
            data_dir,
            capabilities,
            slots,
            ctx,
        }
    }

    #[must_use]
    pub fn commands(&self) -> CommandBus {
        register_commands(CommandBus::builder_without_transactions(), &self.ctx).build()
    }

    #[must_use]
    pub fn queries(&self) -> QueryBus {
        register_queries(QueryBus::builder(), &self.ctx).build()
    }

    #[must_use]
    pub fn watch(&self, subject: SpaceSubject) -> Option<SpaceWatch> {
        block_on(self.watches.get(subject)).unwrap()
    }

    #[must_use]
    pub fn watch_saves(&self) -> usize {
        self.watches.saves()
    }

    /// Events the saves of the watches stored, by name.
    #[must_use]
    pub fn events_named(&self, name: &str) -> usize {
        self.watches
            .events()
            .iter()
            .filter(|e| e.name() == name)
            .count()
    }

    /// A server with an SFTP access (trusted key) and its password in the keychain.
    #[must_use]
    pub fn sftp_server(&self, name: &str) -> Server {
        let server = self
            .base
            .seed_server(name, vec![sftp_access(Some(crate::testing::FINGERPRINT))]);
        self.secret("arka/web-01/sftp");
        server
    }

    pub fn secret(&self, reference: &str) {
        block_on(self.base.secrets.put(
            &arka_domain::inventory::SecretRef::new(reference).unwrap(),
            &secrecy::SecretString::from("pw".to_owned()),
        ))
        .unwrap();
    }

    /// The access may run commands (`df`).
    pub fn can_exec(&self, server: ServerId) {
        block_on(self.capabilities.put(&ExecCapability {
            server,
            access: AccessKind::Sftp,
            can_exec: true,
            git_version: None,
            checked_at: Timestamp::now(),
        }))
        .unwrap();
    }
}
