//! Contract of the operations context (SDD §9.5, §15): settings of notifications and
//! verification, results of the verification, of `RebuildCatalog` and of the configuration
//! export / import, and the payload of `app://notification`.

use std::collections::BTreeMap;

use super::ports::{
    NotificationKind, NotificationLevel, NotificationPrefs, NotificationTarget,
    VerificationProgress, VerificationSchedule,
};
use crate::dto::{AccessKindDto, VersionStatusDto, timestamp};

macro_rules! ipc_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[cfg_attr(
            feature = "ipc",
            derive(serde::Serialize, serde::Deserialize, specta::Type),
            serde(rename_all = "camelCase")
        )]
        pub enum $name { $($variant),+ }
    };
}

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

// --- Settings -------------------------------------------------------------------------------

ipc_struct!(
    /// Ajustes → Notificaciones. `webhook` is the stored URL without its secrets.
    #[allow(clippy::struct_excessive_bools)]
    pub struct NotificationSettingsDto {
        pub run_failed: bool,
        pub restore_failed: bool,
        pub low_space: bool,
        pub host_key_changed: bool,
        pub verification_failed: bool,
        pub run_succeeded: bool,
        pub webhook: Option<String>,
    }
);

impl NotificationSettingsDto {
    #[must_use]
    pub fn new(prefs: NotificationPrefs, webhook: Option<String>) -> Self {
        Self {
            run_failed: prefs.run_failed,
            restore_failed: prefs.restore_failed,
            low_space: prefs.low_space,
            host_key_changed: prefs.host_key_changed,
            verification_failed: prefs.verification_failed,
            run_succeeded: prefs.run_succeeded,
            webhook,
        }
    }
}

ipc_struct!(
    /// `GetVerificationStatus`: the schedule and the pass in flight.
    pub struct VerificationStatusDto {
        pub enabled: bool,
        pub every_days: u16,
        pub window_start_hour: u8,
        pub window_end_hour: u8,
        pub last_pass_at: Option<String>,
        pub next_pass_at: Option<String>,
        pub running: bool,
        pub checked: u32,
        pub total: u32,
    }
);

impl VerificationStatusDto {
    #[must_use]
    pub fn new(schedule: VerificationSchedule, progress: VerificationProgress) -> Self {
        Self {
            enabled: schedule.enabled,
            every_days: schedule.every_days,
            window_start_hour: schedule.window_start_hour,
            window_end_hour: schedule.window_end_hour,
            last_pass_at: progress.last_pass_at.map(timestamp),
            next_pass_at: progress
                .next_pass_at
                .filter(|_| schedule.enabled)
                .map(timestamp),
            running: progress.running,
            checked: progress.checked,
            total: progress.total,
        }
    }
}

ipc_struct!(
    /// `UpdateSettings.notifications`: every switch (full replacement).
    #[allow(clippy::struct_excessive_bools)]
    pub struct NotificationPrefsInput {
        pub run_failed: bool,
        pub restore_failed: bool,
        pub low_space: bool,
        pub host_key_changed: bool,
        pub verification_failed: bool,
        pub run_succeeded: bool,
    }
);

impl From<NotificationPrefsInput> for NotificationPrefs {
    fn from(p: NotificationPrefsInput) -> Self {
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
    /// When the periodic verification runs (`SettingsDto.verification` and
    /// `UpdateSettings.verification`).
    pub struct VerificationScheduleDto {
        pub enabled: bool,
        pub every_days: u16,
        pub window_start_hour: u8,
        pub window_end_hour: u8,
    }
);

impl From<VerificationSchedule> for VerificationScheduleDto {
    fn from(s: VerificationSchedule) -> Self {
        Self {
            enabled: s.enabled,
            every_days: s.every_days,
            window_start_hour: s.window_start_hour,
            window_end_hour: s.window_end_hour,
        }
    }
}

impl From<VerificationScheduleDto> for VerificationSchedule {
    fn from(s: VerificationScheduleDto) -> Self {
        Self {
            enabled: s.enabled,
            every_days: s.every_days,
            window_start_hour: s.window_start_hour,
            window_end_hour: s.window_end_hour,
        }
    }
}

// --- Webhook --------------------------------------------------------------------------------

ipc_struct!(
    /// Result of "Probar" (`TestWebhook`).
    pub struct WebhookTestDto {
        pub ok: bool,
        pub status: Option<u16>,
        pub error: Option<String>,
    }
);

// --- Verification ---------------------------------------------------------------------------

ipc_enum!(
    /// The sidecar index after a verification.
    IndexIntegrityDto {
        Absent,
        Ok,
        Repaired,
        Unrepairable
    }
);

ipc_struct!(
    /// Result of `VerifyVersion`.
    pub struct VersionIntegrityDto {
        pub version_id: String,
        pub status: VersionStatusDto,
        pub index: IndexIntegrityDto,
        pub checked_at: String,
    }
);

// --- RebuildCatalog -------------------------------------------------------------------------

ipc_enum!(
    /// Where the facts of an entry come from.
    RebuildSourceDto {
        Index,
        Manifest,
        Catalog
    }
);

ipc_struct!(
    /// A version of the preview of `RebuildCatalog`.
    pub struct RebuildEntryDto {
        pub file: String,
        pub plan_name: Option<String>,
        pub server_name: Option<String>,
        pub created_at: Option<String>,
        pub stored_bytes: u64,
        pub source: RebuildSourceDto,
    }
);

ipc_struct!(
    /// A file that could not be read.
    pub struct UnreadableFileDto {
        pub file: String,
        pub reason: String,
        /// An encrypted copy of a locked destination: unlock it and rebuild again.
        pub locked: bool,
    }
);

ipc_struct!(
    /// What `RebuildCatalog` would do (`PreviewRebuildCatalog`).
    pub struct RebuildPreviewDto {
        /// Version files found in the repository.
        pub scanned: u32,
        /// Already in the registry and present: nothing to do.
        pub unchanged: u32,
        /// Found in the repository, missing in the registry: they are added.
        pub to_add: Vec<RebuildEntryDto>,
        /// In the registry, missing in the repository: marked `Missing`.
        pub to_mark_missing: Vec<RebuildEntryDto>,
        /// Marked `Missing` in the registry but back in the repository: `Available` again.
        pub to_recover: Vec<RebuildEntryDto>,
        /// Found, but no task of this Arka matches them (import the configuration first).
        pub unassigned: Vec<RebuildEntryDto>,
        pub unreadable: Vec<UnreadableFileDto>,
    }
);

ipc_struct!(
    /// What `RebuildCatalog` did.
    pub struct RebuildResultDto {
        pub added: u32,
        pub marked_missing: u32,
        pub recovered: u32,
    }
);

// --- Configuration (SDD §9.5) ---------------------------------------------------------------

ipc_struct!(
    /// What to export. A task brings its server and its destinations, a server its group.
    pub struct ConfigSelectionInput {
        pub all: bool,
        #[cfg_attr(feature = "ipc", serde(default))]
        pub group_ids: Vec<String>,
        #[cfg_attr(feature = "ipc", serde(default))]
        pub server_ids: Vec<String>,
        #[cfg_attr(feature = "ipc", serde(default))]
        pub plan_ids: Vec<String>,
        /// Destinations no chosen task uses (SDD §6.11).
        #[cfg_attr(feature = "ipc", serde(default))]
        pub destination_ids: Vec<String>,
        #[cfg_attr(feature = "ipc", serde(default))]
        pub settings: bool,
    }
);

impl ConfigSelectionInput {
    /// Everything, settings included.
    #[must_use]
    pub const fn everything() -> Self {
        Self {
            all: true,
            group_ids: Vec::new(),
            server_ids: Vec::new(),
            plan_ids: Vec::new(),
            destination_ids: Vec::new(),
            settings: true,
        }
    }
}

ipc_struct!(
    /// What an export contains.
    pub struct ConfigCountsDto {
        pub groups: u32,
        pub servers: u32,
        pub tasks: u32,
        pub destinations: u32,
        pub images: u32,
        pub secrets: u32,
        pub settings: bool,
    }
);

ipc_struct!(
    /// `ExportConfig`: the XML and a suggested file name.
    pub struct ExportedConfigDto {
        pub xml: String,
        pub file_name: String,
        pub counts: ConfigCountsDto,
    }
);

ipc_enum!(
    /// `'group' | 'server' | 'destination' | 'task' | 'settings'`.
    ImportItemKindDto {
        Group,
        Server,
        Destination,
        Task,
        Settings
    }
);

ipc_enum!(
    /// `'new' | 'conflict' | 'invalid'`.
    ImportStatusDto {
        New,
        Conflict,
        Invalid
    }
);

ipc_enum!(
    /// What to do with an item that already exists.
    ImportActionDto {
        Skip,
        Replace,
        Copy
    }
);

ipc_struct!(
    /// One element of the file in the preview.
    pub struct ImportItemDto {
        /// `group:<id>`, `server:<id>`, `task:<id>` (ids of the file) or `settings`.
        pub key: String,
        pub kind: ImportItemKindDto,
        pub name: String,
        /// The server of a task, the group of a server.
        pub parent: Option<String>,
        pub status: ImportStatusDto,
        /// The name of the existing item it collides with.
        pub existing: Option<String>,
        /// Why it is invalid.
        pub reason: Option<String>,
        /// Secrets the item carries (servers).
        pub secrets: u32,
    }
);

ipc_struct!(
    pub struct ImportCountsDto {
        pub new: u32,
        pub conflicts: u32,
        pub invalid: u32,
    }
);

ipc_struct!(
    /// `PreviewImport`: what the file contains and what would happen.
    pub struct ImportPreviewDto {
        pub format_version: u32,
        pub exported_at: Option<String>,
        pub app_version: Option<String>,
        /// The file carries encrypted secrets.
        pub encrypted: bool,
        /// Encrypted, and no password was given yet.
        pub needs_password: bool,
        pub items: Vec<ImportItemDto>,
        pub counts: ImportCountsDto,
    }
);

ipc_struct!(
    /// The decision for one item (`key` of [`ImportItemDto`]).
    pub struct ImportDecisionInput {
        pub key: String,
        pub action: ImportActionDto,
    }
);

ipc_struct!(
    pub struct ImportTallyDto {
        pub created: u32,
        pub replaced: u32,
        pub copied: u32,
        pub skipped: u32,
    }
);

impl ImportTallyDto {
    #[must_use]
    pub const fn zero() -> Self {
        Self {
            created: 0,
            replaced: 0,
            copied: 0,
            skipped: 0,
        }
    }
}

ipc_struct!(
    /// An imported access whose password did not travel in the file.
    pub struct MissingSecretDto {
        pub server: String,
        pub access: AccessKindDto,
    }
);

ipc_struct!(
    /// What `ImportConfig` did.
    pub struct ImportResultDto {
        pub groups: ImportTallyDto,
        pub servers: ImportTallyDto,
        pub destinations: ImportTallyDto,
        pub tasks: ImportTallyDto,
        pub settings: bool,
        pub images: u32,
        /// Imported tasks start paused.
        pub paused_tasks: u32,
        pub missing_secrets: Vec<MissingSecretDto>,
        /// Imported destinations whose password or key did not travel in the file.
        pub missing_destination_secrets: Vec<String>,
    }
);

// --- Notifications --------------------------------------------------------------------------

ipc_enum!(
    /// The kinds of notification.
    NotificationKindDto {
        RunFailed,
        RestoreFailed,
        LowSpace,
        HostKeyChanged,
        VerificationFailed,
        RunSucceeded,
        Report,
    }
);

impl From<NotificationKind> for NotificationKindDto {
    fn from(k: NotificationKind) -> Self {
        match k {
            NotificationKind::RunFailed => Self::RunFailed,
            NotificationKind::RestoreFailed => Self::RestoreFailed,
            NotificationKind::LowSpace => Self::LowSpace,
            NotificationKind::HostKeyChanged => Self::HostKeyChanged,
            NotificationKind::VerificationFailed => Self::VerificationFailed,
            NotificationKind::RunSucceeded => Self::RunSucceeded,
            NotificationKind::Report => Self::Report,
        }
    }
}

ipc_enum!(
    /// `'info' | 'warn' | 'error'`.
    NotificationLevelDto { Info, Warn, Error }
);

impl From<NotificationLevel> for NotificationLevelDto {
    fn from(l: NotificationLevel) -> Self {
        match l {
            NotificationLevel::Info => Self::Info,
            NotificationLevel::Warn => Self::Warn,
            NotificationLevel::Error => Self::Error,
        }
    }
}

/// Where a click on a notification takes the user.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(
        tag = "kind",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )
)]
pub enum NotificationTargetDto {
    Alert {
        alert_id: String,
    },
    Run {
        run_id: String,
    },
    Restore {
        restore_id: String,
    },
    Version {
        version_id: String,
    },
    Server {
        server_id: String,
    },
    Settings,
    /// Ajustes → Actualizaciones (the quick panel and the tray menu, SDD §16.3).
    Updates,
    /// The notification centre ("Ver todas" in the quick panel of the menu bar).
    Alerts,
    /// «Ya puedes expulsarlo»: the plan whose source volume can be ejected.
    EjectSource {
        plan_id: String,
    },
}

impl From<NotificationTarget> for NotificationTargetDto {
    fn from(t: NotificationTarget) -> Self {
        match t {
            NotificationTarget::Alert(id) => Self::Alert {
                alert_id: id.to_string(),
            },
            NotificationTarget::Run(id) => Self::Run {
                run_id: id.to_string(),
            },
            NotificationTarget::Restore(id) => Self::Restore {
                restore_id: id.to_string(),
            },
            NotificationTarget::Version(id) => Self::Version {
                version_id: id.to_string(),
            },
            NotificationTarget::Server(id) => Self::Server {
                server_id: id.to_string(),
            },
            NotificationTarget::Settings => Self::Settings,
            NotificationTarget::EjectSource(id) => Self::EjectSource {
                plan_id: id.to_string(),
            },
        }
    }
}

ipc_struct!(
    /// `app://notification`: a notification was shown (the UI also toasts it).
    pub struct AppNotificationDto {
        pub kind: NotificationKindDto,
        pub level: NotificationLevelDto,
        pub title: String,
        pub body: String,
        pub target: Option<NotificationTargetDto>,
    }
);

impl From<&super::ports::Notification> for AppNotificationDto {
    fn from(n: &super::ports::Notification) -> Self {
        Self {
            kind: n.kind.into(),
            level: n.level.into(),
            title: n.title.clone(),
            body: n.body.clone(),
            target: n.target.map(Into::into),
        }
    }
}

ipc_struct!(
    /// `app://navigate`: the user clicked a system notification.
    pub struct AppNavigateDto {
        pub target: NotificationTargetDto,
    }
);

/// `serverId → limit` of `SettingsDto` and `UpdateSettings`.
pub type ServerConcurrencyMap = BTreeMap<String, u8>;
