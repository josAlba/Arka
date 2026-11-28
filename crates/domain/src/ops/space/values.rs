//! Value objects of the space watch (SDD §10.9).

use std::fmt;
use std::str::FromStr;

use crate::shared::{ByteSize, DestinationId, DomainError, PlanId, ServerId};

/// What is measured: a server, this computer (the repository volume) or a destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SpaceSubject {
    Server(ServerId),
    /// *Este Mac*: the volume of the repository.
    ThisMac,
    /// A storage destination (wave 2B; the kind is ready).
    Destination(DestinationId),
}

/// The kind of a [`SpaceSubject`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SpaceSubjectKind {
    Server,
    ThisMac,
    Destination,
}

impl SpaceSubjectKind {
    pub const ALL: [Self; 3] = [Self::Server, Self::ThisMac, Self::Destination];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::ThisMac => "thisMac",
            Self::Destination => "destination",
        }
    }
}

impl FromStr for SpaceSubjectKind {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or_else(|| DomainError::invalid("space_subject_kind", format!("unknown: {s}")))
    }
}

/// The id of *Este Mac* in the stored keys.
pub const THIS_MAC_KEY: &str = "this-mac";

impl SpaceSubject {
    #[must_use]
    pub const fn kind(&self) -> SpaceSubjectKind {
        match self {
            Self::Server(_) => SpaceSubjectKind::Server,
            Self::ThisMac => SpaceSubjectKind::ThisMac,
            Self::Destination(_) => SpaceSubjectKind::Destination,
        }
    }

    /// The stored id: a UUID, or `this-mac`.
    #[must_use]
    pub fn key(&self) -> String {
        match self {
            Self::Server(id) => id.to_string(),
            Self::ThisMac => THIS_MAC_KEY.to_owned(),
            Self::Destination(id) => id.to_string(),
        }
    }

    /// From the stored kind and id.
    pub fn from_parts(kind: SpaceSubjectKind, id: &str) -> Result<Self, DomainError> {
        Ok(match kind {
            SpaceSubjectKind::Server => Self::Server(id.parse()?),
            SpaceSubjectKind::ThisMac if id == THIS_MAC_KEY => Self::ThisMac,
            SpaceSubjectKind::ThisMac => {
                return Err(DomainError::invalid(
                    "space_subject",
                    format!("not this Mac: {id}"),
                ));
            }
            SpaceSubjectKind::Destination => Self::Destination(id.parse()?),
        })
    }

    #[must_use]
    pub const fn server(&self) -> Option<ServerId> {
        match self {
            Self::Server(id) => Some(*id),
            _ => None,
        }
    }
}

/// A path whose free space is measured (`/var/www`, `~`, `C:\data`). As shown to the user;
/// never interpreted by the domain.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SpacePath(String);

impl SpacePath {
    pub const MAX_LEN: usize = 1024;

    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let raw = raw.as_ref().trim();
        if raw.is_empty() {
            return Err(DomainError::invalid("space_path", "empty"));
        }
        if raw.chars().count() > Self::MAX_LEN || raw.chars().any(char::is_control) {
            return Err(DomainError::invalid(
                "space_path",
                "too long or with control characters",
            ));
        }
        Ok(Self(raw.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SpacePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One rule of the policy: below `percent` % **or** below `bytes` free. `0` disables a side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpaceThreshold {
    percent: u8,
    bytes: ByteSize,
}

impl SpaceThreshold {
    pub fn new(percent: u8, bytes: ByteSize) -> Result<Self, DomainError> {
        if percent > 100 {
            return Err(DomainError::invalid("space_threshold", "percent > 100"));
        }
        Ok(Self { percent, bytes })
    }

    #[must_use]
    pub const fn percent(&self) -> u8 {
        self.percent
    }

    #[must_use]
    pub const fn bytes(&self) -> ByteSize {
        self.bytes
    }
}

/// When a path is `Low` and when it is `Critical` (SDD §10.9). Global in the settings,
/// overridable per server or destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LowSpacePolicy {
    low: SpaceThreshold,
    critical: SpaceThreshold,
}

/// 1 GB (decimal, as the volumes report it).
const GB: u64 = 1_000_000_000;

impl Default for LowSpacePolicy {
    /// `Low` below 10 % or 5 GB; `Critical` below 5 % or 1 GB.
    fn default() -> Self {
        Self {
            low: SpaceThreshold {
                percent: 10,
                bytes: ByteSize::new(5 * GB),
            },
            critical: SpaceThreshold {
                percent: 5,
                bytes: ByteSize::new(GB),
            },
        }
    }
}

impl LowSpacePolicy {
    /// `critical` can never be laxer than `low` on either side.
    pub fn new(low: SpaceThreshold, critical: SpaceThreshold) -> Result<Self, DomainError> {
        if critical.percent > low.percent || critical.bytes > low.bytes {
            return Err(DomainError::invalid(
                "low_space_policy",
                "the critical threshold must not exceed the low one",
            ));
        }
        Ok(Self { low, critical })
    }

    #[must_use]
    pub const fn low(&self) -> SpaceThreshold {
        self.low
    }

    #[must_use]
    pub const fn critical(&self) -> SpaceThreshold {
        self.critical
    }
}

/// A measure: free bytes and, when the protocol reports it, the size of the volume (FTP
/// `AVBL` only reports the free bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpaceReading {
    total: Option<ByteSize>,
    free: ByteSize,
}

impl SpaceReading {
    pub fn new(total: Option<ByteSize>, free: ByteSize) -> Result<Self, DomainError> {
        if let Some(total) = total
            && free > total
        {
            return Err(DomainError::invalid("space_reading", "free > total"));
        }
        Ok(Self { total, free })
    }

    #[must_use]
    pub const fn total(&self) -> Option<ByteSize> {
        self.total
    }

    #[must_use]
    pub const fn free(&self) -> ByteSize {
        self.free
    }

    /// Free space in tenths of a percent of the volume (`None`: unknown size or empty volume).
    #[must_use]
    pub fn free_permille(&self) -> Option<u32> {
        let total = self.total?.bytes();
        if total == 0 {
            return None;
        }
        let permille = u128::from(self.free.bytes()) * 1000 / u128::from(total);
        u32::try_from(permille).ok()
    }
}

/// The level of a path. `Unknown` until it is measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SpaceLevel {
    #[default]
    Unknown,
    Ok,
    Low,
    Critical,
}

impl SpaceLevel {
    pub const ALL: [Self; 4] = [Self::Unknown, Self::Ok, Self::Low, Self::Critical];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Ok => "ok",
            Self::Low => "low",
            Self::Critical => "critical",
        }
    }

    /// `Low` or `Critical`: something to warn about.
    #[must_use]
    pub const fn is_alarm(self) -> bool {
        matches!(self, Self::Low | Self::Critical)
    }

    /// Order of gravity (the worst path of a subject is shown).
    #[must_use]
    pub const fn rank(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::Ok => 1,
            Self::Low => 2,
            Self::Critical => 3,
        }
    }
}

impl FromStr for SpaceLevel {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|l| l.as_str() == s)
            .ok_or_else(|| DomainError::invalid("space_level", format!("unknown: {s}")))
    }
}

/// Why a path could not be measured (shown as "no disponible" with the reason).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SpaceUnavailable {
    /// Only database accesses: "añade SSH para vigilar el disco".
    DatabaseOnly,
    /// No access that reaches files at all (Docker only, …).
    NoFileAccess,
    /// The SFTP server has no `statvfs@openssh.com` and no `df` could run.
    SftpNotReported,
    /// The FTP server does not announce `AVBL`.
    FtpNotReported,
    /// An S3-compatible destination: object storage has no free space to report; its
    /// maximum space (SDD §6.11.3) is what limits it.
    ObjectStorage,
    /// The WebDAV server does not report its quota (RFC 4331).
    WebDavNotReported,
    /// A volume that is not mounted (the last measure is kept).
    Disconnected,
    /// The measure failed (network, credentials, a path that does not exist…).
    Failed(String),
}

impl SpaceUnavailable {
    /// Stable code (`dbOnly`); the message of `Failed` travels apart.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::DatabaseOnly => "databaseOnly",
            Self::NoFileAccess => "noFileAccess",
            Self::SftpNotReported => "sftpNotReported",
            Self::FtpNotReported => "ftpNotReported",
            Self::ObjectStorage => "objectStorage",
            Self::WebDavNotReported => "webDavNotReported",
            Self::Disconnected => "disconnected",
            Self::Failed(_) => "failed",
        }
    }

    /// From the stored code and message.
    #[must_use]
    pub fn from_code(code: &str, message: Option<String>) -> Self {
        match code {
            "databaseOnly" => Self::DatabaseOnly,
            "noFileAccess" => Self::NoFileAccess,
            "sftpNotReported" => Self::SftpNotReported,
            "ftpNotReported" => Self::FtpNotReported,
            "objectStorage" => Self::ObjectStorage,
            "webDavNotReported" => Self::WebDavNotReported,
            "disconnected" => Self::Disconnected,
            _ => Self::Failed(message.unwrap_or_default()),
        }
    }

    #[must_use]
    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Failed(m) => Some(m),
            _ => None,
        }
    }
}

/// A copy that will land on the measured volume in the next 24 h, with its estimated size
/// (last version × 1.2, SDD §10.9).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UpcomingCopy {
    pub plan: PlanId,
    pub plan_name: String,
    pub bytes: ByteSize,
}

/// The next copies do not fit: the biggest one is named.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Shortfall {
    pub plan: PlanId,
    pub plan_name: String,
    /// What the copies of the next 24 h need.
    pub needed: ByteSize,
    pub free: ByteSize,
}
