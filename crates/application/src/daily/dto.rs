//! Contract of the daily operations (SDD §10.12–§10.14, §14.4, §14.16): the inputs of the
//! scripts and the run conditions of a task, the settings, the report, the calendar and the
//! import of `~/.ssh/config`.

use std::time::Duration;

use arka_domain::DomainError;
use arka_domain::tasks::{
    HookCommand, HookFailurePolicy, HookStage, NetworkCost, PlanHooks, PowerState, RunConditions,
    UnmetCondition,
};

use super::ports::{
    EmailSecurity, PowerCapabilities, ReportFrequency, ReportSchedule, WakeSupport,
};
use crate::dto::IdentityDto;
use crate::error::AppError;
use crate::ops::ports::NotificationPrefs;

macro_rules! ipc_struct {
    ($(#[$meta:meta])* pub struct $name:ident { $($(#[$fmeta:meta])* pub $field:ident : $ty:ty),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        #[cfg_attr(
            feature = "ipc",
            derive(serde::Serialize, serde::Deserialize, specta::Type),
            serde(rename_all = "camelCase")
        )]
        pub struct $name { $($(#[$fmeta])* pub $field: $ty),* }
    };
}

macro_rules! ipc_enum {
    ($(#[$meta:meta])* pub enum $name:ident { $($(#[$vmeta:meta])* $variant:ident),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[cfg_attr(
            feature = "ipc",
            derive(serde::Serialize, serde::Deserialize, specta::Type),
            serde(rename_all = "camelCase")
        )]
        pub enum $name { $($(#[$vmeta])* $variant),* }
    };
}

fn invalid(field: &'static str, reason: impl Into<String>) -> AppError {
    AppError::Validation(DomainError::InvalidValue {
        field,
        reason: reason.into(),
    })
}

// --- Scripts (SDD §10.12) --------------------------------------------------------------------

ipc_enum!(
    /// What happens when a script fails.
    pub enum HookFailureDto {
        AbortRun,
        WarnAndContinue,
    }
);

impl From<HookFailurePolicy> for HookFailureDto {
    fn from(p: HookFailurePolicy) -> Self {
        match p {
            HookFailurePolicy::AbortRun => Self::AbortRun,
            HookFailurePolicy::WarnAndContinue => Self::WarnAndContinue,
        }
    }
}

impl From<HookFailureDto> for HookFailurePolicy {
    fn from(p: HookFailureDto) -> Self {
        match p {
            HookFailureDto::AbortRun => Self::AbortRun,
            HookFailureDto::WarnAndContinue => Self::WarnAndContinue,
        }
    }
}

ipc_struct!(
    /// A script: a program and its arguments, apart (never a command line).
    pub struct HookInput {
        pub program: String,
        #[cfg_attr(feature = "ipc", serde(default))]
        pub args: Vec<String>,
        /// 1..=600 (60 by default).
        #[cfg_attr(feature = "ipc", serde(default))]
        pub timeout_secs: Option<u64>,
        pub on_failure: HookFailureDto,
    }
);

impl HookInput {
    pub fn parse(&self, stage: HookStage) -> Result<HookCommand, AppError> {
        Ok(HookCommand::new(
            stage,
            self.program.clone(),
            self.args.clone(),
            self.timeout_secs
                .map_or(HookCommand::DEFAULT_TIMEOUT, Duration::from_secs),
            self.on_failure.into(),
        )?)
    }
}

impl From<&HookCommand> for HookInput {
    fn from(h: &HookCommand) -> Self {
        Self {
            program: h.program().to_owned(),
            args: h.args().to_vec(),
            timeout_secs: Some(h.timeout().as_secs()),
            on_failure: h.on_failure().into(),
        }
    }
}

ipc_struct!(
    /// The scripts before and after the copy of a task.
    pub struct HooksInput {
        #[cfg_attr(feature = "ipc", serde(default))]
        pub before: Option<HookInput>,
        #[cfg_attr(feature = "ipc", serde(default))]
        pub after: Option<HookInput>,
    }
);

impl HooksInput {
    pub fn parse(&self) -> Result<PlanHooks, AppError> {
        Ok(PlanHooks {
            before: self
                .before
                .as_ref()
                .map(|h| h.parse(HookStage::Before))
                .transpose()?,
            after: self
                .after
                .as_ref()
                .map(|h| h.parse(HookStage::After))
                .transpose()?,
        })
    }
}

impl From<&PlanHooks> for HooksInput {
    fn from(h: &PlanHooks) -> Self {
        Self {
            before: h.before.as_ref().map(Into::into),
            after: h.after.as_ref().map(Into::into),
        }
    }
}

ipc_enum!(
    /// Which script `TestHook` runs.
    pub enum HookStageDto {
        Before,
        After,
    }
);

impl From<HookStageDto> for HookStage {
    fn from(s: HookStageDto) -> Self {
        match s {
            HookStageDto::Before => Self::Before,
            HookStageDto::After => Self::After,
        }
    }
}

ipc_struct!(
    /// What "Probar" did.
    pub struct HookTestDto {
        /// Exit code 0, in time.
        pub ok: bool,
        pub exit_code: Option<i32>,
        /// stdout and stderr, at most 64 KB.
        pub output: String,
        pub truncated: bool,
        pub timed_out: bool,
        pub duration_ms: u64,
        /// Why it could not run.
        pub error: Option<String>,
    }
);

// --- Run conditions (SDD §10.13) -------------------------------------------------------------

ipc_struct!(
    /// Run conditions (also the per-task override).
    pub struct RunConditionsInput {
        pub ac_power_only: bool,
        pub avoid_metered: bool,
        #[cfg_attr(feature = "ipc", serde(default))]
        pub ssids: Vec<String>,
    }
);

impl RunConditionsInput {
    pub fn parse(&self) -> Result<RunConditions, AppError> {
        Ok(RunConditions::new(
            self.ac_power_only,
            self.avoid_metered,
            self.ssids.iter().map(|s| s.trim().to_owned()).collect(),
        )?)
    }
}

impl From<&RunConditions> for RunConditionsInput {
    fn from(c: &RunConditions) -> Self {
        Self {
            ac_power_only: c.ac_power_only(),
            avoid_metered: c.avoid_metered(),
            ssids: c.ssids().to_vec(),
        }
    }
}

ipc_enum!(
    /// A condition that is not met ("Esperando corriente", "Esperando otra red").
    pub enum UnmetConditionDto {
        OnBattery,
        MeteredNetwork,
        OtherNetwork,
    }
);

impl From<UnmetCondition> for UnmetConditionDto {
    fn from(u: UnmetCondition) -> Self {
        match u {
            UnmetCondition::OnBattery => Self::OnBattery,
            UnmetCondition::MeteredNetwork => Self::MeteredNetwork,
            UnmetCondition::OtherNetwork => Self::OtherNetwork,
        }
    }
}

ipc_enum!(
    pub enum NetworkCostDto {
        Unknown,
        Unmetered,
        Metered,
    }
);

impl From<NetworkCost> for NetworkCostDto {
    fn from(n: NetworkCost) -> Self {
        match n {
            NetworkCost::Unknown => Self::Unknown,
            NetworkCost::Unmetered => Self::Unmetered,
            NetworkCost::Metered => Self::Metered,
        }
    }
}

ipc_struct!(
    /// The power and network of this computer now.
    pub struct PowerStateDto {
        /// Absent: no battery or unknown.
        pub on_battery: Option<bool>,
        pub network: NetworkCostDto,
        pub ssid: Option<String>,
    }
);

impl From<&PowerState> for PowerStateDto {
    fn from(s: &PowerState) -> Self {
        Self {
            on_battery: s.on_battery,
            network: s.network.into(),
            ssid: s.ssid.clone(),
        }
    }
}

ipc_enum!(
    pub enum WakeSupportDto {
        Unknown,
        Supported,
        NeedsPermission,
        Unsupported,
    }
);

impl From<WakeSupport> for WakeSupportDto {
    fn from(w: WakeSupport) -> Self {
        match w {
            WakeSupport::Unknown => Self::Unknown,
            WakeSupport::Supported => Self::Supported,
            WakeSupport::NeedsPermission => Self::NeedsPermission,
            WakeSupport::Unsupported => Self::Unsupported,
        }
    }
}

ipc_struct!(
    /// What this system lets Arka read and do (Ajustes says what it cannot).
    pub struct PowerCapabilitiesDto {
        pub battery: bool,
        pub network_cost: bool,
        pub ssid: bool,
        pub wake: WakeSupportDto,
        pub wake_message: Option<String>,
    }
);

impl From<&PowerCapabilities> for PowerCapabilitiesDto {
    fn from(c: &PowerCapabilities) -> Self {
        Self {
            battery: c.battery,
            network_cost: c.network_cost,
            ssid: c.ssid,
            wake: c.wake.into(),
            wake_message: c.wake_message.clone(),
        }
    }
}

ipc_struct!(
    /// `CheckRunConditions`: may a task copy now? ("Copiar ahora" asks when not.)
    pub struct RunConditionsCheckDto {
        pub met: bool,
        pub unmet: Option<UnmetConditionDto>,
        /// The conditions that apply.
        pub conditions: RunConditionsInput,
        /// The task has its own (not the general ones).
        pub own: bool,
        pub power: PowerStateDto,
    }
);

ipc_struct!(
    /// A scheduled copy waiting for its conditions.
    pub struct DeferredRunDto {
        pub plan_id: String,
        pub fire_time: String,
        pub reason: UnmetConditionDto,
        pub since: String,
        pub next_check_at: String,
        /// The next fire: the wait ends then.
        pub until: Option<String>,
    }
);

// --- Settings --------------------------------------------------------------------------------

ipc_enum!(
    pub enum ReportFrequencyDto {
        Daily,
        Weekly,
        Monthly,
    }
);

impl From<ReportFrequency> for ReportFrequencyDto {
    fn from(f: ReportFrequency) -> Self {
        match f {
            ReportFrequency::Daily => Self::Daily,
            ReportFrequency::Weekly => Self::Weekly,
            ReportFrequency::Monthly => Self::Monthly,
        }
    }
}

impl From<ReportFrequencyDto> for ReportFrequency {
    fn from(f: ReportFrequencyDto) -> Self {
        match f {
            ReportFrequencyDto::Daily => Self::Daily,
            ReportFrequencyDto::Weekly => Self::Weekly,
            ReportFrequencyDto::Monthly => Self::Monthly,
        }
    }
}

ipc_struct!(
    /// When the report goes out and where.
    pub struct ReportScheduleDto {
        pub enabled: bool,
        pub frequency: ReportFrequencyDto,
        /// 1 = Monday … 7 = Sunday.
        pub weekday: u8,
        /// 1..=28.
        pub day_of_month: u8,
        pub hour: u8,
        pub minute: u8,
        pub notify: bool,
        pub email: bool,
        pub webhook: bool,
    }
);

impl From<&ReportSchedule> for ReportScheduleDto {
    fn from(r: &ReportSchedule) -> Self {
        Self {
            enabled: r.enabled,
            frequency: r.frequency.into(),
            weekday: r.weekday,
            day_of_month: r.day_of_month,
            hour: r.hour,
            minute: r.minute,
            notify: r.notify,
            email: r.email,
            webhook: r.webhook,
        }
    }
}

impl ReportScheduleDto {
    pub fn parse(&self) -> Result<ReportSchedule, AppError> {
        if !(1..=7).contains(&self.weekday) {
            return Err(invalid("report_weekday", "1 (Monday) to 7 (Sunday)"));
        }
        if !(1..=28).contains(&self.day_of_month) {
            return Err(invalid("report_day", "1 to 28"));
        }
        if self.hour > 23 || self.minute > 59 {
            return Err(invalid("report_time", "a time of the day"));
        }
        Ok(ReportSchedule {
            enabled: self.enabled,
            frequency: self.frequency.into(),
            weekday: self.weekday,
            day_of_month: self.day_of_month,
            hour: self.hour,
            minute: self.minute,
            notify: self.notify,
            email: self.email,
            webhook: self.webhook,
        })
    }
}

ipc_enum!(
    pub enum EmailSecurityDto {
        Starttls,
        Tls,
        None,
    }
);

impl From<EmailSecurity> for EmailSecurityDto {
    fn from(s: EmailSecurity) -> Self {
        match s {
            EmailSecurity::StartTls => Self::Starttls,
            EmailSecurity::Tls => Self::Tls,
            EmailSecurity::None => Self::None,
        }
    }
}

impl From<EmailSecurityDto> for EmailSecurity {
    fn from(s: EmailSecurityDto) -> Self {
        match s {
            EmailSecurityDto::Starttls => Self::StartTls,
            EmailSecurityDto::Tls => Self::Tls,
            EmailSecurityDto::None => Self::None,
        }
    }
}

ipc_struct!(
    /// The SMTP server (without its password, which goes to the keychain apart).
    pub struct EmailServerInput {
        pub host: String,
        pub port: u16,
        pub security: EmailSecurityDto,
        pub user: Option<String>,
        pub from: String,
        pub to: Vec<String>,
    }
);

/// `local@domain` with no spaces nor line breaks (header injection).
#[must_use]
pub fn valid_address(raw: &str) -> bool {
    let Some((local, domain)) = raw.rsplit_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && raw.len() <= 254
        && !raw
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | ',' | ';'))
}

/// A host name without spaces.
fn valid_host(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 253
        && raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']'))
}

impl EmailServerInput {
    /// Validated, with no recipients repeated.
    pub fn validate(&self) -> Result<(), AppError> {
        if !valid_host(self.host.trim()) {
            return Err(invalid("email_host", "a host name or address"));
        }
        if self.port == 0 {
            return Err(invalid("email_port", "1..=65535"));
        }
        if !valid_address(self.from.trim()) {
            return Err(invalid("email_from", "an e-mail address"));
        }
        if self.to.is_empty() || self.to.len() > 20 {
            return Err(invalid("email_to", "1 to 20 addresses"));
        }
        if let Some(bad) = self.to.iter().find(|a| !valid_address(a.trim())) {
            return Err(invalid(
                "email_to",
                format!("'{bad}' is not an e-mail address"),
            ));
        }
        if self
            .user
            .as_ref()
            .is_some_and(|u| u.chars().any(char::is_control))
        {
            return Err(invalid("email_user", "no control characters"));
        }
        Ok(())
    }
}

ipc_struct!(
    /// The SMTP server as stored.
    pub struct EmailServerDto {
        pub host: String,
        pub port: u16,
        pub security: EmailSecurityDto,
        pub user: Option<String>,
        pub from: String,
        pub to: Vec<String>,
        /// A password is in the keychain.
        pub password_set: bool,
    }
);

ipc_struct!(
    /// Which alerts go by e-mail.
    #[allow(clippy::struct_excessive_bools)]
    pub struct EmailAlertPrefsDto {
        pub run_failed: bool,
        pub restore_failed: bool,
        pub low_space: bool,
        pub host_key_changed: bool,
        pub verification_failed: bool,
        pub run_succeeded: bool,
    }
);

impl From<&NotificationPrefs> for EmailAlertPrefsDto {
    fn from(p: &NotificationPrefs) -> Self {
        Self {
            run_failed: p.run_failed,
            restore_failed: p.restore_failed,
            low_space: p.low_space,
            host_key_changed: p.host_key_changed,
            verification_failed: p.verification_failed,
            run_succeeded: p.run_succeeded,
        }
    }
}

impl From<&EmailAlertPrefsDto> for NotificationPrefs {
    fn from(p: &EmailAlertPrefsDto) -> Self {
        Self {
            run_failed: p.run_failed,
            restore_failed: p.restore_failed,
            low_space: p.low_space,
            host_key_changed: p.host_key_changed,
            verification_failed: p.verification_failed,
            run_succeeded: p.run_succeeded,
        }
    }
}

ipc_struct!(
    /// `GetDailySettings`: Ajustes → Condiciones, Informe y Email.
    pub struct DailySettingsDto {
        pub conditions: RunConditionsInput,
        pub wake_for_copies: bool,
        pub report: ReportScheduleDto,
        pub email: Option<EmailServerDto>,
        pub email_alerts: EmailAlertPrefsDto,
        pub capabilities: PowerCapabilitiesDto,
        pub power: PowerStateDto,
        /// When the next report goes out.
        pub next_report_at: Option<String>,
        pub last_report_at: Option<String>,
    }
);

// --- Report (SDD §10.14) ---------------------------------------------------------------------

ipc_struct!(
    pub struct ReportRunsDto {
        pub succeeded: u32,
        pub warnings: u32,
        pub failed: u32,
        pub cancelled: u32,
        pub stored_bytes: u64,
    }
);

ipc_struct!(
    pub struct ReportFailureDto {
        pub plan_id: String,
        pub plan_name: String,
        pub server_name: String,
        pub failures: u32,
        pub last_at: String,
    }
);

ipc_struct!(
    pub struct ReportStaleDto {
        pub plan_id: String,
        pub plan_name: String,
        pub server_name: String,
        pub last_success_at: Option<String>,
        pub every_secs: u64,
    }
);

ipc_struct!(
    pub struct ReportStorageDto {
        pub name: String,
        pub used_bytes: u64,
        pub growth_bytes: i64,
        pub free_bytes: Option<u64>,
        pub total_bytes: Option<u64>,
        pub level: String,
    }
);

ipc_struct!(
    pub struct ReportSpaceDto {
        pub subject: String,
        pub path: String,
        pub free_bytes: Option<u64>,
        pub total_bytes: Option<u64>,
        pub level: String,
    }
);

ipc_struct!(
    pub struct ReportAlertDto {
        pub title: String,
        /// `info`, `warning`, `critical`.
        pub severity: String,
        pub count: u32,
    }
);

ipc_struct!(
    pub struct ReportVerificationDto {
        pub passes: u32,
        pub damaged: u32,
        pub damaged_now: u32,
    }
);

ipc_struct!(
    /// A restore drill that failed in the period.
    pub struct ReportDrillFailureDto {
        pub plan_id: String,
        pub plan_name: String,
        pub server_name: String,
        pub version_created_at: String,
        pub reason: String,
        pub at: String,
    }
);

ipc_struct!(
    /// The restore drills of the period (SDD §10.11).
    pub struct ReportDrillsDto {
        pub passed: u32,
        pub failed: u32,
        pub skipped: u32,
        pub reduced: u32,
        pub failures: Vec<ReportDrillFailureDto>,
    }
);

ipc_struct!(
    /// `GetWeeklyReport`.
    pub struct WeeklyReportDto {
        pub from: String,
        pub to: String,
        pub host: String,
        pub plans: u32,
        pub all_good: bool,
        pub runs: ReportRunsDto,
        pub failures: Vec<ReportFailureDto>,
        pub stale: Vec<ReportStaleDto>,
        pub storage: Vec<ReportStorageDto>,
        pub low_space: Vec<ReportSpaceDto>,
        pub alerts: Vec<ReportAlertDto>,
        pub verification: ReportVerificationDto,
        pub drills: ReportDrillsDto,
    }
);

ipc_struct!(
    /// `ExportReportHtml`: a self-contained page.
    pub struct ReportHtmlDto {
        pub html: String,
        pub file_name: String,
    }
);

// --- Calendar (SDD §14.16) -------------------------------------------------------------------

ipc_enum!(
    /// How a block of the calendar is drawn.
    pub enum CalendarBlockKindDto {
        /// A future scheduled copy (its width is the average duration).
        Scheduled,
        Running,
        Succeeded,
        Warning,
        Failed,
        Cancelled,
    }
);

ipc_struct!(
    pub struct CalendarBlockDto {
        pub plan_id: String,
        pub start: String,
        pub end: String,
        pub kind: CalendarBlockKindDto,
        pub run_id: Option<String>,
    }
);

ipc_enum!(
    /// Which lane a task goes to.
    pub enum CalendarLaneDto {
        Scheduled,
        /// "Al conectarlo": copies that start when a source is plugged in.
        OnConnect,
        Manual,
    }
);

ipc_enum!(
    /// What dragging a block does.
    pub enum RetimeSupportDto {
        /// The time (and day) of a simple cron changes.
        Drag,
        /// The editor opens.
        Editor,
        /// Manual tasks have no time.
        None,
    }
);

ipc_struct!(
    /// A task of the calendar.
    pub struct CalendarPlanDto {
        pub plan_id: String,
        pub plan_name: String,
        pub server_id: String,
        pub server_name: String,
        pub group_id: Option<String>,
        pub group_name: Option<String>,
        pub identity: IdentityDto,
        pub enabled: bool,
        pub lane: CalendarLaneDto,
        /// "Cada día a las 03:15".
        pub schedule_label: String,
        pub cron: Option<String>,
        pub retime: RetimeSupportDto,
        pub average_secs: u64,
        /// No correct copy yet: the duration is an estimate.
        pub estimated: bool,
    }
);

ipc_struct!(
    pub struct CalendarOverlapDto {
        /// `server`, `concurrency`, `destination`.
        pub kind: String,
        pub start: String,
        pub end: String,
        pub plan_ids: Vec<String>,
        pub server_id: Option<String>,
        pub destination: Option<String>,
        pub limit: u32,
    }
);

ipc_struct!(
    pub struct CalendarBandDto {
        /// `pause` or `verification`.
        pub kind: String,
        pub start: String,
        pub end: String,
    }
);

ipc_struct!(
    /// `GetCalendar`.
    pub struct CalendarDto {
        pub from: String,
        pub to: String,
        pub now: String,
        pub plans: Vec<CalendarPlanDto>,
        pub blocks: Vec<CalendarBlockDto>,
        pub overlaps: Vec<CalendarOverlapDto>,
        pub bands: Vec<CalendarBandDto>,
        pub max_concurrent_runs: u32,
    }
);

ipc_struct!(
    /// `PreviewRetime`: what dragging a block to `start` would do.
    pub struct RetimePreviewDto {
        pub supported: bool,
        /// The new cron expression.
        pub cron: Option<String>,
        pub schedule_label: Option<String>,
        /// The next 5 fires with it.
        pub next: Vec<String>,
        /// Why not (`interval`, `cron`, `manual`).
        pub reason: Option<String>,
    }
);

// --- ~/.ssh/config (SDD §14.4) ---------------------------------------------------------------

ipc_enum!(
    pub enum SshHostStatusDto {
        New,
        /// A server with this name already exists.
        ExistsByName,
        /// A server with this host already exists.
        ExistsByHost,
    }
);

ipc_struct!(
    /// The certified `ProxyJump` of an imported host, resolved against the config.
    pub struct SshJumpPreviewDto {
        pub host: String,
        pub port: u16,
        pub user: Option<String>,
        pub identity_file: Option<String>,
    }
);

ipc_struct!(
    /// A `Host` of `~/.ssh/config` and what Arka would create.
    pub struct SshHostPreviewDto {
        pub alias: String,
        /// The host Arka connects to (`HostName`, or the alias).
        pub host: String,
        pub user: Option<String>,
        pub port: u16,
        pub identity_file: Option<String>,
        pub proxy_jump: Option<String>,
        /// The bastion, when `ProxyJump` resolves to one (the imported SFTP access jumps
        /// through it).
        pub jump: Option<SshJumpPreviewDto>,
        pub status: SshHostStatusDto,
        pub existing_server_id: Option<String>,
        /// A free server name.
        pub suggested_name: String,
        /// `noUser`, `proxyJumpUnresolved`, `keyMissing`, `invalid`.
        pub warnings: Vec<String>,
        /// Can be imported (has a user and a valid host).
        pub importable: bool,
        pub file: String,
        pub line: u32,
    }
);

ipc_struct!(
    pub struct SshSkippedDto {
        pub pattern: String,
        pub reason: String,
    }
);

ipc_struct!(
    /// `PreviewSshImport`.
    pub struct SshImportPreviewDto {
        pub path: String,
        pub found: bool,
        pub hosts: Vec<SshHostPreviewDto>,
        pub skipped: Vec<SshSkippedDto>,
        /// An SSH agent is reachable: keys with a passphrase need nothing else.
        pub agent_available: bool,
    }
);

ipc_struct!(
    /// One host to import.
    pub struct SshImportItem {
        pub alias: String,
        /// The name of the new server.
        pub name: String,
        #[cfg_attr(feature = "ipc", serde(default))]
        pub group_id: Option<String>,
    }
);

ipc_struct!(
    pub struct SshImportCreatedDto {
        pub alias: String,
        pub server_id: String,
        pub name: String,
    }
);

ipc_struct!(
    /// `ImportSshHosts`.
    pub struct SshImportResultDto {
        pub created: Vec<SshImportCreatedDto>,
        pub skipped: Vec<SshSkippedDto>,
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert!(valid_address("ana@example.com"));
        assert!(!valid_address("ana@example"));
        assert!(!valid_address("ana@example.com\r\nBcc: x@y.z"));
        assert!(!valid_address("Ana <ana@example.com>"));
        assert!(!valid_address("@example.com"));
    }

    #[test]
    fn server_input_validation() {
        let ok = EmailServerInput {
            host: "smtp.example.com".into(),
            port: 587,
            security: EmailSecurityDto::Starttls,
            user: Some("ana".into()),
            from: "arka@example.com".into(),
            to: vec!["ana@example.com".into()],
        };
        assert!(ok.validate().is_ok());
        let mut bad = ok.clone();
        bad.to = vec![];
        assert!(bad.validate().is_err());
        let mut bad = ok.clone();
        bad.host = "smtp example".into();
        assert!(bad.validate().is_err());
        let mut bad = ok;
        bad.to = vec!["nope".into()];
        assert!(bad.validate().is_err());
    }

    #[test]
    fn hooks_round_trip() {
        let input = HooksInput {
            before: Some(HookInput {
                program: "/usr/local/bin/maintenance".into(),
                args: vec!["on".into(), "{plan}".into()],
                timeout_secs: Some(30),
                on_failure: HookFailureDto::AbortRun,
            }),
            after: None,
        };
        let hooks = input.parse().unwrap();
        assert_eq!(HooksInput::from(&hooks), input);
        let secret = HooksInput {
            before: Some(HookInput {
                program: "mysql".into(),
                args: vec!["-pS3cret!".into()],
                timeout_secs: None,
                on_failure: HookFailureDto::WarnAndContinue,
            }),
            after: None,
        };
        assert!(secret.parse().is_err());
        let schedule = ReportScheduleDto::from(&ReportSchedule::default());
        assert_eq!(schedule.parse().unwrap(), ReportSchedule::default());
    }
}
