//! Ports of the operations context: system notifications and the webhook (RF-21), the
//! verification of stored versions (RF-22), the scan of the repository (RF-25), the XML of
//! the configuration and the sealing of its secrets (SDD §9.5), and the activity log.

use arka_domain::catalog::{ContentsSummary, RepositoryPath};
use arka_domain::shared::{
    ByteSize, DestinationId, PlanId, RestoreId, RunId, ServerId, Sha256, VersionId,
};
use arka_domain::tasks::SourceKind;
use arka_time::{SignedDuration, Timestamp};
use async_trait::async_trait;
use secrecy::SecretString;
use thiserror::Error;

use super::config::ConfigDocument;
use crate::dto::{ActivityCategory, ActivityLevel};
use crate::ports::{RepoError, StoreError, TransferContext};

// --- Notifications ---------------------------------------------------------------------------

/// What a notification is about (Ajustes → Notificaciones has one switch per kind).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NotificationKind {
    RunFailed,
    RestoreFailed,
    /// The repository volume is running out of space.
    LowSpace,
    /// The SSH host key or the TLS certificate of a server changed (TOFU, SDD §16).
    HostKeyChanged,
    /// A stored version is corrupt or missing (RF-22).
    VerificationFailed,
    /// Optional, off by default.
    RunSucceeded,
    /// The periodic report (SDD §10.14): its own schedule and channels decide.
    Report,
}

impl NotificationKind {
    pub const ALL: [Self; 7] = [
        Self::RunFailed,
        Self::RestoreFailed,
        Self::LowSpace,
        Self::HostKeyChanged,
        Self::VerificationFailed,
        Self::RunSucceeded,
        Self::Report,
    ];

    /// Stable name (`runFailed`), also the `event` of the webhook.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RunFailed => "runFailed",
            Self::RestoreFailed => "restoreFailed",
            Self::LowSpace => "lowSpace",
            Self::HostKeyChanged => "hostKeyChanged",
            Self::VerificationFailed => "verificationFailed",
            Self::RunSucceeded => "runSucceeded",
            Self::Report => "report",
        }
    }
}

/// Severity of a notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum NotificationLevel {
    Info,
    Warn,
    Error,
}

impl NotificationLevel {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

/// Where a click on the notification takes the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NotificationTarget {
    /// The alert of the notification centre it comes from (SDD §10.10).
    Alert(arka_domain::shared::AlertId),
    Run(RunId),
    Restore(RestoreId),
    Version(VersionId),
    Server(ServerId),
    Settings,
    /// «Ya puedes expulsarlo» (SDD §6.3.1): the plan whose removable source volume can be
    /// ejected; the click offers «Expulsar».
    EjectSource(arka_domain::shared::PlanId),
}

impl NotificationTarget {
    /// `(kind, id)` for the webhook payload.
    #[must_use]
    pub fn parts(&self) -> (&'static str, Option<String>) {
        match self {
            Self::Alert(id) => ("alert", Some(id.to_string())),
            Self::Run(id) => ("run", Some(id.to_string())),
            Self::Restore(id) => ("restore", Some(id.to_string())),
            Self::Version(id) => ("version", Some(id.to_string())),
            Self::Server(id) => ("server", Some(id.to_string())),
            Self::Settings => ("settings", None),
            Self::EjectSource(id) => ("ejectSource", Some(id.to_string())),
        }
    }
}

/// A notification ready to show. Texts are already in Spanish (like the activity log).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub kind: NotificationKind,
    pub level: NotificationLevel,
    pub title: String,
    pub body: String,
    pub target: Option<NotificationTarget>,
    /// How many events it stands for (> 1 when the throttle grouped several).
    pub count: u32,
    pub occurred_at: Timestamp,
}

/// Why a notification or a webhook call could not be delivered.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotifyError {
    #[error("invalid webhook URL: {0}")]
    InvalidUrl(String),
    #[error("unreachable: {0}")]
    Unreachable(String),
    #[error("the server answered HTTP {0}")]
    Rejected(u16),
    #[error("timed out")]
    Timeout,
    #[error("unavailable: {0}")]
    Unavailable(String),
}

/// Shows system notifications (Notification Center, Windows toasts).
#[async_trait]
pub trait Notifier: Send + Sync {
    async fn notify(&self, notification: &Notification) -> Result<(), NotifyError>;
}

/// What the webhook receives, serialised as JSON by the adapter:
/// `{ app, version, host, event, level, title, body, count, occurredAt, target? }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookMessage {
    /// The computer that sends it ("Mac mini de Ana").
    pub host: String,
    pub notification: Notification,
    /// "Probar" in Ajustes: the payload says `event: "test"`.
    pub test: bool,
}

/// Sends `POST <url>` with a JSON body. The URL may carry secrets (tokens): it only travels
/// as a [`SecretString`].
#[async_trait]
pub trait WebhookClient: Send + Sync {
    /// The HTTP status of a 2xx answer; anything else is an error.
    async fn post(&self, url: &SecretString, message: &WebhookMessage) -> Result<u16, NotifyError>;
}

/// Which kinds of notification the user wants (system and webhook alike).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct NotificationPrefs {
    pub run_failed: bool,
    pub restore_failed: bool,
    pub low_space: bool,
    pub host_key_changed: bool,
    pub verification_failed: bool,
    pub run_succeeded: bool,
}

impl Default for NotificationPrefs {
    /// Failures, low space, changed host keys and verification problems on; successes off.
    fn default() -> Self {
        Self {
            run_failed: true,
            restore_failed: true,
            low_space: true,
            host_key_changed: true,
            verification_failed: true,
            run_succeeded: false,
        }
    }
}

impl NotificationPrefs {
    #[must_use]
    pub const fn allows(&self, kind: NotificationKind) -> bool {
        match kind {
            NotificationKind::RunFailed => self.run_failed,
            NotificationKind::RestoreFailed => self.restore_failed,
            NotificationKind::LowSpace => self.low_space,
            NotificationKind::HostKeyChanged => self.host_key_changed,
            NotificationKind::VerificationFailed => self.verification_failed,
            NotificationKind::RunSucceeded => self.run_succeeded,
            NotificationKind::Report => true,
        }
    }
}

// --- Verification (RF-22) --------------------------------------------------------------------

/// When the periodic verification runs: every `every_days`, inside the quiet hours
/// `[window_start_hour, window_end_hour)` of this computer (`end < start` wraps midnight;
/// `end == start` means any hour).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerificationSchedule {
    pub enabled: bool,
    pub every_days: u16,
    pub window_start_hour: u8,
    pub window_end_hour: u8,
}

impl Default for VerificationSchedule {
    /// Weekly, between 01:00 and 06:00.
    fn default() -> Self {
        Self {
            enabled: true,
            every_days: 7,
            window_start_hour: 1,
            window_end_hour: 6,
        }
    }
}

impl VerificationSchedule {
    pub const MAX_EVERY_DAYS: u16 = 90;

    /// Whether `local` (a time of this computer) is inside the quiet hours.
    #[must_use]
    pub fn in_window(&self, local: &arka_time::CivilDateTime) -> bool {
        let hour = u8::try_from(local.hour()).unwrap_or(0);
        let (start, end) = (self.window_start_hour, self.window_end_hour);
        if start == end {
            true
        } else if start < end {
            (start..end).contains(&hour)
        } else {
            hour >= start || hour < end
        }
    }

    /// Whether a pass is due: enabled and the last one is older than `every_days`.
    #[must_use]
    pub fn is_due(&self, last_pass: Option<Timestamp>, now: Timestamp) -> bool {
        self.enabled
            && last_pass.is_none_or(|last| {
                now - last >= SignedDuration::from_hours(24 * (i64::from(self.every_days.max(1))))
            })
    }
}

/// What the re-hash found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntegrityOutcome {
    /// The SHA-256 of the stored file matches the registry.
    Intact,
    Corrupt {
        actual: Sha256,
    },
    /// The file is not in the destination.
    Missing,
}

/// The sidecar index of the version (SDD §12.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexIntegrity {
    /// The version has no sidecar (older versions, or not delivered).
    Absent,
    /// Identical to the copy inside the zip.
    Intact,
    /// It differed from the copy inside the zip and was regenerated from it.
    Repaired,
    /// It differs and could not be regenerated (read-only destination, zip without index…).
    Unrepairable(String),
}

/// The result of verifying one version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegrityReport {
    pub outcome: IntegrityOutcome,
    pub index: IndexIntegrity,
}

/// Re-hashes stored versions. CPU and disk work: the adapter runs it off the async runtime,
/// at low priority, and honours the cancellation of `ctx`.
#[async_trait]
pub trait VersionVerifier: Send + Sync {
    async fn verify(
        &self,
        file: &RepositoryPath,
        expected: &Sha256,
        ctx: &TransferContext,
    ) -> Result<IntegrityReport, StoreError>;

    /// Re-hashes a copy on any volume of this computer (another destination than *Este
    /// Mac*, SDD §10.8: "en todos los destinos conectados").
    async fn verify_file(
        &self,
        file: &std::path::Path,
        expected: &Sha256,
        ctx: &TransferContext,
    ) -> Result<IntegrityReport, StoreError> {
        let _ = (expected, ctx);
        Err(StoreError::Unavailable(format!(
            "{} cannot be verified",
            file.display()
        )))
    }
}

/// State of the periodic verification (Ajustes → Verificación).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VerificationProgress {
    pub running: bool,
    /// Versions checked in the pass in flight.
    pub checked: u32,
    /// Versions the pass in flight will check.
    pub total: u32,
    pub last_pass_at: Option<Timestamp>,
    pub next_pass_at: Option<Timestamp>,
}

/// The background verifier ("Verificar todo ahora").
pub trait VerificationRunner: Send + Sync {
    /// Starts a pass over every stored version now. `false` if one is already running.
    fn start(&self) -> bool;
    fn progress(&self) -> VerificationProgress;
}

// --- RebuildCatalog (RF-25) ------------------------------------------------------------------

/// Where the facts of a scanned version come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanOrigin {
    /// The sidecar `<version>.index.sqlite` (SDD §12.3): read first.
    Index,
    /// `manifest.json` inside the zip and the `.sha256` sidecar.
    Manifest,
    /// `.arka/catalog.json` of the destination (an encrypted copy, SDD §16.2).
    Catalog,
}

/// A version found in the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedVersion {
    pub file: RepositoryPath,
    /// Size of the file in the destination.
    pub stored_size: ByteSize,
    /// From the `.sha256` sidecar, or computed when the sidecar is missing.
    pub sha256: Sha256,
    pub version_id: Option<VersionId>,
    pub run_id: Option<RunId>,
    pub plan_id: Option<PlanId>,
    pub plan_name: Option<String>,
    pub server_id: Option<ServerId>,
    pub server_name: Option<String>,
    pub kind: SourceKind,
    pub created_at: Option<Timestamp>,
    pub original_size: ByteSize,
    pub contents: ContentsSummary,
    pub warnings: u32,
    pub origin: ScanOrigin,
    /// Where it was found (`None`: *Este Mac*).
    pub destination: Option<arka_domain::shared::DestinationId>,
    /// The copy found is encrypted (`.zip.age`): its key, size and SHA-256 (the version keeps
    /// those of the clear zip).
    pub sealed: Option<SealedScan>,
    /// A deduplicated version (its tree, ADR-013): what it read, reused and added.
    pub dedup: Option<arka_domain::catalog::DedupStats>,
}

/// An encrypted copy found by a scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedScan {
    pub key: arka_domain::storage::KeyId,
    pub size: ByteSize,
    pub sha256: Sha256,
}

/// A file that looks like a version but cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableFile {
    pub file: String,
    pub reason: String,
    /// An encrypted copy (or tree) of a locked destination: unlocking it and rebuilding
    /// again describes it (issue #27).
    pub locked: bool,
}

impl UnreadableFile {
    #[must_use]
    pub fn new(file: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            reason: reason.into(),
            locked: false,
        }
    }
}

/// What a scan of the repository found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositoryScan {
    pub versions: Vec<ScannedVersion>,
    pub unreadable: Vec<UnreadableFile>,
    /// Destinations that could not be looked at (not mounted, not reachable, an error):
    /// what they hold is unknown, so the registry must not call their versions missing.
    pub unscanned: Vec<DestinationId>,
}

/// Walks the repository of a destination (`<server>/<plan>/<version>.zip`).
#[async_trait]
pub trait RepositoryScanner: Send + Sync {
    async fn scan(&self) -> Result<RepositoryScan, StoreError>;
}

// --- Configuration XML (SDD §9.5) ------------------------------------------------------------

/// Why a configuration file was rejected before reading its elements.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfigFormatError {
    #[error("the file is {bytes} bytes; the limit is {limit}")]
    TooLarge { bytes: usize, limit: usize },
    /// Not XML, a DTD or entity, a wrong root element or namespace…
    #[error("malformed configuration: {0}")]
    Malformed(String),
    /// A format version this Arka does not know.
    #[error("unsupported configuration version {0}")]
    UnsupportedVersion(String),
}

/// Reads and writes the XML of a [`ConfigDocument`]. Syntax only: the values are validated by
/// the application with the domain constructors.
pub trait ConfigCodec: Send + Sync {
    fn encode(&self, document: &ConfigDocument) -> Result<String, ConfigFormatError>;
    /// Safe parsing: no DTD, no external or custom entities, size and version checked.
    fn decode(&self, xml: &str) -> Result<ConfigDocument, ConfigFormatError>;
}

/// Why sealed secrets could not be opened.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CipherError {
    #[error("wrong password")]
    WrongPassword,
    #[error("malformed sealed data: {0}")]
    Malformed(String),
    #[error("{0}")]
    Internal(String),
}

/// Seals and opens the secrets of one configuration file.
pub trait SecretSeal: Send + Sync {
    /// The secret encrypted, in base64.
    fn seal(&self, secret: &SecretString) -> Result<String, CipherError>;
    fn open(&self, sealed: &str) -> Result<SecretString, CipherError>;
}

/// Password-protected sealing of secrets (`age`): a key protected with the password
/// (scrypt, once per file) and every secret encrypted to that key.
#[async_trait]
pub trait ConfigCipher: Send + Sync {
    /// A new seal protected by `password`, and the sealed key to keep in the file.
    async fn create(
        &self,
        password: &SecretString,
    ) -> Result<(Box<dyn SecretSeal>, String), CipherError>;
    /// Opens the seal of a file with its password ([`CipherError::WrongPassword`]).
    async fn open(
        &self,
        sealed_key: &str,
        password: &SecretString,
    ) -> Result<Box<dyn SecretSeal>, CipherError>;
}

// --- Activity log ----------------------------------------------------------------------------

/// Appends entries that are not domain events (summary of an import, of a rebuild…).
#[async_trait]
pub trait ActivityRecorder: Send + Sync {
    async fn record(
        &self,
        at: Timestamp,
        category: ActivityCategory,
        level: ActivityLevel,
        key: &'static str,
        message: String,
    ) -> Result<(), RepoError>;
}

// --- Registry --------------------------------------------------------------------------------

/// Every version of the registry, whatever its plan or status (`RebuildCatalog`).
#[async_trait]
pub trait VersionCatalog: Send + Sync {
    async fn all(&self) -> Result<Vec<arka_domain::catalog::BackupVersion>, RepoError>;
}
