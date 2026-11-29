//! Value objects of the notification centre (SDD §10.10).

use std::collections::BTreeMap;
use std::str::FromStr;

use chrono::{DateTime, Utc};

use crate::ops::space::{SpacePath, SpaceSubject};
use crate::shared::{DestinationId, DomainError, PlanId, RestoreId, ServerId, VersionId};

/// What an alert is about (one row of the table of SDD §10.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AlertKind {
    /// A run failed after its retries (`RunFailed`).
    RunFailed,
    /// A restore failed or was incomplete.
    RestoreFailed,
    /// A server is `Offline` for more than 5 minutes.
    ServerDown,
    /// The SSH host key or the TLS certificate of a server changed.
    HostKeyChanged,
    /// A remote or primary destination disconnected for more than 5 minutes.
    DestinationDisconnected,
    /// Credentials refused, FAT32 with > 4 GB, quota full…
    DestinationError,
    /// Copies `Pending` for more than 3 days.
    CopiesPending,
    /// A copy to a destination failed.
    CopyFailed,
    /// A path of a server, of this computer or of a destination is `Low` or `Critical`.
    LowSpace,
    /// A version is corrupt or missing (also what a verification pass finds).
    VersionDamaged,
    /// Retention could not keep a plan under its maximum size.
    RetentionQuota,
    /// A container stopped with an error, is unhealthy or restarts in a loop, or Docker is
    /// unreachable (only with `Always` monitoring).
    ContainerProblem,
    /// A scheduled copy was skipped by its misfire policy (no event feeds it yet).
    MissedSchedule,
    /// The copies of Arka are over the maximum space of a destination (SDD §6.11.3).
    DestinationQuota,
    /// A restore drill could not restore a version, or what it restored does not match
    /// its index (SDD §10.11). A skipped drill never opens it.
    DrillFailed,
}

impl AlertKind {
    pub const ALL: [Self; 15] = [
        Self::RunFailed,
        Self::RestoreFailed,
        Self::ServerDown,
        Self::HostKeyChanged,
        Self::DestinationDisconnected,
        Self::DestinationError,
        Self::CopiesPending,
        Self::CopyFailed,
        Self::LowSpace,
        Self::VersionDamaged,
        Self::RetentionQuota,
        Self::ContainerProblem,
        Self::MissedSchedule,
        Self::DestinationQuota,
        Self::DrillFailed,
    ];

    /// Stable name (`runFailed`): stored, in the DTOs and in the i18n keys of the UI.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RunFailed => "runFailed",
            Self::RestoreFailed => "restoreFailed",
            Self::ServerDown => "serverDown",
            Self::HostKeyChanged => "hostKeyChanged",
            Self::DestinationDisconnected => "destinationDisconnected",
            Self::DestinationError => "destinationError",
            Self::CopiesPending => "copiesPending",
            Self::CopyFailed => "copyFailed",
            Self::LowSpace => "lowSpace",
            Self::VersionDamaged => "versionDamaged",
            Self::RetentionQuota => "retentionQuota",
            Self::ContainerProblem => "containerProblem",
            Self::MissedSchedule => "missedSchedule",
            Self::DestinationQuota => "destinationQuota",
            Self::DrillFailed => "drillFailed",
        }
    }

    /// The i18n key of its title (`alerts.kind.runFailed`).
    #[must_use]
    pub fn title_key(self) -> String {
        format!("alerts.kind.{}", self.as_str())
    }
}

impl FromStr for AlertKind {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or_else(|| DomainError::invalid("alert_kind", format!("unknown: {s}")))
    }
}

/// How urgent an alert is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

impl Severity {
    pub const ALL: [Self; 3] = [Self::Info, Self::Warning, Self::Critical];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Critical => "critical",
        }
    }
}

impl FromStr for Severity {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or_else(|| DomainError::invalid("severity", format!("unknown: {s}")))
    }
}

/// Who or what an alert is about. Alerts of the same kind and the same subject are grouped.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AlertSubject {
    Server(ServerId),
    Plan {
        plan: PlanId,
        server: ServerId,
    },
    Restore(RestoreId),
    Version {
        version: VersionId,
        plan: PlanId,
    },
    /// A container by its name (stable across recreations, SDD §6.9).
    Container {
        server: ServerId,
        name: String,
    },
    /// A measured path of a server, of this computer or of a destination.
    Space {
        subject: SpaceSubject,
        path: SpacePath,
    },
    Destination(DestinationId),
}

impl AlertSubject {
    /// Stable kind (`plan`): stored and filtered on.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Server(_) => "server",
            Self::Plan { .. } => "plan",
            Self::Restore(_) => "restore",
            Self::Version { .. } => "version",
            Self::Container { .. } => "container",
            Self::Space { .. } => "space",
            Self::Destination(_) => "destination",
        }
    }

    /// The grouping key of the subject within its kind.
    #[must_use]
    pub fn key(&self) -> String {
        match self {
            Self::Server(id) => id.to_string(),
            Self::Plan { plan, .. } => plan.to_string(),
            Self::Restore(id) => id.to_string(),
            Self::Version { version, .. } => version.to_string(),
            Self::Container { server, name } => format!("{server}/{name}"),
            Self::Space { subject, path } => {
                format!("{}:{}:{}", subject.kind().as_str(), subject.key(), path)
            }
            Self::Destination(id) => id.to_string(),
        }
    }

    /// The server it belongs to (filters, and resolving everything of a removed server).
    #[must_use]
    pub const fn server(&self) -> Option<ServerId> {
        match self {
            Self::Server(id)
            | Self::Plan { server: id, .. }
            | Self::Container { server: id, .. } => Some(*id),
            Self::Space { subject, .. } => subject.server(),
            Self::Restore(_) | Self::Version { .. } | Self::Destination(_) => None,
        }
    }

    #[must_use]
    pub const fn plan(&self) -> Option<PlanId> {
        match self {
            Self::Plan { plan, .. } | Self::Version { plan, .. } => Some(*plan),
            _ => None,
        }
    }

    #[must_use]
    pub const fn destination(&self) -> Option<DestinationId> {
        match self {
            Self::Destination(id) => Some(*id),
            Self::Space {
                subject: SpaceSubject::Destination(id),
                ..
            } => Some(*id),
            _ => None,
        }
    }
}

/// The values of the title and the reason (names, message, sizes). Names are kept as they
/// were, so an alert still reads well after a rename or a removal.
pub type AlertParams = BTreeMap<String, String>;

/// How a resolved alert was closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResolvedBy {
    /// The problem went away (the next correct run, the server came back…).
    Auto,
    /// The user resolved it.
    Manual,
}

impl ResolvedBy {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Manual => "manual",
        }
    }
}

impl FromStr for ResolvedBy {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "auto" => Ok(Self::Auto),
            "manual" => Ok(Self::Manual),
            other => Err(DomainError::invalid(
                "resolved_by",
                format!("unknown: {other}"),
            )),
        }
    }
}

/// Open, or resolved (when and by whom).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlertState {
    Open,
    Resolved { at: DateTime<Utc>, by: ResolvedBy },
}
