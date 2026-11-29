//! Contract of the notification centre (SDD §10.10, §14.14, §15).

use std::collections::BTreeMap;

use arka_domain::ops::{AlertKind, ResolvedBy, Severity};

use super::ports::{AlertCounts, AlertRow};
use crate::dto::timestamp;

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

ipc_enum!(
    /// The kinds of SDD §10.10 (names as in the i18n keys `alerts.kind.*`).
    AlertKindDto {
        RunFailed,
        RestoreFailed,
        ServerDown,
        HostKeyChanged,
        DestinationDisconnected,
        DestinationError,
        CopiesPending,
        CopyFailed,
        LowSpace,
        VersionDamaged,
        RetentionQuota,
        ContainerProblem,
        MissedSchedule,
        DestinationQuota,
        DrillFailed,
    }
);

impl From<AlertKind> for AlertKindDto {
    fn from(k: AlertKind) -> Self {
        match k {
            AlertKind::RunFailed => Self::RunFailed,
            AlertKind::RestoreFailed => Self::RestoreFailed,
            AlertKind::ServerDown => Self::ServerDown,
            AlertKind::HostKeyChanged => Self::HostKeyChanged,
            AlertKind::DestinationDisconnected => Self::DestinationDisconnected,
            AlertKind::DestinationError => Self::DestinationError,
            AlertKind::CopiesPending => Self::CopiesPending,
            AlertKind::CopyFailed => Self::CopyFailed,
            AlertKind::LowSpace => Self::LowSpace,
            AlertKind::VersionDamaged => Self::VersionDamaged,
            AlertKind::RetentionQuota => Self::RetentionQuota,
            AlertKind::ContainerProblem => Self::ContainerProblem,
            AlertKind::MissedSchedule => Self::MissedSchedule,
            AlertKind::DestinationQuota => Self::DestinationQuota,
            AlertKind::DrillFailed => Self::DrillFailed,
        }
    }
}

impl From<AlertKindDto> for AlertKind {
    fn from(k: AlertKindDto) -> Self {
        match k {
            AlertKindDto::RunFailed => Self::RunFailed,
            AlertKindDto::RestoreFailed => Self::RestoreFailed,
            AlertKindDto::ServerDown => Self::ServerDown,
            AlertKindDto::HostKeyChanged => Self::HostKeyChanged,
            AlertKindDto::DestinationDisconnected => Self::DestinationDisconnected,
            AlertKindDto::DestinationError => Self::DestinationError,
            AlertKindDto::CopiesPending => Self::CopiesPending,
            AlertKindDto::CopyFailed => Self::CopyFailed,
            AlertKindDto::LowSpace => Self::LowSpace,
            AlertKindDto::VersionDamaged => Self::VersionDamaged,
            AlertKindDto::RetentionQuota => Self::RetentionQuota,
            AlertKindDto::ContainerProblem => Self::ContainerProblem,
            AlertKindDto::MissedSchedule => Self::MissedSchedule,
            AlertKindDto::DestinationQuota => Self::DestinationQuota,
            AlertKindDto::DrillFailed => Self::DrillFailed,
        }
    }
}

ipc_enum!(SeverityDto {
    Info,
    Warning,
    Critical
});

impl From<Severity> for SeverityDto {
    fn from(s: Severity) -> Self {
        match s {
            Severity::Info => Self::Info,
            Severity::Warning => Self::Warning,
            Severity::Critical => Self::Critical,
        }
    }
}

impl From<SeverityDto> for Severity {
    fn from(s: SeverityDto) -> Self {
        match s {
            SeverityDto::Info => Self::Info,
            SeverityDto::Warning => Self::Warning,
            SeverityDto::Critical => Self::Critical,
        }
    }
}

ipc_enum!(AlertStateDto { Open, Resolved });

ipc_enum!(
    /// `auto`: the problem went away; `manual`: the user resolved it.
    ResolvedByDto { Auto, Manual }
);

impl From<ResolvedBy> for ResolvedByDto {
    fn from(b: ResolvedBy) -> Self {
        match b {
            ResolvedBy::Auto => Self::Auto,
            ResolvedBy::Manual => Self::Manual,
        }
    }
}

ipc_struct!(
    /// One alert of the centre. `params` holds the names and values of its texts
    /// (`planName`, `serverName`, `message`, `path`, `free`…) and the ids its actions use
    /// (`runId`, `restoreId`, `versionId`, `serverId`, `planId`).
    pub struct AlertDto {
        pub id: String,
        pub kind: AlertKindDto,
        pub severity: SeverityDto,
        /// `server`, `plan`, `restore`, `version`, `container`, `space` or `destination`.
        pub subject_kind: String,
        pub subject_id: String,
        pub server_id: Option<String>,
        pub plan_id: Option<String>,
        pub destination_id: Option<String>,
        /// i18n key of the title (`alerts.kind.runFailed`).
        pub title_key: String,
        pub params: BTreeMap<String, String>,
        pub first_at: String,
        pub last_at: String,
        /// How many times it happened while open.
        pub count: u32,
        pub state: AlertStateDto,
        pub resolved_at: Option<String>,
        pub resolved_by: Option<ResolvedByDto>,
        pub read: bool,
    }
);

impl From<AlertRow> for AlertDto {
    fn from(r: AlertRow) -> Self {
        Self {
            id: r.id.to_string(),
            kind: r.kind.into(),
            severity: r.severity.into(),
            subject_kind: r.subject_kind,
            subject_id: r.subject_id,
            server_id: r.server_id.map(|i| i.to_string()),
            plan_id: r.plan_id.map(|i| i.to_string()),
            destination_id: r.destination_id.map(|i| i.to_string()),
            title_key: r.kind.title_key(),
            params: r.params,
            first_at: timestamp(r.first_at),
            last_at: timestamp(r.last_at),
            count: r.count,
            state: if r.resolved.is_some() {
                AlertStateDto::Resolved
            } else {
                AlertStateDto::Open
            },
            resolved_at: r.resolved.map(|(at, _)| timestamp(at)),
            resolved_by: r.resolved.map(|(_, by)| by.into()),
            read: r.read_at.is_some(),
        }
    }
}

ipc_struct!(
    /// The badge of the bell (`GetAlertSummary`).
    pub struct AlertSummaryDto {
        pub unread: u64,
        pub unread_critical: u64,
        pub open: u64,
        pub open_critical: u64,
        pub open_warning: u64,
    }
);

impl From<AlertCounts> for AlertSummaryDto {
    fn from(c: AlertCounts) -> Self {
        Self {
            unread: c.unread,
            unread_critical: c.unread_critical,
            open: c.open,
            open_critical: c.open_critical,
            open_warning: c.open_warning,
        }
    }
}
