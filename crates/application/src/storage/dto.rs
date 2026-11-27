//! Contract of the Storage context (SDD §9.2, §9.3, §14.3 "Destinos", §14.4, §15).

use arka_domain::storage::{
    Destination, DestinationKind, DestinationLocation, DestinationStatus, FileSystemKind,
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
        Ftp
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
            DestinationKind::NetworkShare | DestinationKind::Sftp | DestinationKind::Ftp => {
                Self::Network
            }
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
    }
);

impl DestinationLocationDto {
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
        /// At-rest padlock (wave 2B-crypt fills it; always `false` until then).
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
        /// At-rest padlock (2B-crypt).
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
    }
}

/// `fat32` → the max file size (FAT32 4 GB limit).
#[must_use]
pub fn max_file_of(file_system: &str) -> Option<u64> {
    FileSystemKind::detect(file_system).max_file_size()
}
