//! JSON of the Storage context: the location and status of a destination, the copies of a
//! version and the storage events in the outbox.

use arka_application::ports::RepoError;
use arka_domain::catalog::{CopyParts, CopyState, VersionCopy};
use arka_domain::inventory::Host;
use arka_domain::shared::ByteSize;
use arka_domain::storage::{
    DestinationKind, DestinationLocation, DestinationName, DestinationStatus, KeyId, RelativePath,
    ShareUrl, StorageEvent, VolumeUuid,
};
use arka_domain::tasks::{RemotePath, TargetRole};
use serde::{Deserialize, Serialize};

use crate::persistence::codec::{corrupt, opt_ts, parse, parse_opt_ts, parse_ts, ts, valid};
use crate::persistence::model::enums;
use crate::persistence::model::inventory::AccessJson;

/// `location_json` (no secrets: only `SecretRef`s inside the access).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum LocationJson {
    ThisMac,
    Volume {
        volume: String,
        root: String,
        #[serde(default)]
        share: Option<String>,
    },
    Remote {
        host: String,
        access: AccessJson,
        root: String,
    },
}

impl From<&DestinationLocation> for LocationJson {
    fn from(l: &DestinationLocation) -> Self {
        match l {
            DestinationLocation::ThisMac => Self::ThisMac,
            DestinationLocation::Volume {
                volume,
                root,
                share,
            } => Self::Volume {
                volume: volume.as_str().to_owned(),
                root: root.as_str().to_owned(),
                share: share.as_ref().map(|s| s.as_str().to_owned()),
            },
            DestinationLocation::Remote { host, access, root } => Self::Remote {
                host: host.to_string(),
                access: access.into(),
                root: root.as_str().to_owned(),
            },
        }
    }
}

impl LocationJson {
    pub(crate) fn into_domain(self) -> Result<DestinationLocation, RepoError> {
        Ok(match self {
            Self::ThisMac => DestinationLocation::ThisMac,
            Self::Volume {
                volume,
                root,
                share,
            } => DestinationLocation::Volume {
                volume: valid(VolumeUuid::new(volume))?,
                root: valid(RelativePath::new(root))?,
                share: share.map(|s| valid(ShareUrl::new(s))).transpose()?,
            },
            Self::Remote { host, access, root } => DestinationLocation::Remote {
                host: valid(Host::parse(&host))?,
                access: access.into_domain()?,
                root: valid(RemotePath::new(root))?,
            },
        })
    }
}

/// `status_json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum StatusJson {
    Unknown,
    Connected { since: String },
    Disconnected { since: String },
    Unavailable { reason: String, since: String },
}

impl From<&DestinationStatus> for StatusJson {
    fn from(s: &DestinationStatus) -> Self {
        match s {
            DestinationStatus::Unknown => Self::Unknown,
            DestinationStatus::Connected { since } => Self::Connected { since: ts(*since) },
            DestinationStatus::Disconnected { since } => Self::Disconnected { since: ts(*since) },
            DestinationStatus::Unavailable { reason, since } => Self::Unavailable {
                reason: reason.clone(),
                since: ts(*since),
            },
        }
    }
}

impl StatusJson {
    pub(crate) fn into_domain(self) -> Result<DestinationStatus, RepoError> {
        Ok(match self {
            Self::Unknown => DestinationStatus::Unknown,
            Self::Connected { since } => DestinationStatus::Connected {
                since: parse_ts(&since)?,
            },
            Self::Disconnected { since } => DestinationStatus::Disconnected {
                since: parse_ts(&since)?,
            },
            Self::Unavailable { reason, since } => DestinationStatus::Unavailable {
                reason,
                since: parse_ts(&since)?,
            },
        })
    }
}

pub(crate) fn kind(raw: &str) -> Result<DestinationKind, RepoError> {
    valid(DestinationKind::parse(raw))
}

/// A row of `version_copies`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub(crate) struct CopyRecord {
    pub version_id: String,
    pub destination_id: String,
    pub role: String,
    pub state: String,
    pub key_id: Option<String>,
    pub stored_size: Option<i64>,
    pub sha256: Option<String>,
    pub stored_at: Option<String>,
    pub pending_since: Option<String>,
    pub last_verified_at: Option<String>,
    pub deleted_reason: Option<String>,
    pub deleted_at: Option<String>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
}

impl CopyRecord {
    pub(crate) fn of(version: &str, c: &VersionCopy) -> Result<Self, RepoError> {
        let (deleted_reason, deleted_at, error_code, error_message) = match c.state() {
            CopyState::Deleted { reason, at } => {
                (Some(reason.as_str().to_owned()), Some(ts(*at)), None, None)
            }
            CopyState::Failed { code, message } => {
                (None, None, Some(code.clone()), Some(message.clone()))
            }
            _ => (None, None, None, None),
        };
        Ok(Self {
            version_id: version.to_owned(),
            destination_id: c.destination().to_string(),
            role: c.role().as_str().to_owned(),
            state: c.state().as_str().to_owned(),
            key_id: c.key().map(|k| k.as_str().to_owned()),
            stored_size: c
                .stored_size()
                .map(|s| crate::persistence::codec::int(s.bytes()))
                .transpose()?,
            sha256: c.sha256().map(|s| s.as_str().to_owned()),
            stored_at: opt_ts(c.stored_at()),
            pending_since: opt_ts(c.pending_since()),
            last_verified_at: opt_ts(c.last_verified_at()),
            deleted_reason,
            deleted_at,
            error_code,
            error_message,
        })
    }

    pub(crate) fn into_domain(self) -> Result<VersionCopy, RepoError> {
        let state = match self.state.as_str() {
            "pending" => CopyState::Pending,
            "available" => CopyState::Available,
            "missing" => CopyState::Missing,
            "corrupt" => CopyState::Corrupt,
            "failed" => CopyState::Failed {
                code: self.error_code.unwrap_or_default(),
                message: self.error_message.unwrap_or_default(),
            },
            "deleted" => CopyState::Deleted {
                reason: enums::deletion_reason(
                    self.deleted_reason
                        .as_deref()
                        .ok_or_else(|| corrupt("deleted copy without reason"))?,
                )?,
                at: parse_ts(
                    self.deleted_at
                        .as_deref()
                        .ok_or_else(|| corrupt("deleted copy without date"))?,
                )?,
            },
            other => return Err(corrupt(format!("unknown copy state '{other}'"))),
        };
        Ok(VersionCopy::restore(CopyParts {
            destination: parse(&self.destination_id)?,
            role: valid(TargetRole::parse(&self.role))?,
            state,
            key: self.key_id.map(|k| valid(KeyId::new(k))).transpose()?,
            stored_size: self
                .stored_size
                .map(|s| crate::persistence::codec::uint(s).map(ByteSize::new))
                .transpose()?,
            sha256: self
                .sha256
                .map(|s| valid(arka_domain::shared::Sha256::new(s)))
                .transpose()?,
            stored_at: parse_opt_ts(self.stored_at.as_deref())?,
            pending_since: parse_opt_ts(self.pending_since.as_deref())?,
            last_verified_at: parse_opt_ts(self.last_verified_at.as_deref())?,
        }))
    }
}

/// Every storage event (`kind` = its name).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
#[allow(clippy::enum_variant_names)]
pub(crate) enum StorageEventJson {
    DestinationAdded {
        destination_id: String,
        name: String,
        destination_kind: String,
        occurred_at: String,
    },
    DestinationUpdated {
        destination_id: String,
        name: String,
        destination_kind: String,
        occurred_at: String,
    },
    DestinationRemoved {
        destination_id: String,
        name: String,
        occurred_at: String,
    },
    DestinationConnected {
        destination_id: String,
        name: String,
        destination_kind: String,
        occurred_at: String,
    },
    DestinationDisconnected {
        destination_id: String,
        name: String,
        destination_kind: String,
        occurred_at: String,
    },
    DestinationError {
        destination_id: String,
        name: String,
        destination_kind: String,
        code: String,
        message: String,
        occurred_at: String,
    },
    VersionCopyStored {
        version_id: String,
        plan_id: String,
        destination_id: String,
        stored_size: u64,
        occurred_at: String,
    },
    VersionCopyPending {
        version_id: String,
        plan_id: String,
        destination_id: String,
        occurred_at: String,
    },
    VersionCopyFailed {
        version_id: String,
        plan_id: String,
        destination_id: String,
        code: String,
        message: String,
        occurred_at: String,
    },
    VersionCopyDeleted {
        version_id: String,
        plan_id: String,
        destination_id: String,
        reason: String,
        occurred_at: String,
    },
}

impl From<&StorageEvent> for StorageEventJson {
    fn from(e: &StorageEvent) -> Self {
        use StorageEvent as S;
        match e {
            S::DestinationAdded {
                destination_id,
                name,
                kind,
                occurred_at,
            } => Self::DestinationAdded {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                destination_kind: kind.as_str().to_owned(),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationUpdated {
                destination_id,
                name,
                kind,
                occurred_at,
            } => Self::DestinationUpdated {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                destination_kind: kind.as_str().to_owned(),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationRemoved {
                destination_id,
                name,
                occurred_at,
            } => Self::DestinationRemoved {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationConnected {
                destination_id,
                name,
                kind,
                occurred_at,
            } => Self::DestinationConnected {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                destination_kind: kind.as_str().to_owned(),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationDisconnected {
                destination_id,
                name,
                kind,
                occurred_at,
            } => Self::DestinationDisconnected {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                destination_kind: kind.as_str().to_owned(),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationError {
                destination_id,
                name,
                kind,
                code,
                message,
                occurred_at,
            } => Self::DestinationError {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                destination_kind: kind.as_str().to_owned(),
                code: code.clone(),
                message: message.clone(),
                occurred_at: ts(*occurred_at),
            },
            S::VersionCopyStored {
                version_id,
                plan_id,
                destination_id,
                stored_size,
                occurred_at,
            } => Self::VersionCopyStored {
                version_id: version_id.to_string(),
                plan_id: plan_id.to_string(),
                destination_id: destination_id.to_string(),
                stored_size: stored_size.bytes(),
                occurred_at: ts(*occurred_at),
            },
            S::VersionCopyPending {
                version_id,
                plan_id,
                destination_id,
                occurred_at,
            } => Self::VersionCopyPending {
                version_id: version_id.to_string(),
                plan_id: plan_id.to_string(),
                destination_id: destination_id.to_string(),
                occurred_at: ts(*occurred_at),
            },
            S::VersionCopyFailed {
                version_id,
                plan_id,
                destination_id,
                code,
                message,
                occurred_at,
            } => Self::VersionCopyFailed {
                version_id: version_id.to_string(),
                plan_id: plan_id.to_string(),
                destination_id: destination_id.to_string(),
                code: code.clone(),
                message: message.clone(),
                occurred_at: ts(*occurred_at),
            },
            S::VersionCopyDeleted {
                version_id,
                plan_id,
                destination_id,
                reason,
                occurred_at,
            } => Self::VersionCopyDeleted {
                version_id: version_id.to_string(),
                plan_id: plan_id.to_string(),
                destination_id: destination_id.to_string(),
                reason: reason.as_str().to_owned(),
                occurred_at: ts(*occurred_at),
            },
        }
    }
}

fn name(raw: String) -> Result<DestinationName, RepoError> {
    valid(DestinationName::new(raw))
}

impl StorageEventJson {
    pub(crate) fn into_domain(self) -> Result<StorageEvent, RepoError> {
        use StorageEvent as S;
        Ok(match self {
            Self::DestinationAdded {
                destination_id,
                name: n,
                destination_kind,
                occurred_at,
            } => S::DestinationAdded {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                kind: kind(&destination_kind)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationUpdated {
                destination_id,
                name: n,
                destination_kind,
                occurred_at,
            } => S::DestinationUpdated {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                kind: kind(&destination_kind)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationRemoved {
                destination_id,
                name: n,
                occurred_at,
            } => S::DestinationRemoved {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationConnected {
                destination_id,
                name: n,
                destination_kind,
                occurred_at,
            } => S::DestinationConnected {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                kind: kind(&destination_kind)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationDisconnected {
                destination_id,
                name: n,
                destination_kind,
                occurred_at,
            } => S::DestinationDisconnected {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                kind: kind(&destination_kind)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationError {
                destination_id,
                name: n,
                destination_kind,
                code,
                message,
                occurred_at,
            } => S::DestinationError {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                kind: kind(&destination_kind)?,
                code,
                message,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::VersionCopyStored {
                version_id,
                plan_id,
                destination_id,
                stored_size,
                occurred_at,
            } => S::VersionCopyStored {
                version_id: parse(&version_id)?,
                plan_id: parse(&plan_id)?,
                destination_id: parse(&destination_id)?,
                stored_size: ByteSize::new(stored_size),
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::VersionCopyPending {
                version_id,
                plan_id,
                destination_id,
                occurred_at,
            } => S::VersionCopyPending {
                version_id: parse(&version_id)?,
                plan_id: parse(&plan_id)?,
                destination_id: parse(&destination_id)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::VersionCopyFailed {
                version_id,
                plan_id,
                destination_id,
                code,
                message,
                occurred_at,
            } => S::VersionCopyFailed {
                version_id: parse(&version_id)?,
                plan_id: parse(&plan_id)?,
                destination_id: parse(&destination_id)?,
                code,
                message,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::VersionCopyDeleted {
                version_id,
                plan_id,
                destination_id,
                reason,
                occurred_at,
            } => S::VersionCopyDeleted {
                version_id: parse(&version_id)?,
                plan_id: parse(&plan_id)?,
                destination_id: parse(&destination_id)?,
                reason: enums::deletion_reason(&reason)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
        })
    }
}
