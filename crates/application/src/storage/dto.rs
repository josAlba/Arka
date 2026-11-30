//! Contract of the Storage context (SDD §9.2, §9.3, §14.3 "Destinos", §14.4, §15).

use arka_domain::storage::{
    Destination, DestinationKind, DestinationLocation, DestinationQuota, DestinationStatus,
    DestinationTransfer, FileSystemKind, QuotaPolicy, TransferMode, TransferScope, TransferState,
};

use super::ports::{VolumeInfo, VolumeKind};
use crate::commands::inputs::AccessInput;
use crate::dto::{AccessKindDto, LineState, timestamp};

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
    /// What a destination is (its icon in the schematic, SDD §14.3).
    DestinationKindDto {
        ThisMac,
        ExternalDisk,
        UsbStick,
        NetworkShare,
        Sftp,
        Ftp,
        S3Compatible,
        WebDav
    }
);

impl From<DestinationKind> for DestinationKindDto {
    fn from(k: DestinationKind) -> Self {
        match k {
            DestinationKind::ThisMac => Self::ThisMac,
            DestinationKind::ExternalDisk => Self::ExternalDisk,
            DestinationKind::UsbStick => Self::UsbStick,
            DestinationKind::NetworkShare => Self::NetworkShare,
            DestinationKind::Sftp => Self::Sftp,
            DestinationKind::Ftp => Self::Ftp,
            DestinationKind::S3Compatible => Self::S3Compatible,
            DestinationKind::WebDav => Self::WebDav,
        }
    }
}

impl From<DestinationKindDto> for DestinationKind {
    fn from(k: DestinationKindDto) -> Self {
        match k {
            DestinationKindDto::ThisMac => Self::ThisMac,
            DestinationKindDto::ExternalDisk => Self::ExternalDisk,
            DestinationKindDto::UsbStick => Self::UsbStick,
            DestinationKindDto::NetworkShare => Self::NetworkShare,
            DestinationKindDto::Sftp => Self::Sftp,
            DestinationKindDto::Ftp => Self::Ftp,
            DestinationKindDto::S3Compatible => Self::S3Compatible,
            DestinationKindDto::WebDav => Self::WebDav,
        }
    }
}

ipc_enum!(
    /// Who serves an S3-compatible destination (the presets of the wizard, the name next to
    /// the cloud icon; SDD §14.3, §14.4).
    S3ProviderDto {
        Aws,
        CloudflareR2,
        BackblazeB2,
        Wasabi,
        Minio,
        Other
    }
);

impl From<arka_domain::storage::S3Provider> for S3ProviderDto {
    fn from(p: arka_domain::storage::S3Provider) -> Self {
        use arka_domain::storage::S3Provider as P;
        match p {
            P::Aws => Self::Aws,
            P::CloudflareR2 => Self::CloudflareR2,
            P::BackblazeB2 => Self::BackblazeB2,
            P::Wasabi => Self::Wasabi,
            P::Minio => Self::Minio,
            P::Other => Self::Other,
        }
    }
}

impl From<S3ProviderDto> for arka_domain::storage::S3Provider {
    fn from(p: S3ProviderDto) -> Self {
        match p {
            S3ProviderDto::Aws => Self::Aws,
            S3ProviderDto::CloudflareR2 => Self::CloudflareR2,
            S3ProviderDto::BackblazeB2 => Self::BackblazeB2,
            S3ProviderDto::Wasabi => Self::Wasabi,
            S3ProviderDto::Minio => Self::Minio,
            S3ProviderDto::Other => Self::Other,
        }
    }
}

ipc_enum!(
    /// Whether the destination can be reached.
    DestinationStatusDto {
        Unknown,
        Connected,
        Disconnected,
        Unavailable
    }
);

impl From<&DestinationStatus> for DestinationStatusDto {
    fn from(s: &DestinationStatus) -> Self {
        match s {
            DestinationStatus::Unknown => Self::Unknown,
            DestinationStatus::Connected { .. } => Self::Connected,
            DestinationStatus::Disconnected { .. } => Self::Disconnected,
            DestinationStatus::Unavailable { .. } => Self::Unavailable,
        }
    }
}

ipc_enum!(
    /// The groups of cards of the Destinos screen (SDD §14.4).
    DestinationGroupDto {
        ThisMac,
        Drives,
        Network,
        Cloud
    }
);

impl DestinationGroupDto {
    #[must_use]
    pub const fn of(kind: DestinationKind) -> Self {
        match kind {
            DestinationKind::ThisMac => Self::ThisMac,
            DestinationKind::ExternalDisk | DestinationKind::UsbStick => Self::Drives,
            DestinationKind::NetworkShare
            | DestinationKind::Sftp
            | DestinationKind::Ftp
            | DestinationKind::WebDav => Self::Network,
            DestinationKind::S3Compatible => Self::Cloud,
        }
    }
}

ipc_enum!(
    /// What the OS says a volume is.
    VolumeKindDto {
        Internal,
        External,
        Removable,
        Network
    }
);

impl From<VolumeKind> for VolumeKindDto {
    fn from(k: VolumeKind) -> Self {
        match k {
            VolumeKind::Internal => Self::Internal,
            VolumeKind::External => Self::External,
            VolumeKind::Removable => Self::Removable,
            VolumeKind::Network => Self::Network,
        }
    }
}

impl VolumeKindDto {
    /// The destination kind a detected volume suggests.
    #[must_use]
    pub const fn suggested(self) -> DestinationKindDto {
        match self {
            Self::Internal | Self::External => DestinationKindDto::ExternalDisk,
            Self::Removable => DestinationKindDto::UsbStick,
            Self::Network => DestinationKindDto::NetworkShare,
        }
    }
}

ipc_struct!(
    /// A mounted volume (`DetectVolumes`): the wizard and the ghost node of the schematic.
    pub struct VolumeDto {
        pub uuid: String,
        pub name: String,
        pub mount_point: String,
        pub kind: VolumeKindDto,
        pub suggested_kind: DestinationKindDto,
        /// `apfs`, `exfat`, `fat32`, `ntfs`…
        pub file_system: String,
        pub total_bytes: u64,
        pub free_bytes: u64,
        pub read_only: bool,
        pub is_system: bool,
        /// FAT32: no file of 4 GB or more.
        pub max_file_bytes: Option<u64>,
        /// The destination that uses it, if any (`None`: an unknown volume).
        pub destination_id: Option<String>,
    }
);

impl VolumeDto {
    #[must_use]
    pub fn of(v: &VolumeInfo, destination_id: Option<String>) -> Self {
        let kind = VolumeKindDto::from(v.kind);
        Self {
            uuid: v.uuid.as_str().to_owned(),
            name: v.name.clone(),
            mount_point: v.mount_point.to_string_lossy().into_owned(),
            kind,
            suggested_kind: kind.suggested(),
            file_system: v.file_system.as_str().to_owned(),
            total_bytes: v.total.bytes(),
            free_bytes: v.free.bytes(),
            read_only: v.read_only,
            is_system: v.is_system,
            max_file_bytes: v.file_system.max_file_size(),
            destination_id,
        }
    }
}

/// Where a destination keeps its versions, as typed in the wizard.
#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(
        tag = "type",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )
)]
pub enum DestinationLocationInput {
    /// The repository of the settings (only the default destination).
    ThisMac,
    /// A folder of a mounted volume (`DetectVolumes` gives its UUID).
    Volume {
        volume_uuid: String,
        /// Relative to the root of the volume (`Arka`, `Copias/Arka`; empty = the root).
        #[cfg_attr(feature = "ipc", serde(default))]
        root: String,
        /// `smb://nas/backups`: Arka mounts the share itself.
        #[cfg_attr(feature = "ipc", serde(default))]
        share: Option<String>,
    },
    /// A folder of an SFTP or FTP server. `access` is the same form as a server access
    /// (`sftp` or `ftp`); its passwords go to the keychain.
    Remote {
        host: String,
        access: AccessInput,
        root: String,
        /// The fingerprint the user confirmed after "Probar" (`SHA256:…`).
        #[cfg_attr(feature = "ipc", serde(default))]
        host_key: Option<String>,
    },
    /// A prefix of an S3 bucket (RF-36). `endpoint`: required except for Amazon S3. The
    /// secret key goes to the keychain; `None` keeps the stored one when editing.
    S3 {
        provider: S3ProviderDto,
        #[cfg_attr(feature = "ipc", serde(default))]
        endpoint: Option<String>,
        region: String,
        bucket: String,
        /// Folder inside the bucket (`arka`, `copias/arka`; empty = the bucket root).
        #[cfg_attr(feature = "ipc", serde(default))]
        prefix: String,
        /// `https://endpoint/bucket/key` (MinIO) instead of `https://bucket.endpoint/key`.
        #[cfg_attr(feature = "ipc", serde(default))]
        path_style: bool,
        access_key: String,
        #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
        secret_key: Option<secrecy::SecretString>,
    },
    /// A folder of a WebDAV collection (Nextcloud, ownCloud, a NAS). The password goes to
    /// the keychain; `None` keeps the stored one when editing.
    WebDav {
        url: String,
        #[cfg_attr(feature = "ipc", serde(default))]
        root: String,
        user: String,
        #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
        password: Option<secrecy::SecretString>,
    },
}

ipc_struct!(
    /// Where a destination keeps its versions, as shown.
    pub struct DestinationLocationDto {
        /// `thisMac` | `volume` | `remote`.
        pub kind: String,
        /// Volumes: the UUID of the volume.
        pub volume_uuid: Option<String>,
        /// Folder inside the volume or the server.
        pub root: String,
        pub share: Option<String>,
        pub host: Option<String>,
        pub port: Option<u16>,
        pub user: Option<String>,
        /// `sftp` | `ftp`.
        pub access: Option<AccessKindDto>,
        /// FTP without TLS: an open padlock in transit.
        pub plain_ftp: bool,
        /// S3: who serves it, its endpoint (`None`: Amazon S3 by region), region, bucket
        /// and addressing. `user` is the access key id; `root` the prefix.
        pub provider: Option<S3ProviderDto>,
        pub endpoint: Option<String>,
        pub region: Option<String>,
        pub bucket: Option<String>,
        pub path_style: bool,
        /// WebDAV: the collection URL (`root` is the folder inside it).
        pub url: Option<String>,
    }
);

impl DestinationLocationDto {
    /// A short text of where it is (`sftp://host/root`, the folder of a volume).
    #[must_use]
    pub fn describe(&self) -> String {
        match (&self.host, self.access) {
            (Some(host), Some(access)) => {
                let scheme = match access {
                    AccessKindDto::Ftp => "ftp",
                    _ => "sftp",
                };
                format!("{scheme}://{host}{}", self.root)
            }
            _ if self.kind == "thisMac" => "~/ArkaBackups".to_owned(),
            _ if self.kind == "s3" => {
                let bucket = self.bucket.as_deref().unwrap_or_default();
                if self.root.is_empty() {
                    format!("s3://{bucket}")
                } else {
                    format!("s3://{bucket}/{}", self.root)
                }
            }
            _ if self.kind == "webDav" => {
                let url = self.url.as_deref().unwrap_or_default();
                if self.root.is_empty() {
                    url.to_owned()
                } else {
                    format!("{url}/{}", self.root)
                }
            }
            _ => self.root.clone(),
        }
    }

    #[must_use]
    pub fn of(location: &DestinationLocation) -> Self {
        use arka_domain::inventory::{Access, FtpSecurity};
        let empty = Self {
            kind: location.as_str().to_owned(),
            volume_uuid: None,
            root: String::new(),
            share: None,
            host: None,
            port: None,
            user: None,
            access: None,
            plain_ftp: false,
            provider: None,
            endpoint: None,
            region: None,
            bucket: None,
            path_style: false,
            url: None,
        };
        match location {
            DestinationLocation::ThisMac => empty,
            DestinationLocation::Volume {
                volume,
                root,
                share,
            } => Self {
                volume_uuid: Some(volume.as_str().to_owned()),
                root: root.as_str().to_owned(),
                share: share.as_ref().map(|s| s.as_str().to_owned()),
                ..empty
            },
            DestinationLocation::Remote { host, access, root } => {
                let user = match access {
                    Access::Sftp { user, .. } | Access::Ftp { user, .. } => {
                        Some(user.as_str().to_owned())
                    }
                    _ => None,
                };
                Self {
                    root: root.as_str().to_owned(),
                    host: Some(host.to_string()),
                    port: access.port().map(|p| p.get()),
                    user,
                    access: Some(access.kind().into()),
                    plain_ftp: matches!(
                        access,
                        Access::Ftp {
                            security: FtpSecurity::Plain,
                            ..
                        }
                    ),
                    ..empty
                }
            }
            DestinationLocation::S3 {
                provider,
                endpoint,
                region,
                bucket,
                prefix,
                path_style,
                access_key,
                ..
            } => Self {
                root: prefix.as_str().to_owned(),
                user: Some(access_key.as_str().to_owned()),
                host: endpoint.as_ref().map(|e| e.host().to_owned()),
                provider: Some((*provider).into()),
                endpoint: endpoint.as_ref().map(ToString::to_string),
                region: Some(region.as_str().to_owned()),
                bucket: Some(bucket.as_str().to_owned()),
                path_style: *path_style,
                ..empty
            },
            DestinationLocation::WebDav {
                url, root, user, ..
            } => Self {
                root: root.as_str().to_owned(),
                user: Some(user.as_str().to_owned()),
                host: Some(url.host().to_owned()),
                url: Some(url.to_string()),
                ..empty
            },
        }
    }
}

ipc_struct!(
    /// A destination card (Destinos screen) and a node of the fourth column of the
    /// schematic (`ListDestinations`, `GetSchematic`).
    pub struct DestinationDto {
        pub id: String,
        pub name: String,
        pub kind: DestinationKindDto,
        pub group: DestinationGroupDto,
        pub location: DestinationLocationDto,
        pub status: DestinationStatusDto,
        /// Since when it is connected or disconnected.
        pub status_since: Option<String>,
        /// Why it cannot be used (`unavailable`).
        pub status_reason: Option<String>,
        pub enabled: bool,
        pub is_default: bool,
        /// At-rest padlock (SDD §16.1).
        pub encrypted: bool,
        /// Last measure (`rm_space`): `None` if never measured.
        pub total_bytes: Option<u64>,
        pub free_bytes: Option<u64>,
        /// `unknown` | `ok` | `low` | `critical`.
        pub space_level: String,
        /// Bytes of the available copies kept here.
        pub used_by_arka: u64,
        pub versions: u32,
        pub pending: u32,
        pub failed: u32,
        pub last_delivery_at: Option<String>,
        /// Plans that use it (as primary or copy).
        pub plans: u32,
        /// Plans whose primary it is.
        pub primary_of: u32,
        /// The line Mac → destination (SDD §14.3): same states as the resource lines.
        pub line_state: LineState,
        /// `apfs`, `fat32`… for volumes, when mounted.
        pub file_system: Option<String>,
        /// The volume is mounted now (volumes) or answered the last check (remote).
        pub mounted: bool,
        /// The maximum space Arka may use here (SDD §6.11.3).
        pub quota: Option<DestinationQuotaDto>,
        /// The copies are over the quota (or the last copy did not fit with `stopAndWarn`).
        pub quota_exceeded: bool,
        /// A transfer from or to this destination is queued or running (SDD §6.11.2).
        pub transfer_id: Option<String>,
        /// Encryption of the copies (SDD §16.1): only public data and the state of this
        /// session.
        pub encryption: Option<DestinationEncryptionDto>,
        /// Measured speed and reliability (SDD §6.11.1).
        pub speed: DestinationSpeedDto,
    }
);

ipc_struct!(
    /// How a destination encrypts its copies (SDD §16.1).
    pub struct DestinationEncryptionDto {
        /// Id of the current key (`clave ab12…` in the panel).
        pub key_id: String,
        /// The public key (`age1…`, not a secret).
        pub recipient: String,
        pub enabled_at: String,
        /// Older keys still kept for the older copies (rotations).
        pub previous_keys: u32,
        /// Unlocked in this session (encrypted copies can be opened now).
        pub unlocked: bool,
        /// The password is remembered in the keychain.
        pub remembered: bool,
    }
);

ipc_enum!(
    /// Level of the measured write speed (SDD §6.11.1).
    SpeedTierDto {
        Turtle,
        Slow,
        Normal,
        Fast,
        Lightning
    }
);

impl From<arka_domain::storage::SpeedTier> for SpeedTierDto {
    fn from(t: arka_domain::storage::SpeedTier) -> Self {
        use arka_domain::storage::SpeedTier as T;
        match t {
            T::Turtle => Self::Turtle,
            T::Slow => Self::Slow,
            T::Normal => Self::Normal,
            T::Fast => Self::Fast,
            T::Lightning => Self::Lightning,
        }
    }
}

ipc_struct!(
    /// Speed and reliability of a destination (SDD §6.11.1). Rates in bytes per second,
    /// shares in per mille. `tier: None`: "Sin medir".
    pub struct DestinationSpeedDto {
        pub tier: Option<SpeedTierDto>,
        pub write_bps: Option<u64>,
        pub read_bps: Option<u64>,
        pub open_ms: Option<u64>,
        /// Transfers behind the write median.
        pub samples: u32,
        pub measured_at: Option<String>,
        /// Share of the last 30 days it was connected.
        pub availability_permille: Option<u32>,
        /// Share of the deliveries of the last 30 days that worked.
        pub success_permille: Option<u32>,
        /// "Más lento de lo habitual".
        pub degraded: bool,
    }
);

impl DestinationSpeedDto {
    /// Not measured yet.
    #[must_use]
    pub const fn unmeasured() -> Self {
        Self {
            tier: None,
            write_bps: None,
            read_bps: None,
            open_ms: None,
            samples: 0,
            measured_at: None,
            availability_permille: None,
            success_permille: None,
            degraded: false,
        }
    }
}

ipc_struct!(
    /// The estimate and recommendation of one destination (`GetDestinationAdvice`).
    pub struct DestinationEstimateDto {
        pub destination_id: String,
        /// `0..=100` (availability, speed and room).
        pub score: u32,
        /// "~4 min por copia aquí" (`None` when the size of the next copy is unknown).
        pub copy_seconds: Option<u64>,
        /// Without measures the speed is a rough one by kind.
        pub approximate: bool,
        /// How long its pending copies take.
        pub pending_seconds: Option<u64>,
        /// "Tortuga": a primary here makes copies slow.
        pub slow_primary: bool,
        /// Connected less than 90 % of the time.
        pub unreliable_primary: bool,
    }
);

ipc_struct!(
    /// What the wizards suggest (SDD §6.11.1).
    pub struct DestinationAdviceDto {
        pub next_copy_bytes: Option<u64>,
        pub recommended_primary: Option<String>,
        pub recommended_offsite: Option<String>,
        pub destinations: Vec<DestinationEstimateDto>,
    }
);

ipc_struct!(
    /// Where the copies of an Arka are (`DetectRecoverySources`, SDD §16.2).
    pub struct RecoverySourceDto {
        /// Stable key of the row.
        pub key: String,
        /// Already a destination of this Arka.
        pub destination_id: Option<String>,
        /// A volume with a repository: its UUID and folder.
        pub volume_uuid: Option<String>,
        pub root: Option<String>,
        pub name: String,
        pub path: String,
        pub kind: DestinationKindDto,
        pub encrypted: bool,
        pub has_config: bool,
        pub connected: bool,
    }
);

ipc_struct!(
    /// What a source holds (`GetRecoverySnapshot`): the configuration to import (with the
    /// passwords of the servers when the destination encrypts) and its versions.
    pub struct RecoverySnapshotDto {
        pub destination_id: String,
        pub encrypted: bool,
        /// The configuration snapshot (`None`: the destination has none).
        pub xml: Option<String>,
        /// The password of its secrets (`PreviewImport` / `ImportConfig`): random, only valid
        /// for this file.
        pub secrets_password: Option<String>,
        /// Versions described by `.arka/catalog.json`.
        pub versions: u32,
        pub last_copy_at: Option<String>,
        /// The sealed snapshot has no MAC (written by an Arka before 0.3.2, or before this
        /// installation had the identity): it is accepted, but nothing proves it was not
        /// replaced. Always `false` for a destination in clear.
        pub unauthenticated: bool,
    }
);

ipc_struct!(
    /// A new recovery key for the recovery sheet (`PrepareDestinationEncryption`).
    pub struct RecoveryKeyDto {
        /// 24 words.
        pub words: Vec<String>,
        pub min_password_chars: u32,
        pub min_password_strength: u8,
    }
);

ipc_enum!(
    /// What happens when the copies reach the maximum space (SDD §6.11.3).
    QuotaPolicyDto {
        FreeOldest,
        StopAndWarn
    }
);

impl From<QuotaPolicy> for QuotaPolicyDto {
    fn from(p: QuotaPolicy) -> Self {
        match p {
            QuotaPolicy::FreeOldest => Self::FreeOldest,
            QuotaPolicy::StopAndWarn => Self::StopAndWarn,
        }
    }
}

impl From<QuotaPolicyDto> for QuotaPolicy {
    fn from(p: QuotaPolicyDto) -> Self {
        match p {
            QuotaPolicyDto::FreeOldest => Self::FreeOldest,
            QuotaPolicyDto::StopAndWarn => Self::StopAndWarn,
        }
    }
}

ipc_struct!(
    /// The maximum space of a destination (in and out of the IPC).
    pub struct DestinationQuotaDto {
        pub max_bytes: u64,
        pub when_full: QuotaPolicyDto,
        pub warn_at_percent: u8,
    }
);

impl DestinationQuotaDto {
    #[must_use]
    pub fn of(q: &DestinationQuota) -> Self {
        Self {
            max_bytes: q.max().bytes(),
            when_full: q.when_full().into(),
            warn_at_percent: q.warn_at_percent(),
        }
    }

    /// The value object (validated).
    pub fn parse(&self) -> Result<DestinationQuota, arka_domain::DomainError> {
        DestinationQuota::new(
            arka_domain::shared::ByteSize::new(self.max_bytes),
            self.when_full.into(),
            self.warn_at_percent,
        )
    }
}

ipc_struct!(
    /// What a plan keeps in a destination with a maximum space (`PreviewDestinationQuota`).
    pub struct QuotaPlanDto {
        pub plan_id: String,
        pub plan_name: String,
        /// Average size of its copies here (the estimate of the next one is ×1.2).
        pub average_bytes: u64,
        /// How many versions of it fit in the maximum ("caben ~38 versiones de shop").
        pub fits_versions: u32,
        /// Its next version fits (with `stopAndWarn`, in what is left).
        pub next_fits: bool,
    }
);

ipc_struct!(
    /// A version listed by a preview (freed by the quota, too large for the new destination).
    pub struct TransferVersionDto {
        pub version_id: String,
        pub plan_id: String,
        pub plan_name: String,
        pub created_at: String,
        pub bytes: u64,
    }
);

ipc_struct!(
    /// The editor of the maximum space (`PreviewDestinationQuota`, SDD §6.11.3).
    pub struct QuotaPreviewDto {
        pub used_bytes: u64,
        pub max_bytes: u64,
        /// The disk itself (last measure).
        pub total_bytes: Option<u64>,
        pub free_bytes: Option<u64>,
        /// `freeOldest`: the copies that would be freed now.
        pub would_free: Vec<TransferVersionDto>,
        pub freed_bytes: u64,
        /// Still over the maximum after freeing what the safeguards allow.
        pub exceeded_after: bool,
        /// `stopAndWarn`: plans that could not store their next version here.
        pub blocked_plans: Vec<QuotaPlanDto>,
        /// Every plan with copies here.
        pub plans: Vec<QuotaPlanDto>,
    }
);

ipc_enum!(
    /// Move or copy (SDD §6.11.2).
    TransferModeDto { Move, Copy }
);

impl From<TransferMode> for TransferModeDto {
    fn from(m: TransferMode) -> Self {
        match m {
            TransferMode::Move => Self::Move,
            TransferMode::Copy => Self::Copy,
        }
    }
}

impl From<TransferModeDto> for TransferMode {
    fn from(m: TransferModeDto) -> Self {
        match m {
            TransferModeDto::Move => Self::Move,
            TransferModeDto::Copy => Self::Copy,
        }
    }
}

ipc_enum!(
    /// The state of a transfer.
    TransferStateDto {
        Queued,
        Copying,
        Retargeting,
        Cleaning,
        Succeeded,
        Failed,
        Cancelled
    }
);

impl From<&TransferState> for TransferStateDto {
    fn from(s: &TransferState) -> Self {
        match s {
            TransferState::Queued => Self::Queued,
            TransferState::Copying => Self::Copying,
            TransferState::Retargeting => Self::Retargeting,
            TransferState::Cleaning => Self::Cleaning,
            TransferState::Succeeded => Self::Succeeded,
            TransferState::Failed { .. } => Self::Failed,
            TransferState::Cancelled => Self::Cancelled,
        }
    }
}

ipc_struct!(
    /// A transfer between destinations (`GetDestinationTransfer`, `ListDestinationTransfers`).
    pub struct DestinationTransferDto {
        pub id: String,
        pub from_id: String,
        pub from_name: String,
        pub to_id: String,
        pub to_name: String,
        pub mode: TransferModeDto,
        /// `None`: every plan.
        pub plan_ids: Option<Vec<String>>,
        pub retarget_plans: bool,
        pub remove_source: bool,
        pub state: TransferStateDto,
        /// A failure that "Reanudar" continues.
        pub resumable: bool,
        pub reason: Option<String>,
        pub versions_total: u32,
        pub copied: u32,
        pub already_present: u32,
        pub too_large: u32,
        pub failed: u32,
        pub released: u32,
        pub bytes_total: u64,
        pub bytes_done: u64,
        pub created_at: String,
        pub finished_at: Option<String>,
    }
);

impl DestinationTransferDto {
    #[must_use]
    pub fn of(t: &DestinationTransfer) -> Self {
        let p = t.progress();
        let (resumable, reason) = match t.state() {
            TransferState::Failed { resumable, reason } => (*resumable, Some(reason.clone())),
            _ => (false, None),
        };
        Self {
            id: t.id().to_string(),
            from_id: t.from().to_string(),
            from_name: t.from_name().as_str().to_owned(),
            to_id: t.to().to_string(),
            to_name: t.to_name().as_str().to_owned(),
            mode: t.mode().into(),
            plan_ids: match t.scope() {
                TransferScope::All => None,
                TransferScope::Plans(p) => Some(p.iter().map(ToString::to_string).collect()),
            },
            retarget_plans: t.retarget_plans(),
            remove_source: t.remove_source(),
            state: t.state().into(),
            resumable,
            reason,
            versions_total: p.versions_total,
            copied: p.copied,
            already_present: p.already_present,
            too_large: p.too_large,
            failed: p.failed,
            released: p.released,
            bytes_total: p.bytes_total.bytes(),
            bytes_done: p.bytes_done.bytes(),
            created_at: timestamp(t.created_at()),
            finished_at: t.finished_at().map(timestamp),
        }
    }
}

ipc_struct!(
    /// A transfer in flight (`transfer://progress`, ≤ 10 Hz): the dock entry.
    pub struct TransferProgressDto {
        pub transfer_id: String,
        pub from_id: String,
        pub to_id: String,
        pub state: TransferStateDto,
        pub versions_done: u32,
        pub versions_total: u32,
        pub bytes_done: u64,
        pub bytes_total: u64,
        pub throughput_bps: u64,
        pub eta_s: Option<u64>,
        /// The file being copied.
        pub current: Option<String>,
        /// The bandwidth limit slowing it down now (SDD §10.17), in bytes per second.
        pub limit_bps: Option<u64>,
    }
);

ipc_struct!(
    /// What a transfer changes in a plan (`PreviewDestinationTransfer`).
    pub struct TransferPlanChangeDto {
        pub plan_id: String,
        pub plan_name: String,
        pub server_name: String,
        /// The role of the source in the plan: `primary` | `copy` | `none` (copies left by an
        /// older configuration).
        pub role: String,
        /// `replace` (the new one takes its place), `promote` (the new one, already a copy,
        /// becomes the primary), `merge` (the new one was already there: the source goes) or
        /// `keep` (the plan is not changed).
        pub change: String,
        pub versions: u32,
        pub bytes: u64,
    }
);

ipc_struct!(
    /// The summary of the transfer wizard (`PreviewDestinationTransfer`, SDD §6.11.2).
    pub struct TransferPreviewDto {
        pub from_id: String,
        pub from_name: String,
        pub from_connected: bool,
        pub to_id: String,
        pub to_name: String,
        pub to_connected: bool,
        /// Both are the same place (same volume and folder, same server and path): refused.
        pub same_location: bool,
        /// Another transfer uses one of them.
        pub busy: bool,
        /// Versions to copy and their bytes.
        pub versions: u32,
        pub bytes: u64,
        /// Already in the new destination with the same SHA-256 (skipped).
        pub already_present: u32,
        pub already_present_bytes: u64,
        /// Too large for the file system of the new destination (FAT32): skipped and, when
        /// moving, kept in the source.
        pub too_large: Vec<TransferVersionDto>,
        /// Free space of the new destination (last measure), and what is left of its maximum.
        pub free_bytes: Option<u64>,
        pub quota_left_bytes: Option<u64>,
        pub fits: bool,
        /// Estimated duration (no speed is measured yet: an approximation by kind).
        pub estimated_seconds: u64,
        pub estimate_approximate: bool,
        pub plans: Vec<TransferPlanChangeDto>,
        /// the copies would leave an encrypted destination in clear.
        pub decrypts: bool,
        /// Some copies are decrypted and encrypted again (another key) or encrypted for the
        /// first time.
        pub reencrypts: bool,
        /// The source must be unlocked first (`UnlockDestination`).
        pub needs_unlock: bool,
    }
);

ipc_struct!(
    /// What a plan keeps in a destination (detail panel).
    pub struct DestinationPlanUsageDto {
        pub plan_id: String,
        pub plan_name: String,
        pub server_name: String,
        pub role: String,
        pub versions: u32,
        pub bytes: u64,
        pub pending: u32,
        pub retention_label: String,
    }
);

ipc_struct!(
    /// A copy waiting for its destination.
    pub struct PendingCopyDto {
        pub version_id: String,
        pub plan_id: String,
        pub plan_name: String,
        pub created_at: String,
        pub pending_since: Option<String>,
        pub bytes: u64,
        /// `pending` | `failed`.
        pub state: String,
        pub message: Option<String>,
    }
);

ipc_struct!(
    /// The side panel of a destination (`GetDestinationDetail`).
    pub struct DestinationDetailDto {
        pub destination: DestinationDto,
        pub plans: Vec<DestinationPlanUsageDto>,
        pub pending: Vec<PendingCopyDto>,
        /// The detected volume while it is mounted.
        pub volume: Option<VolumeDto>,
    }
);

ipc_struct!(
    /// The result of `TestDestination` ("Probar").
    pub struct DestinationTestDto {
        pub ok: bool,
        /// Stable code when it failed (`unavailable`, `readOnly`, `auth`…).
        pub code: Option<String>,
        pub message: Option<String>,
        pub total_bytes: Option<u64>,
        pub free_bytes: Option<u64>,
        pub file_system: Option<String>,
        /// FAT32: the largest file it can hold.
        pub max_file_bytes: Option<u64>,
        pub latency_ms: Option<u64>,
        /// The SSH host key (or FTPS certificate) presented and not trusted yet: confirm it
        /// with `TrustDestinationHostKey` (or send it as `hostKey` when adding a draft).
        pub host_key: Option<String>,
        /// The quick measure (`measure: true`, SDD §6.11.1): write and read speed in bytes
        /// per second of a temporary file (always deleted).
        pub write_bps: Option<u64>,
        pub read_bps: Option<u64>,
        /// `None` without a measure.
        pub speed_tier: Option<SpeedTierDto>,
    }
);

ipc_struct!(
    /// A folder while choosing the root of a destination (`BrowseDestination`).
    pub struct DestinationEntryDto {
        pub name: String,
        pub path: String,
        pub is_dir: bool,
        pub size: Option<u64>,
        /// The folder already holds an Arka repository (`.arka-repository.json`).
        pub is_repository: bool,
    }
);

ipc_struct!(
    /// The listing of a folder of a destination.
    pub struct DestinationListingDto {
        pub path: String,
        pub entries: Vec<DestinationEntryDto>,
    }
);

ipc_struct!(
    /// What `EjectDestination` did.
    pub struct EjectReportDto {
        pub ejected: bool,
        /// Deliveries it waited for.
        pub waited_writes: bool,
        pub message: Option<String>,
    }
);

ipc_struct!(
    /// What `MoveDestinationRoot` moved.
    pub struct MoveRootReportDto {
        pub moved_files: u32,
        pub moved_bytes: u64,
    }
);

ipc_struct!(
    /// What `DeliverPendingCopies` started.
    pub struct DeliveryRequestDto {
        /// Copies waiting in the destinations asked for.
        pub pending: u32,
        /// Destinations that are not connected now (the copies wait for them).
        pub disconnected: u32,
    }
);

ipc_struct!(
    /// One delivery of the synchronizer in flight (`destination://progress`, ≤ 10 Hz).
    pub struct DeliveryProgressDto {
        pub destination_id: String,
        pub version_id: String,
        pub plan_id: String,
        pub bytes_done: u64,
        pub bytes_total: Option<u64>,
        /// Copies of this destination left, this one included.
        pub remaining: u32,
        pub throughput_bps: u64,
        /// The bandwidth limit slowing it down now (SDD §10.17), in bytes per second.
        pub limit_bps: Option<u64>,
    }
);

ipc_struct!(
    /// The copy of a version in a destination (Registro, SDD §8.1).
    pub struct VersionCopyDto {
        pub destination_id: String,
        pub destination_name: String,
        pub kind: DestinationKindDto,
        /// `primary` | `copy`.
        pub role: String,
        /// `pending` | `available` | `missing` | `corrupt` | `failed` | `deleted`.
        pub state: String,
        pub stored_bytes: Option<u64>,
        pub stored_at: Option<String>,
        pub pending_since: Option<String>,
        pub message: Option<String>,
        /// At-rest padlock (SDD §16.1).
        pub encrypted: bool,
        /// Absolute path when the copy is on a volume of this computer ("Mostrar en Finder").
        pub local_path: Option<String>,
    }
);

ipc_struct!(
    /// The folder of a volume chosen as a source (`LocateVolume`, SDD §6.3.1).
    pub struct VolumeLocationDto {
        /// `None`: the folder is on the system disk (not removable).
        pub volume: Option<VolumeDto>,
        pub relative_root: String,
        /// The volume is removable or external (offer «Al conectarlo»).
        pub removable: bool,
    }
);

/// Builds the card of a destination from the aggregate (no measures): used when the read
/// model does not have it yet.
#[must_use]
pub fn bare_destination(d: &Destination) -> DestinationDto {
    let (since, reason) = match d.status() {
        DestinationStatus::Unavailable { reason, since } => {
            (Some(timestamp(*since)), Some(reason.clone()))
        }
        other => (other.since().map(timestamp), None),
    };
    DestinationDto {
        id: d.id().to_string(),
        name: d.name().as_str().to_owned(),
        kind: d.kind().into(),
        group: DestinationGroupDto::of(d.kind()),
        location: DestinationLocationDto::of(d.location()),
        status: d.status().into(),
        status_since: since,
        status_reason: reason,
        enabled: d.is_enabled(),
        is_default: d.is_default(),
        encrypted: d.encryption().is_some(),
        total_bytes: None,
        free_bytes: None,
        space_level: "unknown".into(),
        used_by_arka: 0,
        versions: 0,
        pending: 0,
        failed: 0,
        last_delivery_at: None,
        plans: 0,
        primary_of: 0,
        line_state: if d.status().is_connected() {
            LineState::Healthy
        } else {
            LineState::Pending
        },
        file_system: None,
        mounted: d.status().is_connected(),
        quota: d.quota().map(DestinationQuotaDto::of),
        quota_exceeded: d.is_quota_exceeded(),
        transfer_id: None,
        encryption: d.encryption().map(|e| DestinationEncryptionDto {
            key_id: e.key.as_str().to_owned(),
            recipient: e.recipient.as_str().to_owned(),
            enabled_at: timestamp(e.enabled_at),
            previous_keys: u32::try_from(e.previous.len()).unwrap_or(u32::MAX),
            unlocked: false,
            remembered: false,
        }),
        speed: DestinationSpeedDto::unmeasured(),
    }
}

/// `fat32` → the max file size (FAT32 4 GB limit).
#[must_use]
pub fn max_file_of(file_system: &str) -> Option<u64> {
    FileSystemKind::detect(file_system).max_file_size()
}

ipc_struct!(
    /// The share of a plan in a deduplicated repository (`GetDedupRepository`).
    pub struct DedupPlanSpaceDto {
        pub plan_id: String,
        pub plan_name: String,
        /// Its share of the physical space: each chunk divided by the plans that use it,
        /// plus its trees (`None`: the repository cannot be read now).
        pub attributed_bytes: Option<u64>,
        /// What its versions here would take without deduplicating.
        pub logical_bytes: u64,
        pub versions: u32,
    }
);

ipc_struct!(
    /// The deduplicated repository of a destination (`GetDedupRepository`, SDD §14.4), when the
    /// registry says it keeps incremental versions:
    /// "Ocupa 310 GB · guarda 4,1 TB de versiones · ahorro ×13 · 3,2 GB pendientes de
    /// compactar".
    pub struct DedupRepositoryDto {
        /// What the repository really takes (every chunk once, plus the trees). `None`: it
        /// cannot be read now (disconnected, locked or damaged): the registry still says what
        /// it keeps, and "Compactar" and "Reparar" stay at hand.
        pub physical_bytes: Option<u64>,
        /// The sum of the logical sizes of the incremental versions it keeps.
        pub logical_bytes: u64,
        /// Chunks no version uses: what "Compactar ahora" would free (`None`: not read now).
        pub garbage_bytes: Option<u64>,
        /// Incremental versions available in it.
        pub versions: u32,
        /// Per plan, the largest share first.
        pub plans: Vec<DedupPlanSpaceDto>,
    }
);
