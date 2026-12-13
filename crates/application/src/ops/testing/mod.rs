//! In-memory fakes of the operations ports, reusable by other crates' tests (`testing`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc
)]

mod alerts;

pub use alerts::MemoryAlertRepository;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use arka_domain::catalog::{BackupVersion, ContentsSummary, RepositoryPath};
use arka_domain::inventory::SecretRef;
use arka_domain::shared::{ByteSize, DestinationId, PlanId, RunId, Sha256, VersionId};
use arka_domain::tasks::SourceKind;
use arka_time::Timestamp;
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};

use super::config::ConfigDocument;
use super::lock;
use super::notifications::{NotificationDeps, WEBHOOK_SECRET, WebhookUrl};
use super::ports::{
    ActivityRecorder, CipherError, ConfigCipher, ConfigCodec, ConfigFormatError, IndexIntegrity,
    IntegrityOutcome, IntegrityReport, Notification, Notifier, NotifyError, RepositoryScan,
    RepositoryScanner, ScanOrigin, ScannedVersion, SecretSeal, UnreadableFile,
    VerificationProgress, VerificationRunner, VersionCatalog, VersionVerifier, WebhookClient,
    WebhookMessage,
};
use super::{OpsContext, register_commands, register_queries};
use crate::bus::{CommandBus, NoTransaction, QueryBus};
use crate::dto::{ActivityCategory, ActivityLevel};
use crate::ports::{RepoError, SecretStore, StoreError, TransferContext};
use crate::testing::{FakeSystemInfo, MemoryVersionRepository, TestEnv};

// --- Notifications ---------------------------------------------------------------------------

/// Keeps every notification shown.
#[derive(Debug, Default)]
pub struct RecordingNotifier {
    shown: Mutex<Vec<Notification>>,
}

impl RecordingNotifier {
    #[must_use]
    pub fn shown(&self) -> Vec<Notification> {
        lock(&self.shown).clone()
    }
}

#[async_trait]
impl Notifier for RecordingNotifier {
    async fn notify(&self, notification: &Notification) -> Result<(), NotifyError> {
        lock(&self.shown).push(notification.clone());
        Ok(())
    }
}

/// Keeps every webhook call (`(url, message)`) and answers what it is told (204 by default).
#[derive(Debug)]
pub struct RecordingWebhook {
    posted: Mutex<Vec<(String, WebhookMessage)>>,
    answer: Mutex<Result<u16, NotifyError>>,
}

impl Default for RecordingWebhook {
    fn default() -> Self {
        Self {
            posted: Mutex::default(),
            answer: Mutex::new(Ok(204)),
        }
    }
}

impl RecordingWebhook {
    #[must_use]
    pub fn posted(&self) -> Vec<(String, WebhookMessage)> {
        lock(&self.posted).clone()
    }

    pub fn answer(&self, answer: Result<u16, NotifyError>) {
        *lock(&self.answer) = answer;
    }
}

#[async_trait]
impl WebhookClient for RecordingWebhook {
    async fn post(&self, url: &SecretString, message: &WebhookMessage) -> Result<u16, NotifyError> {
        lock(&self.posted).push((url.expose_secret().to_owned(), message.clone()));
        lock(&self.answer).clone()
    }
}

// --- Verification ----------------------------------------------------------------------------

/// Intact unless told otherwise, per file.
#[derive(Debug, Default)]
pub struct FakeVerifier {
    corrupt: Mutex<HashSet<String>>,
    missing: Mutex<HashSet<String>>,
    index: Mutex<HashMap<String, IndexIntegrity>>,
    calls: AtomicU32,
}

impl FakeVerifier {
    pub fn corrupt(&self, file: &str) {
        lock(&self.corrupt).insert(file.to_owned());
    }

    pub fn remove(&self, file: &str) {
        lock(&self.missing).insert(file.to_owned());
    }

    /// Back to intact.
    pub fn restore(&self, file: &str) {
        lock(&self.corrupt).remove(file);
        lock(&self.missing).remove(file);
    }

    pub fn index(&self, file: &str, state: IndexIntegrity) {
        lock(&self.index).insert(file.to_owned(), state);
    }

    #[must_use]
    pub fn calls(&self) -> u32 {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl VersionVerifier for FakeVerifier {
    async fn verify(
        &self,
        file: &RepositoryPath,
        _expected: &Sha256,
        _ctx: &TransferContext,
    ) -> Result<IntegrityReport, StoreError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let f = file.as_str();
        let outcome = if lock(&self.missing).contains(f) {
            IntegrityOutcome::Missing
        } else if lock(&self.corrupt).contains(f) {
            IntegrityOutcome::Corrupt {
                actual: Sha256::new("0".repeat(64)).unwrap(),
            }
        } else {
            IntegrityOutcome::Intact
        };
        Ok(IntegrityReport {
            outcome,
            index: lock(&self.index)
                .get(f)
                .cloned()
                .unwrap_or(IndexIntegrity::Absent),
        })
    }
}

/// A runner that only records that it was started.
#[derive(Debug, Default)]
pub struct FakeRunner {
    running: AtomicBool,
    starts: AtomicU32,
}

impl FakeRunner {
    #[must_use]
    pub fn starts(&self) -> u32 {
        self.starts.load(Ordering::SeqCst)
    }
}

impl VerificationRunner for FakeRunner {
    fn start(&self) -> bool {
        if self.running.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.starts.fetch_add(1, Ordering::SeqCst);
        true
    }

    fn progress(&self) -> VerificationProgress {
        VerificationProgress {
            running: self.running.load(Ordering::SeqCst),
            ..VerificationProgress::default()
        }
    }
}

// --- Rebuild ---------------------------------------------------------------------------------

/// A repository whose content the test describes.
#[derive(Debug, Default)]
pub struct FakeScanner {
    scan: Mutex<RepositoryScan>,
}

impl FakeScanner {
    pub fn push(&self, version: ScannedVersion) {
        let mut scan = lock(&self.scan);
        scan.versions.retain(|v| v.file != version.file);
        scan.versions.push(version);
    }

    pub fn unreadable(&self, file: &str, reason: &str) {
        lock(&self.scan)
            .unreadable
            .push(UnreadableFile::new(file, reason));
    }

    /// A destination the scan could not look at (unplugged, unreachable).
    pub fn unscanned(&self, destination: DestinationId) {
        lock(&self.scan).unscanned.push(destination);
    }

    /// An encrypted copy of a locked destination (issue #27).
    pub fn locked(&self, file: &str, reason: &str) {
        lock(&self.scan).unreadable.push(UnreadableFile {
            locked: true,
            ..UnreadableFile::new(file, reason)
        });
    }
}

#[async_trait]
impl RepositoryScanner for FakeScanner {
    async fn scan(&self) -> Result<RepositoryScan, StoreError> {
        Ok(lock(&self.scan).clone())
    }
}

/// A scanned database version of `file` (an index names `plan` when given).
#[must_use]
pub fn scanned(file: &str, plan: Option<PlanId>, sha256: &Sha256) -> ScannedVersion {
    ScannedVersion {
        file: RepositoryPath::new(file).unwrap(),
        stored_size: ByteSize::new(1_000),
        sha256: sha256.clone(),
        version_id: plan.map(|_| VersionId::new()),
        run_id: Some(RunId::new()),
        plan_id: plan,
        plan_name: None,
        server_id: None,
        server_name: Some("web-01".to_owned()),
        kind: SourceKind::Database,
        created_at: file.rsplit('/').next().and_then(|n| {
            arka_time::CivilDateTime::strptime("%Y-%m-%d_%H%M%S.zip", n)
                .ok()
                .and_then(arka_time::civil_to_timestamp)
        }),
        original_size: ByteSize::new(5_000),
        contents: ContentsSummary::Database {
            tables: 3,
            rows: 10,
            excluded_data: Vec::new(),
            server_version: None,
            breakdown: Vec::new(),
        },
        warnings: 0,
        origin: ScanOrigin::Index,
        destination: None,
        sealed: None,
        dedup: None,
    }
}

#[async_trait]
impl VersionCatalog for MemoryVersionRepository {
    async fn all(&self) -> Result<Vec<BackupVersion>, RepoError> {
        Ok(Self::all(self))
    }
}

// --- Configuration ---------------------------------------------------------------------------

/// Keeps the documents in memory: `encode` returns a handle (`doc:N`), `decode` reads it back.
/// Anything else is "malformed".
#[derive(Debug, Default)]
pub struct MemoryCodec {
    docs: Mutex<Vec<ConfigDocument>>,
}

impl MemoryCodec {
    /// The last encoded document.
    #[must_use]
    pub fn last(&self) -> Option<ConfigDocument> {
        lock(&self.docs).last().cloned()
    }

    /// Stores a document and returns its handle.
    #[must_use]
    pub fn put(&self, doc: ConfigDocument) -> String {
        let mut docs = lock(&self.docs);
        docs.push(doc);
        format!("doc:{}", docs.len() - 1)
    }
}

impl ConfigCodec for MemoryCodec {
    fn encode(&self, document: &ConfigDocument) -> Result<String, ConfigFormatError> {
        Ok(self.put(document.clone()))
    }

    fn decode(&self, xml: &str) -> Result<ConfigDocument, ConfigFormatError> {
        xml.strip_prefix("doc:")
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| lock(&self.docs).get(n).cloned())
            .ok_or_else(|| ConfigFormatError::Malformed("not a document".into()))
    }
}

/// Reversible "sealing": `sealed:<key>:<secret>`; the key is the password reversed.
#[derive(Debug, Default)]
pub struct FakeCipher;

struct FakeSeal(String);

impl SecretSeal for FakeSeal {
    fn seal(&self, secret: &SecretString) -> Result<String, CipherError> {
        Ok(format!("sealed:{}:{}", self.0, secret.expose_secret()))
    }

    fn open(&self, sealed: &str) -> Result<SecretString, CipherError> {
        let rest = sealed
            .strip_prefix("sealed:")
            .and_then(|r| r.strip_prefix(&format!("{}:", self.0)))
            .ok_or_else(|| CipherError::Malformed(sealed.to_owned()))?;
        Ok(SecretString::from(rest.to_owned()))
    }
}

fn key_of(password: &SecretString) -> String {
    password.expose_secret().chars().rev().collect()
}

#[async_trait]
impl ConfigCipher for FakeCipher {
    async fn create(
        &self,
        password: &SecretString,
    ) -> Result<(Box<dyn SecretSeal>, String), CipherError> {
        let key = key_of(password);
        Ok((Box::new(FakeSeal(key.clone())), format!("key:{key}")))
    }

    async fn open(
        &self,
        sealed_key: &str,
        password: &SecretString,
    ) -> Result<Box<dyn SecretSeal>, CipherError> {
        let key = key_of(password);
        if sealed_key != format!("key:{key}") {
            return Err(CipherError::WrongPassword);
        }
        Ok(Box::new(FakeSeal(key)))
    }
}

/// Keeps the activity entries (`key`, message).
#[derive(Debug, Default)]
pub struct RecordingActivity {
    entries: Mutex<Vec<(&'static str, String)>>,
}

impl RecordingActivity {
    #[must_use]
    pub fn keys(&self) -> Vec<&'static str> {
        lock(&self.entries).iter().map(|(k, _)| *k).collect()
    }

    #[must_use]
    pub fn messages(&self) -> Vec<String> {
        lock(&self.entries).iter().map(|(_, m)| m.clone()).collect()
    }
}

#[async_trait]
impl ActivityRecorder for RecordingActivity {
    async fn record(
        &self,
        _at: Timestamp,
        _category: ActivityCategory,
        _level: ActivityLevel,
        key: &'static str,
        message: String,
    ) -> Result<(), RepoError> {
        lock(&self.entries).push((key, message));
        Ok(())
    }
}

// --- Everything together ---------------------------------------------------------------------

/// The fakes of every operations port, plus buses over a [`TestEnv`].
pub struct OpsFakes {
    pub notifier: Arc<RecordingNotifier>,
    pub webhook: Arc<RecordingWebhook>,
    pub verifier: Arc<FakeVerifier>,
    pub runner: Arc<FakeRunner>,
    pub scanner: Arc<FakeScanner>,
    pub codec: Arc<MemoryCodec>,
    pub cipher: Arc<FakeCipher>,
    pub activity: Arc<RecordingActivity>,
    /// The notification centre (`alerts` and `rm_alerts` at once).
    pub alerts: Arc<MemoryAlertRepository>,
    /// The destinations (with *Este Mac*) and the daily settings, for the configuration XML.
    pub destinations: Arc<crate::storage::testing::MemoryDestinations>,
    pub daily: Arc<crate::daily::ports::MemoryDailyStore>,
}

impl Default for OpsFakes {
    fn default() -> Self {
        Self::new()
    }
}

impl OpsFakes {
    #[must_use]
    pub fn new() -> Self {
        Self {
            notifier: Arc::default(),
            webhook: Arc::default(),
            verifier: Arc::default(),
            runner: Arc::default(),
            scanner: Arc::default(),
            codec: Arc::default(),
            cipher: Arc::default(),
            activity: Arc::default(),
            alerts: Arc::default(),
            destinations: Arc::new(crate::storage::testing::MemoryDestinations::new(
                Arc::default(),
            )),
            daily: Arc::default(),
        }
    }

    #[must_use]
    pub fn context(&self, env: &TestEnv) -> OpsContext {
        OpsContext {
            verifier: self.verifier.clone(),
            verification: self.runner.clone(),
            scanner: self.scanner.clone(),
            catalog: env.versions.clone(),
            codec: self.codec.clone(),
            cipher: self.cipher.clone(),
            webhook: self.webhook.clone(),
            activity: self.activity.clone(),
            scope: Arc::new(NoTransaction),
            alerts: self.alerts.clone(),
            alert_reader: self.alerts.clone(),
            destinations: self.destinations.clone(),
            daily: self.daily.clone(),
        }
    }

    /// Every MVP command plus the operations ones.
    #[must_use]
    pub fn commands(&self, env: &TestEnv) -> CommandBus {
        let builder =
            crate::commands::register_all(CommandBus::builder_without_transactions(), &env.ctx);
        register_commands(builder, &env.ctx, &self.context(env)).build()
    }

    #[must_use]
    pub fn queries(&self, env: &TestEnv) -> QueryBus {
        let builder = crate::queries::register_all(QueryBus::builder(), &env.ctx);
        register_queries(builder, &env.ctx, &self.context(env)).build()
    }

    #[must_use]
    pub fn notification_deps(&self, env: &TestEnv) -> NotificationDeps {
        NotificationDeps {
            settings: env.settings.clone(),
            servers: env.servers.clone(),
            plans: env.plans.clone(),
            secrets: env.secrets.clone(),
            notifier: self.notifier.clone(),
            webhook: self.webhook.clone(),
            system: Arc::new(FakeSystemInfo),
            clock: env.clock.clone(),
        }
    }

    /// Stores a webhook URL as `SetWebhook` would.
    pub fn configure_webhook(&self, env: &TestEnv, url: &str) {
        let parsed = WebhookUrl::parse(&SecretString::from(url.to_owned())).unwrap();
        let reference = SecretRef::new(WEBHOOK_SECRET).unwrap();
        futures::executor::block_on(env.secrets.put(&reference, parsed.secret())).unwrap();
        env.settings.update(|s| {
            s.webhook = Some(reference);
            s.webhook_display = Some(parsed.display().to_owned());
        });
    }
}
