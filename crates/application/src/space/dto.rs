//! Contract of the space watch (SDD §10.9, §14.3 "Espacio", §15).

use arka_domain::DomainError;
use arka_domain::ops::{
    LowSpacePolicy, Shortfall, SpaceLevel, SpaceSubject, SpaceSubjectKind, SpaceThreshold,
    SpaceUnavailable,
};
use arka_domain::shared::ByteSize;

use crate::error::AppError;
use crate::support::parse_id;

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

ipc_enum!(
    /// What is measured.
    SpaceSubjectKindDto {
        Server,
        ThisMac,
        Destination
    }
);

impl From<SpaceSubjectKind> for SpaceSubjectKindDto {
    fn from(k: SpaceSubjectKind) -> Self {
        match k {
            SpaceSubjectKind::Server => Self::Server,
            SpaceSubjectKind::ThisMac => Self::ThisMac,
            SpaceSubjectKind::Destination => Self::Destination,
        }
    }
}

impl From<SpaceSubjectKindDto> for SpaceSubjectKind {
    fn from(k: SpaceSubjectKindDto) -> Self {
        match k {
            SpaceSubjectKindDto::Server => Self::Server,
            SpaceSubjectKindDto::ThisMac => Self::ThisMac,
            SpaceSubjectKindDto::Destination => Self::Destination,
        }
    }
}

ipc_enum!(
    /// `unknown` until measured.
    SpaceLevelDto {
        Unknown,
        Ok,
        Low,
        Critical
    }
);

impl From<SpaceLevel> for SpaceLevelDto {
    fn from(l: SpaceLevel) -> Self {
        match l {
            SpaceLevel::Unknown => Self::Unknown,
            SpaceLevel::Ok => Self::Ok,
            SpaceLevel::Low => Self::Low,
            SpaceLevel::Critical => Self::Critical,
        }
    }
}

ipc_struct!(
    /// The subject of a command: `{ kind: 'thisMac', id: 'this-mac' }`, or a server id.
    pub struct SpaceSubjectRefDto {
        pub kind: SpaceSubjectKindDto,
        pub id: String,
    }
);

impl SpaceSubjectRefDto {
    pub fn parse(&self) -> Result<SpaceSubject, AppError> {
        Ok(match self.kind {
            SpaceSubjectKindDto::Server => SpaceSubject::Server(parse_id(&self.id)?),
            SpaceSubjectKindDto::ThisMac => SpaceSubject::ThisMac,
            SpaceSubjectKindDto::Destination => SpaceSubject::Destination(parse_id(&self.id)?),
        })
    }

    #[must_use]
    pub fn of(subject: SpaceSubject) -> Self {
        Self {
            kind: subject.kind().into(),
            id: subject.key(),
        }
    }
}

ipc_struct!(
    /// Thresholds: `Low` below `lowPercent` % or `lowBytes`, `Critical` below the critical
    /// ones (`0` disables a side).
    pub struct LowSpacePolicyDto {
        pub low_percent: u8,
        pub low_bytes: u64,
        pub critical_percent: u8,
        pub critical_bytes: u64,
    }
);

impl From<LowSpacePolicy> for LowSpacePolicyDto {
    fn from(p: LowSpacePolicy) -> Self {
        Self {
            low_percent: p.low().percent(),
            low_bytes: p.low().bytes().bytes(),
            critical_percent: p.critical().percent(),
            critical_bytes: p.critical().bytes().bytes(),
        }
    }
}

impl TryFrom<&LowSpacePolicyDto> for LowSpacePolicy {
    type Error = DomainError;

    fn try_from(d: &LowSpacePolicyDto) -> Result<Self, Self::Error> {
        Self::new(
            SpaceThreshold::new(d.low_percent, ByteSize::new(d.low_bytes))?,
            SpaceThreshold::new(d.critical_percent, ByteSize::new(d.critical_bytes))?,
        )
    }
}

ipc_struct!(
    /// Why a path could not be measured: `databaseOnly`, `noFileAccess`, `sftpNotReported`,
    /// `ftpNotReported`, `disconnected` or `failed` (with its message).
    pub struct SpaceUnavailableDto {
        pub code: String,
        pub message: Option<String>,
    }
);

impl From<&SpaceUnavailable> for SpaceUnavailableDto {
    fn from(u: &SpaceUnavailable) -> Self {
        Self {
            code: u.code().to_owned(),
            message: u.message().map(str::to_owned),
        }
    }
}

ipc_struct!(
    /// The copies of the next 24 h do not fit: the biggest one is named.
    pub struct ShortfallDto {
        pub plan_id: String,
        pub plan_name: String,
        pub needed: u64,
        pub free: u64,
    }
);

impl From<&Shortfall> for ShortfallDto {
    fn from(s: &Shortfall) -> Self {
        Self {
            plan_id: s.plan.to_string(),
            plan_name: s.plan_name.clone(),
            needed: s.needed.bytes(),
            free: s.free.bytes(),
        }
    }
}

ipc_struct!(
    /// One measured path: a bar of the "Espacio" section.
    pub struct SpacePathDto {
        pub path: String,
        pub level: SpaceLevelDto,
        /// `None`: the protocol does not report the size (FTP `AVBL`).
        pub total: Option<u64>,
        pub free: Option<u64>,
        /// Free space in tenths of a percent (`None` without the size).
        pub free_permille: Option<u32>,
        pub shortfall: Option<ShortfallDto>,
        /// Why the last attempt could not measure it (the last measure is kept).
        pub unavailable: Option<SpaceUnavailableDto>,
        pub measured_at: Option<String>,
    }
);

ipc_struct!(
    /// A server, this computer or a destination.
    pub struct SpaceSubjectDto {
        pub kind: SpaceSubjectKindDto,
        pub id: String,
        /// Server name; `None` for this computer.
        pub name: Option<String>,
        pub enabled: bool,
        /// The override of the global thresholds.
        pub policy: Option<LowSpacePolicyDto>,
        pub effective: LowSpacePolicyDto,
        /// The worst level of its paths.
        pub level: SpaceLevelDto,
        pub paths: Vec<SpacePathDto>,
        pub observed_at: Option<String>,
    }
);

ipc_struct!(
    /// `GetSpaceOverview`.
    pub struct SpaceOverviewDto {
        pub defaults: LowSpacePolicyDto,
        pub subjects: Vec<SpaceSubjectDto>,
    }
);
