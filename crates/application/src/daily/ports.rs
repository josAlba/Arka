//! Ports of the daily operations (SDD §10.12–§10.14): the settings of this package, the power and network
//! of this computer (SDD §10.13), the deferred runs, the e-mail (SDD §10.14), the read side
//! of the report and the calendar, and `~/.ssh/config` (SDD §14.4).

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Duration;

use arka_domain::inventory::SecretRef;
use arka_domain::ops::{AlertKind, Severity};
use arka_domain::shared::{PlanId, RunId, ServerId};
use arka_domain::tasks::{NetworkCost, PowerState, RunConditions, UnmetCondition};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use secrecy::SecretString;
use thiserror::Error;

use crate::ops::ports::NotificationPrefs;
use crate::ports::RepoError;

// --- Settings --------------------------------------------------------------------------------

/// How often the report is sent (SDD §10.14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ReportFrequency {
    Daily,
    #[default]
    Weekly,
    Monthly,
}

impl ReportFrequency {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Weekly => "weekly",
            Self::Monthly => "monthly",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "daily" => Some(Self::Daily),
            "weekly" => Some(Self::Weekly),
            "monthly" => Some(Self::Monthly),
            _ => None,
        }
    }
}

/// When the report is generated and where it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct ReportSchedule {
    pub enabled: bool,
    pub frequency: ReportFrequency,
    /// ISO weekday of the weekly report (1 = Monday … 7 = Sunday).
    pub weekday: u8,
    /// Day of the month of the monthly report (1..=28).
    pub day_of_month: u8,
    /// Local time.
    pub hour: u8,
    pub minute: u8,
    /// Channels.
    pub notify: bool,
    pub email: bool,
    pub webhook: bool,
}

impl Default for ReportSchedule {
    /// Every Monday at 09:00, as a system notification.
    fn default() -> Self {
        Self {
            enabled: true,
            frequency: ReportFrequency::Weekly,
            weekday: 1,
            day_of_month: 1,
            hour: 9,
            minute: 0,
            notify: true,
            email: false,
            webhook: false,
        }
    }
}

/// How the SMTP connection is protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum EmailSecurity {
    /// Plain connection upgraded with `STARTTLS` (port 587). Refused if the server does not
    /// offer it.
    #[default]
    StartTls,
    /// TLS from the first byte (port 465).
    Tls,
    /// No TLS at all: only when the user turns it off explicitly.
    None,
}

impl EmailSecurity {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StartTls => "starttls",
            Self::Tls => "tls",
            Self::None => "none",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "starttls" => Some(Self::StartTls),
            "tls" => Some(Self::Tls),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

/// The SMTP server of the user. The password lives in the keychain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailServer {
    pub host: String,
    pub port: u16,
    pub security: EmailSecurity,
    /// `None`: no authentication.
    pub user: Option<String>,
    /// Where the password lives in the keychain (`None`: none stored).
    pub password: Option<SecretRef>,
    pub from: String,
    pub to: Vec<String>,
}

/// The settings of the daily operations, apart from [`crate::ports::Settings`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DailySettings {
    /// The general run conditions (a task may override them).
    pub conditions: RunConditions,
    /// Wake this computer 2 minutes before the next scheduled copy.
    pub wake_for_copies: bool,
    pub report: ReportSchedule,
    /// `None`: e-mail not configured.
    pub email: Option<EmailServer>,
    /// Which alerts go by e-mail (same kinds as the system notifications).
    pub email_alerts: NotificationPrefs,
}

/// Where the settings and the date of the last report live (the `settings` table).
#[async_trait]
pub trait DailyStore: Send + Sync {
    async fn settings(&self) -> Result<DailySettings, RepoError>;
    async fn save_settings(&self, settings: &DailySettings) -> Result<(), RepoError>;
    /// When the last periodic report went out.
    async fn report_sent_at(&self) -> Result<Option<DateTime<Utc>>, RepoError>;
    async fn set_report_sent_at(&self, at: DateTime<Utc>) -> Result<(), RepoError>;
}

/// In-memory [`DailyStore`] (tests).
#[derive(Debug, Default)]
pub struct MemoryDailyStore {
    state: Mutex<(DailySettings, Option<DateTime<Utc>>)>,
}

impl MemoryDailyStore {
    fn lock(&self) -> std::sync::MutexGuard<'_, (DailySettings, Option<DateTime<Utc>>)> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[async_trait]
impl DailyStore for MemoryDailyStore {
    async fn settings(&self) -> Result<DailySettings, RepoError> {
        Ok(self.lock().0.clone())
    }

    async fn save_settings(&self, settings: &DailySettings) -> Result<(), RepoError> {
        self.lock().0 = settings.clone();
        Ok(())
    }

    async fn report_sent_at(&self) -> Result<Option<DateTime<Utc>>, RepoError> {
        Ok(self.lock().1)
    }

    async fn set_report_sent_at(&self, at: DateTime<Utc>) -> Result<(), RepoError> {
        self.lock().1 = Some(at);
        Ok(())
    }
}

// --- Power and network (SDD §10.13) ----------------------------------------------------------

/// Whether this computer can be woken up by Arka.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WakeSupport {
    /// Not tried yet.
    #[default]
    Unknown,
    Supported,
    /// The system refused it (macOS asks for administrator rights).
    NeedsPermission,
    /// Not available on this system.
    Unsupported,
}

impl WakeSupport {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Supported => "supported",
            Self::NeedsPermission => "needsPermission",
            Self::Unsupported => "unsupported",
        }
    }
}

/// What the adapter of this system can tell (Ajustes says what it cannot).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct PowerCapabilities {
    /// The computer has a battery (a laptop).
    pub battery: bool,
    /// The cost of the network can be read.
    pub network_cost: bool,
    /// The Wi-Fi network can be read (macOS needs the location permission).
    pub ssid: bool,
    pub wake: WakeSupport,
    /// Why waking is not possible, in Spanish.
    pub wake_message: Option<String>,
}

/// Why a wake-up could not be scheduled.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WakeError {
    #[error("not permitted: {0}")]
    NotPermitted(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("failed: {0}")]
    Failed(String),
}

/// The power and network of this computer, and its wake-up timer.
#[async_trait]
pub trait PowerConditions: Send + Sync {
    /// `None`: no battery or unknown.
    async fn on_battery(&self) -> Option<bool>;
    async fn network_cost(&self) -> NetworkCost;
    /// The current Wi-Fi network, if any and readable.
    async fn ssid(&self) -> Option<String>;
    /// Wakes the computer at `at` (replaces the previous wake-up of Arka).
    async fn schedule_wake(&self, at: DateTime<Utc>) -> Result<(), WakeError>;
    /// Cancels the wake-up of Arka, if any.
    async fn cancel_wake(&self) -> Result<(), WakeError>;
    fn capabilities(&self) -> PowerCapabilities;

    /// Everything at once.
    async fn state(&self) -> PowerState {
        PowerState {
            on_battery: self.on_battery().await,
            network: self.network_cost().await,
            ssid: self.ssid().await,
        }
    }
}

/// The scheduler asks it before a scheduled copy (`None`: go).
#[async_trait]
pub trait RunGate: Send + Sync {
    async fn check(&self, plan: PlanId) -> Option<UnmetCondition>;
}

/// A scheduled copy that waits for its conditions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferredRun {
    pub plan_id: PlanId,
    /// The fire it stands for.
    pub fire_time: DateTime<Utc>,
    pub reason: UnmetCondition,
    pub since: DateTime<Utc>,
    pub next_check: DateTime<Utc>,
    /// The next fire of the plan: the deferral is dropped then (`None`: no next fire).
    pub until: Option<DateTime<Utc>>,
}

/// The deferred runs, in memory (they are not domain state: a restart forgets them and the
/// next fire decides again). Shared by the scheduler and the queries.
#[derive(Debug, Default)]
pub struct DeferredRuns {
    runs: Mutex<BTreeMap<PlanId, DeferredRun>>,
}

impl DeferredRuns {
    pub const RECHECK_EVERY: Duration = Duration::from_secs(5 * 60);

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<PlanId, DeferredRun>> {
        self.runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn set(&self, run: DeferredRun) {
        self.lock().insert(run.plan_id, run);
    }

    pub fn remove(&self, plan: PlanId) -> Option<DeferredRun> {
        self.lock().remove(&plan)
    }

    #[must_use]
    pub fn get(&self, plan: PlanId) -> Option<DeferredRun> {
        self.lock().get(&plan).cloned()
    }

    #[must_use]
    pub fn list(&self) -> Vec<DeferredRun> {
        self.lock().values().cloned().collect()
    }
}

// --- E-mail (SDD §10.14) ---------------------------------------------------------------------

/// The connection of one send (the password already read from the keychain).
#[derive(Debug, Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub security: EmailSecurity,
    pub user: Option<String>,
    pub password: Option<SecretString>,
    pub from: String,
    /// The name this computer gives in `EHLO`.
    pub helo: String,
}

/// One message. Never contains secrets nor file contents: names, figures and `arka://`
/// links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailMessage {
    pub to: Vec<String>,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
}

/// Why an e-mail was not sent.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EmailError {
    #[error("invalid: {0}")]
    Invalid(String),
    #[error("cannot connect: {0}")]
    Connect(String),
    #[error("tls: {0}")]
    Tls(String),
    #[error("authentication rejected: {0}")]
    Auth(String),
    #[error("the server answered {code}: {message}")]
    Rejected { code: u16, message: String },
    #[error("timed out")]
    Timeout,
}

impl EmailError {
    /// Stable code for the UI.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "email_invalid",
            Self::Connect(_) => "email_connect",
            Self::Tls(_) => "email_tls",
            Self::Auth(_) => "email_auth",
            Self::Rejected { .. } => "email_rejected",
            Self::Timeout => "email_timeout",
        }
    }
}

/// Sends e-mail through the SMTP server of the user.
#[async_trait]
pub trait EmailSender: Send + Sync {
    async fn send(&self, config: &SmtpConfig, message: &EmailMessage) -> Result<(), EmailError>;
}

// --- Read side of the report and the calendar ------------------------------------------------

/// How a run ended (or that it is still running).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpanOutcome {
    Succeeded,
    /// Succeeded with warnings in its version.
    Warning,
    Failed,
    Cancelled,
    Running,
}

/// A run with its times.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSpan {
    pub run_id: RunId,
    pub plan_id: PlanId,
    pub server_id: ServerId,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub outcome: SpanOutcome,
    /// Stored size of the version it produced.
    pub stored_bytes: Option<u64>,
}

/// An open alert, for the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAlert {
    pub kind: AlertKind,
    pub severity: Severity,
    /// Names as the alert keeps them (`planName`, `serverName`…).
    pub subject: String,
    pub count: u32,
    pub first_at: DateTime<Utc>,
}

/// The last measure of a watched path (`rm_space`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceSample {
    /// "Este Mac", a server or a destination.
    pub subject: String,
    pub path: String,
    pub free_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    /// `ok`, `low`, `critical` or `unknown`.
    pub level: String,
    /// Whether it is this computer or a destination (where the copies are stored).
    pub storage: bool,
}

/// The verification passes of a period.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VerificationSummary {
    pub passes: u32,
    /// Versions found corrupt or missing in the period.
    pub damaged: u32,
    /// Versions currently damaged.
    pub damaged_now: u32,
}

/// A restore drill that failed in the period (SDD §10.11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrillFailureLine {
    pub plan_id: PlanId,
    pub plan_name: String,
    pub server_name: String,
    pub version_created_at: DateTime<Utc>,
    pub reason: String,
    pub at: DateTime<Utc>,
}

/// The restore drills of a period.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DrillReportSummary {
    pub passed: u32,
    pub failed: u32,
    pub skipped: u32,
    /// Passed with the reduced check (no index).
    pub reduced: u32,
    pub failures: Vec<DrillFailureLine>,
}

/// What the report and the calendar read.
#[async_trait]
pub trait DailyReader: Send + Sync {
    /// Runs that started or ended in `[from, to)`, oldest first.
    async fn runs_between(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<RunSpan>, RepoError>;
    /// Average duration of the last `last` successful runs of every plan.
    async fn average_durations(&self, last: u32) -> Result<HashMap<PlanId, Duration>, RepoError>;
    /// Bytes stored by the versions that existed at `at` (deleted ones count until deleted).
    async fn stored_bytes_at(&self, at: DateTime<Utc>) -> Result<u64, RepoError>;
    async fn open_alerts(&self) -> Result<Vec<OpenAlert>, RepoError>;
    async fn space(&self) -> Result<Vec<SpaceSample>, RepoError>;
    async fn verification_between(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<VerificationSummary, RepoError>;
    /// The restore drills that ended in `[from, to)` (none where they are not recorded).
    async fn drills_between(
        &self,
        _from: DateTime<Utc>,
        _to: DateTime<Utc>,
    ) -> Result<DrillReportSummary, RepoError> {
        Ok(DrillReportSummary::default())
    }
}

// --- ~/.ssh/config (SDD §14.4) ---------------------------------------------------------------

/// A `ProxyJump` hop resolved against the config: where the bastion is and how it logs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshJumpEntry {
    /// `HostName` of the bastion (or the name written in `ProxyJump`).
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    /// `IdentityFile` of the bastion, as written (`~/.ssh/id_ed25519`).
    pub identity_file: Option<String>,
}

/// A `Host` block without wildcards, with what Arka uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshHostEntry {
    /// The alias after `Host`.
    pub alias: String,
    /// `HostName` (`None`: the alias is the host).
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    /// `IdentityFile` (the first one), as written (`~/.ssh/id_ed25519`).
    pub identity_file: Option<String>,
    /// `ProxyJump` (the first hop): `[user@]host[:port]`.
    pub proxy_jump: Option<String>,
    /// The first `ProxyJump` hop resolved against the config, when there is one.
    pub jump: Option<SshJumpEntry>,
    /// File and line of the block.
    pub file: String,
    pub line: u32,
}

/// A `Host` pattern that was not imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedHost {
    pub pattern: String,
    /// `wildcard`, `negated`, `include_depth`, `include_unreadable`.
    pub reason: String,
}

/// What `~/.ssh/config` says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SshConfigScan {
    pub path: String,
    /// `false`: there is no `~/.ssh/config`.
    pub found: bool,
    pub hosts: Vec<SshHostEntry>,
    pub skipped: Vec<SkippedHost>,
}

/// Reads `~/.ssh/config` (with its `Include`s) and tells whether an SSH agent is reachable.
#[async_trait]
pub trait SshConfigSource: Send + Sync {
    async fn scan(&self) -> Result<SshConfigScan, RepoError>;
    fn agent_available(&self) -> bool;
    /// The user SSH uses when a `Host` has no `User` (the login of this computer).
    fn default_user(&self) -> Option<String>;
}

// --- Open files on Windows (SDD §11.7, RF-59) ------------------------------------------------

/// Where one run reads its local source from while its snapshot lives.
pub trait SnapshotView: Send + Sync {
    /// The path to read `native` (a path of the local file system, as the adapter writes
    /// it) from inside the snapshot, or `None` to read it where it is (another volume).
    fn read_path(&self, native: &str) -> Option<String>;
}

/// Keeps the snapshot of a local volume **of one run** alive; dropping it releases the
/// snapshot. The run hands it to its connector with [`crate::ports::ResolvedAccess::reading_through`]:
/// a snapshot is never shared with another run (one that started later would read files
/// older than its own start) nor found by volume (a preview would read a run's snapshot).
pub struct SnapshotGuard(pub std::sync::Arc<dyn SnapshotView>);

impl std::fmt::Debug for SnapshotGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SnapshotGuard")
    }
}

/// What snapshotting the volume of a local source did.
#[derive(Debug)]
pub enum SnapshotOutcome {
    /// Not needed on this system (macOS, Linux): files are read as they are.
    NotNeeded,
    /// The files are read from the snapshot until the guard is dropped.
    Taken(SnapshotGuard),
    /// It could not be taken (no administrator rights…): files are read as they are and
    /// the locked ones are warnings.
    Unavailable(String),
}

/// A snapshot of the volume of a local file source (VSS on Windows) for the length of a
/// run. The adapter reads the files of `root` from the snapshot while the guard lives.
#[async_trait]
pub trait SourceSnapshots: Send + Sync {
    async fn snapshot(&self, root: &arka_domain::tasks::RemotePath) -> SnapshotOutcome;
}
