//! JSON of the Storage context: the location and status of a destination, the copies of a
//! version and the storage events in the outbox.

use arka_application::ports::RepoError;
use arka_domain::catalog::{CopyParts, CopyState, VersionCopy};
use arka_domain::inventory::{Host, SecretRef, Username};
use arka_domain::shared::{ByteSize, PackId};
use arka_domain::storage::{AccessKeyId, BucketName, HttpsUrl, S3Provider, S3Region};
use arka_domain::storage::{
    DestinationKind, DestinationLocation, DestinationName, DestinationQuota, DestinationStatus,
    KeyId, QuotaPolicy, RelativePath, ShareUrl, StorageEvent, TransferMode, VolumeUuid,
};
use arka_domain::tasks::{RemotePath, TargetRole};
use serde::{Deserialize, Serialize};

use crate::persistence::codec::{corrupt, opt_ts, parse, parse_opt_ts, parse_ts, ts, valid};
use crate::persistence::model::dedup::BandwidthJson;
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
    /// An S3 prefix (no secret: the reference of the secret key only).
    S3 {
        provider: String,
        #[serde(default)]
        endpoint: Option<String>,
        region: String,
        bucket: String,
        #[serde(default)]
        prefix: String,
        #[serde(default)]
        path_style: bool,
        access_key: String,
        secret: String,
    },
    WebDav {
        url: String,
        #[serde(default)]
        root: String,
        user: String,
        secret: String,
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
            DestinationLocation::S3 {
                provider,
                endpoint,
                region,
                bucket,
                prefix,
                path_style,
                access_key,
                secret,
            } => Self::S3 {
                provider: provider.as_str().to_owned(),
                endpoint: endpoint.as_ref().map(ToString::to_string),
                region: region.as_str().to_owned(),
                bucket: bucket.as_str().to_owned(),
                prefix: prefix.as_str().to_owned(),
                path_style: *path_style,
                access_key: access_key.as_str().to_owned(),
                secret: secret.as_str().to_owned(),
            },
            DestinationLocation::WebDav {
                url,
                root,
                user,
                secret,
            } => Self::WebDav {
                url: url.to_string(),
                root: root.as_str().to_owned(),
                user: user.as_str().to_owned(),
                secret: secret.as_str().to_owned(),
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
            Self::S3 {
                provider,
                endpoint,
                region,
                bucket,
                prefix,
                path_style,
                access_key,
                secret,
            } => DestinationLocation::S3 {
                provider: valid(S3Provider::parse(&provider))?,
                endpoint: endpoint.map(|e| valid(HttpsUrl::new(e))).transpose()?,
                region: valid(S3Region::new(region))?,
                bucket: valid(BucketName::new(bucket))?,
                prefix: valid(RelativePath::new(prefix))?,
                path_style,
                access_key: valid(AccessKeyId::new(access_key))?,
                secret: valid(SecretRef::new(secret))?,
            },
            Self::WebDav {
                url,
                root,
                user,
                secret,
            } => DestinationLocation::WebDav {
                url: valid(HttpsUrl::new(url))?,
                root: valid(RelativePath::new(root))?,
                user: valid(Username::new(user))?,
                secret: valid(SecretRef::new(secret))?,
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

/// `quota_json` and the quotas of `DestinationQuotaChanged`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QuotaJson {
    max: u64,
    when_full: String,
    warn_at_percent: u8,
}

impl From<&DestinationQuota> for QuotaJson {
    fn from(q: &DestinationQuota) -> Self {
        Self {
            max: q.max().bytes(),
            when_full: q.when_full().as_str().to_owned(),
            warn_at_percent: q.warn_at_percent(),
        }
    }
}

impl QuotaJson {
    pub(crate) fn into_domain(self) -> Result<DestinationQuota, RepoError> {
        valid(DestinationQuota::new(
            ByteSize::new(self.max),
            valid(QuotaPolicy::parse(&self.when_full))?,
            self.warn_at_percent,
        ))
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
    pub content_verified: bool,
}

impl CopyRecord {
    pub(crate) fn of(version: &str, c: &VersionCopy) -> Result<Self, RepoError> {
        let (deleted_reason, deleted_at, error_code, error_message) = match c.state() {
            CopyState::Deleted { reason, at } => (Some(reason.code()), Some(ts(*at)), None, None),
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
            content_verified: c.content_verified(),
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
            content_verified: self.content_verified,
        }))
    }
}

/// `encryption_json`: only public data (the recipients and their ids, SDD §16.1).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct EncryptionJson {
    recipient: String,
    key: String,
    #[serde(default)]
    previous: Vec<(String, String)>,
    enabled_at: String,
}

impl From<&arka_domain::storage::DestinationEncryption> for EncryptionJson {
    fn from(e: &arka_domain::storage::DestinationEncryption) -> Self {
        Self {
            recipient: e.recipient.as_str().to_owned(),
            key: e.key.as_str().to_owned(),
            previous: e
                .previous
                .iter()
                .map(|(k, r)| (k.as_str().to_owned(), r.as_str().to_owned()))
                .collect(),
            enabled_at: ts(e.enabled_at),
        }
    }
}

impl EncryptionJson {
    pub(crate) fn into_domain(
        self,
    ) -> Result<arka_domain::storage::DestinationEncryption, RepoError> {
        use arka_domain::storage::AgeRecipient;
        Ok(arka_domain::storage::DestinationEncryption {
            recipient: valid(AgeRecipient::new(self.recipient))?,
            key: valid(KeyId::new(self.key))?,
            previous: self
                .previous
                .into_iter()
                .map(|(k, r)| Ok((valid(KeyId::new(k))?, valid(AgeRecipient::new(r))?)))
                .collect::<Result<_, RepoError>>()?,
            enabled_at: parse_ts(&self.enabled_at)?,
        })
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
    DestinationQuotaChanged {
        destination_id: String,
        name: String,
        from: Option<QuotaJson>,
        to: Option<QuotaJson>,
        occurred_at: String,
    },
    DestinationQuotaExceeded {
        destination_id: String,
        name: String,
        used: u64,
        max: u64,
        occurred_at: String,
    },
    DestinationQuotaRestored {
        destination_id: String,
        name: String,
        used: u64,
        max: u64,
        occurred_at: String,
    },
    DestinationEncryptionEnabled {
        destination_id: String,
        name: String,
        key: String,
        occurred_at: String,
    },
    DestinationEncryptionDisabled {
        destination_id: String,
        name: String,
        occurred_at: String,
    },
    DestinationPasswordChanged {
        destination_id: String,
        name: String,
        with_recovery_key: bool,
        occurred_at: String,
    },
    DestinationKeyRotated {
        destination_id: String,
        name: String,
        from: String,
        to: String,
        occurred_at: String,
    },
    DestinationBandwidthChanged {
        destination_id: String,
        name: String,
        #[serde(default)]
        from: Option<BandwidthJson>,
        #[serde(default)]
        to: Option<BandwidthJson>,
        occurred_at: String,
    },
    DedupRepositoryInitialized {
        destination_id: String,
        name: String,
        repo_id: String,
        key: String,
        occurred_at: String,
    },
    DedupRepositoryPruned {
        destination_id: String,
        name: String,
        packs_deleted: u32,
        packs_repacked: u32,
        bytes_freed: u64,
        bytes_rewritten: u64,
        occurred_at: String,
    },
    DedupRepositoryDamaged {
        destination_id: String,
        name: String,
        packs: Vec<String>,
        occurred_at: String,
    },
    DestinationSpeedMeasured {
        destination_id: String,
        direction: String,
        origin: String,
        bytes: u64,
        elapsed_ms: u64,
        #[serde(default)]
        open_ms: Option<u64>,
        occurred_at: String,
    },
    DestinationTransferStarted {
        transfer_id: String,
        from: String,
        to: String,
        from_name: String,
        to_name: String,
        mode: String,
        occurred_at: String,
    },
    DestinationTransferCompleted {
        transfer_id: String,
        from: String,
        to: String,
        from_name: String,
        to_name: String,
        mode: String,
        copied: u32,
        skipped: u32,
        failed: u32,
        bytes: u64,
        occurred_at: String,
    },
    DestinationTransferFailed {
        transfer_id: String,
        from: String,
        to: String,
        from_name: String,
        to_name: String,
        culprit: String,
        resumable: bool,
        reason: String,
        occurred_at: String,
    },
    DestinationTransferCancelled {
        transfer_id: String,
        from: String,
        to: String,
        from_name: String,
        to_name: String,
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
            S::DestinationQuotaChanged {
                destination_id,
                name,
                from,
                to,
                occurred_at,
            } => Self::DestinationQuotaChanged {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                from: from.as_ref().map(QuotaJson::from),
                to: to.as_ref().map(QuotaJson::from),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationQuotaExceeded {
                destination_id,
                name,
                used,
                max,
                occurred_at,
            } => Self::DestinationQuotaExceeded {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                used: used.bytes(),
                max: max.bytes(),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationQuotaRestored {
                destination_id,
                name,
                used,
                max,
                occurred_at,
            } => Self::DestinationQuotaRestored {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                used: used.bytes(),
                max: max.bytes(),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationEncryptionEnabled {
                destination_id,
                name,
                key,
                occurred_at,
            } => Self::DestinationEncryptionEnabled {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                key: key.as_str().to_owned(),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationEncryptionDisabled {
                destination_id,
                name,
                occurred_at,
            } => Self::DestinationEncryptionDisabled {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationPasswordChanged {
                destination_id,
                name,
                with_recovery_key,
                occurred_at,
            } => Self::DestinationPasswordChanged {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                with_recovery_key: *with_recovery_key,
                occurred_at: ts(*occurred_at),
            },
            S::DestinationKeyRotated {
                destination_id,
                name,
                from,
                to,
                occurred_at,
            } => Self::DestinationKeyRotated {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                from: from.as_str().to_owned(),
                to: to.as_str().to_owned(),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationBandwidthChanged {
                destination_id,
                name,
                from,
                to,
                occurred_at,
            } => Self::DestinationBandwidthChanged {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                from: from.as_ref().map(BandwidthJson::from),
                to: to.as_ref().map(BandwidthJson::from),
                occurred_at: ts(*occurred_at),
            },
            S::DedupRepositoryInitialized {
                destination_id,
                name,
                repo_id,
                key,
                occurred_at,
            } => Self::DedupRepositoryInitialized {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                repo_id: repo_id.to_string(),
                key: key.to_hex(),
                occurred_at: ts(*occurred_at),
            },
            S::DedupRepositoryPruned {
                destination_id,
                name,
                packs_deleted,
                packs_repacked,
                bytes_freed,
                bytes_rewritten,
                occurred_at,
            } => Self::DedupRepositoryPruned {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                packs_deleted: *packs_deleted,
                packs_repacked: *packs_repacked,
                bytes_freed: bytes_freed.bytes(),
                bytes_rewritten: bytes_rewritten.bytes(),
                occurred_at: ts(*occurred_at),
            },
            S::DedupRepositoryDamaged {
                destination_id,
                name,
                packs,
                occurred_at,
            } => Self::DedupRepositoryDamaged {
                destination_id: destination_id.to_string(),
                name: name.as_str().to_owned(),
                packs: packs.iter().map(PackId::to_hex).collect(),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationSpeedMeasured {
                destination_id,
                direction,
                origin,
                bytes,
                elapsed_ms,
                open_ms,
                occurred_at,
            } => Self::DestinationSpeedMeasured {
                destination_id: destination_id.to_string(),
                direction: direction.as_str().to_owned(),
                origin: origin.as_str().to_owned(),
                bytes: bytes.bytes(),
                elapsed_ms: *elapsed_ms,
                open_ms: *open_ms,
                occurred_at: ts(*occurred_at),
            },
            S::DestinationTransferStarted {
                transfer_id,
                from,
                to,
                from_name,
                to_name,
                mode,
                occurred_at,
            } => Self::DestinationTransferStarted {
                transfer_id: transfer_id.to_string(),
                from: from.to_string(),
                to: to.to_string(),
                from_name: from_name.as_str().to_owned(),
                to_name: to_name.as_str().to_owned(),
                mode: mode.as_str().to_owned(),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationTransferCompleted {
                transfer_id,
                from,
                to,
                from_name,
                to_name,
                mode,
                copied,
                skipped,
                failed,
                bytes,
                occurred_at,
            } => Self::DestinationTransferCompleted {
                transfer_id: transfer_id.to_string(),
                from: from.to_string(),
                to: to.to_string(),
                from_name: from_name.as_str().to_owned(),
                to_name: to_name.as_str().to_owned(),
                mode: mode.as_str().to_owned(),
                copied: *copied,
                skipped: *skipped,
                failed: *failed,
                bytes: bytes.bytes(),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationTransferFailed {
                transfer_id,
                from,
                to,
                from_name,
                to_name,
                culprit,
                resumable,
                reason,
                occurred_at,
            } => Self::DestinationTransferFailed {
                transfer_id: transfer_id.to_string(),
                from: from.to_string(),
                to: to.to_string(),
                from_name: from_name.as_str().to_owned(),
                to_name: to_name.as_str().to_owned(),
                culprit: culprit.to_string(),
                resumable: *resumable,
                reason: reason.clone(),
                occurred_at: ts(*occurred_at),
            },
            S::DestinationTransferCancelled {
                transfer_id,
                from,
                to,
                from_name,
                to_name,
                occurred_at,
            } => Self::DestinationTransferCancelled {
                transfer_id: transfer_id.to_string(),
                from: from.to_string(),
                to: to.to_string(),
                from_name: from_name.as_str().to_owned(),
                to_name: to_name.as_str().to_owned(),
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
                reason: reason.code(),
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
            Self::DestinationQuotaChanged {
                destination_id,
                name: n,
                from,
                to,
                occurred_at,
            } => S::DestinationQuotaChanged {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                from: from.map(QuotaJson::into_domain).transpose()?,
                to: to.map(QuotaJson::into_domain).transpose()?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationQuotaExceeded {
                destination_id,
                name: n,
                used,
                max,
                occurred_at,
            } => S::DestinationQuotaExceeded {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                used: ByteSize::new(used),
                max: ByteSize::new(max),
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationQuotaRestored {
                destination_id,
                name: n,
                used,
                max,
                occurred_at,
            } => S::DestinationQuotaRestored {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                used: ByteSize::new(used),
                max: ByteSize::new(max),
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationEncryptionEnabled {
                destination_id,
                name: n,
                key,
                occurred_at,
            } => S::DestinationEncryptionEnabled {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                key: valid(KeyId::new(key))?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationEncryptionDisabled {
                destination_id,
                name: n,
                occurred_at,
            } => S::DestinationEncryptionDisabled {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationPasswordChanged {
                destination_id,
                name: n,
                with_recovery_key,
                occurred_at,
            } => S::DestinationPasswordChanged {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                with_recovery_key,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationKeyRotated {
                destination_id,
                name: n,
                from,
                to,
                occurred_at,
            } => S::DestinationKeyRotated {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                from: valid(KeyId::new(from))?,
                to: valid(KeyId::new(to))?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationBandwidthChanged {
                destination_id,
                name: n,
                from,
                to,
                occurred_at,
            } => S::DestinationBandwidthChanged {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                from: from.map(BandwidthJson::into_domain).transpose()?,
                to: to.map(BandwidthJson::into_domain).transpose()?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DedupRepositoryInitialized {
                destination_id,
                name: n,
                repo_id,
                key,
                occurred_at,
            } => S::DedupRepositoryInitialized {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                repo_id: parse(&repo_id)?,
                key: parse(&key)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DedupRepositoryPruned {
                destination_id,
                name: n,
                packs_deleted,
                packs_repacked,
                bytes_freed,
                bytes_rewritten,
                occurred_at,
            } => S::DedupRepositoryPruned {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                packs_deleted,
                packs_repacked,
                bytes_freed: ByteSize::new(bytes_freed),
                bytes_rewritten: ByteSize::new(bytes_rewritten),
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DedupRepositoryDamaged {
                destination_id,
                name: n,
                packs,
                occurred_at,
            } => S::DedupRepositoryDamaged {
                destination_id: parse(&destination_id)?,
                name: name(n)?,
                packs: packs.iter().map(|p| parse(p)).collect::<Result<_, _>>()?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationSpeedMeasured {
                destination_id,
                direction,
                origin,
                bytes,
                elapsed_ms,
                open_ms,
                occurred_at,
            } => S::DestinationSpeedMeasured {
                destination_id: parse(&destination_id)?,
                direction: arka_domain::storage::SpeedDirection::parse(&direction)
                    .ok_or_else(|| corrupt(format!("unknown speed direction '{direction}'")))?,
                origin: arka_domain::storage::SpeedOrigin::parse(&origin)
                    .ok_or_else(|| corrupt(format!("unknown speed origin '{origin}'")))?,
                bytes: ByteSize::new(bytes),
                elapsed_ms,
                open_ms,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationTransferStarted {
                transfer_id,
                from,
                to,
                from_name,
                to_name,
                mode,
                occurred_at,
            } => S::DestinationTransferStarted {
                transfer_id: parse(&transfer_id)?,
                from: parse(&from)?,
                to: parse(&to)?,
                from_name: name(from_name)?,
                to_name: name(to_name)?,
                mode: valid(TransferMode::parse(&mode))?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationTransferCompleted {
                transfer_id,
                from,
                to,
                from_name,
                to_name,
                mode,
                copied,
                skipped,
                failed,
                bytes,
                occurred_at,
            } => S::DestinationTransferCompleted {
                transfer_id: parse(&transfer_id)?,
                from: parse(&from)?,
                to: parse(&to)?,
                from_name: name(from_name)?,
                to_name: name(to_name)?,
                mode: valid(TransferMode::parse(&mode))?,
                copied,
                skipped,
                failed,
                bytes: ByteSize::new(bytes),
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationTransferFailed {
                transfer_id,
                from,
                to,
                from_name,
                to_name,
                culprit,
                resumable,
                reason,
                occurred_at,
            } => S::DestinationTransferFailed {
                transfer_id: parse(&transfer_id)?,
                from: parse(&from)?,
                to: parse(&to)?,
                from_name: name(from_name)?,
                to_name: name(to_name)?,
                culprit: parse(&culprit)?,
                resumable,
                reason,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::DestinationTransferCancelled {
                transfer_id,
                from,
                to,
                from_name,
                to_name,
                occurred_at,
            } => S::DestinationTransferCancelled {
                transfer_id: parse(&transfer_id)?,
                from: parse(&from)?,
                to: parse(&to)?,
                from_name: name(from_name)?,
                to_name: name(to_name)?,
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
