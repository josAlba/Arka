//! Kinds and locations of the destinations (SDD §6.11, ADR-011 §1).

use std::fmt;

use super::{RelativePath, ShareUrl, VolumeUuid};
use crate::inventory::{Access, AccessKind, Host};
use crate::shared::DomainError;
use crate::tasks::RemotePath;

/// What a destination is. Volumes are file systems mounted on this computer; the others are
/// reached through the network. (S3-compatible, WebDAV and the OAuth clouds arrive in roadmap
/// phases 3 and 4.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DestinationKind {
    /// The repository folder of this computer (`~/ArkaBackups`, from the settings).
    ThisMac,
    ExternalDisk,
    UsbStick,
    /// A NAS mounted as a volume (SMB/NFS/AFP).
    NetworkShare,
    Sftp,
    Ftp,
}

/// Volumes or remote destinations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DestinationFamily {
    Volume,
    Remote,
}

impl DestinationKind {
    pub const ALL: [Self; 6] = [
        Self::ThisMac,
        Self::ExternalDisk,
        Self::UsbStick,
        Self::NetworkShare,
        Self::Sftp,
        Self::Ftp,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ThisMac => "thisMac",
            Self::ExternalDisk => "externalDisk",
            Self::UsbStick => "usbStick",
            Self::NetworkShare => "networkShare",
            Self::Sftp => "sftp",
            Self::Ftp => "ftp",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        Self::ALL
            .into_iter()
            .find(|k| k.as_str() == raw)
            .ok_or_else(|| DomainError::invalid("destination_kind", format!("unknown '{raw}'")))
    }

    #[must_use]
    pub const fn family(self) -> DestinationFamily {
        match self {
            Self::ThisMac | Self::ExternalDisk | Self::UsbStick | Self::NetworkShare => {
                DestinationFamily::Volume
            }
            Self::Sftp | Self::Ftp => DestinationFamily::Remote,
        }
    }

    /// A volume the user plugs and unplugs (pen drive, external disk): being disconnected is
    /// normal, not an alert (SDD §10.10).
    #[must_use]
    pub const fn is_removable(self) -> bool {
        matches!(self, Self::UsbStick | Self::ExternalDisk)
    }

    #[must_use]
    pub const fn is_remote(self) -> bool {
        matches!(self.family(), DestinationFamily::Remote)
    }
}

impl fmt::Display for DestinationKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where a destination keeps its repository (SDD §12.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DestinationLocation {
    /// The repository root of the settings (`repository_root`): the default destination.
    ThisMac,
    /// A folder of a volume, identified by the UUID of the volume and a path relative to its
    /// root (never by `/Volumes/<name>`). `share`: the URL Arka mounts a NAS with.
    Volume {
        volume: VolumeUuid,
        root: RelativePath,
        share: Option<ShareUrl>,
    },
    /// A folder of an SFTP or FTP server. `access` keeps the configuration of the protocol
    /// (port, user, `SecretRef`s, TOFU fingerprints), exactly like a server access.
    Remote {
        host: Host,
        access: Access,
        root: RemotePath,
    },
}

impl DestinationLocation {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::ThisMac => "thisMac",
            Self::Volume { .. } => "volume",
            Self::Remote { .. } => "remote",
        }
    }

    /// The volume of a volume location.
    #[must_use]
    pub const fn volume(&self) -> Option<&VolumeUuid> {
        match self {
            Self::Volume { volume, .. } => Some(volume),
            _ => None,
        }
    }

    /// Checks that `kind` and the location fit: `ThisMac` ↔ `ThisMac`, the other volumes ↔
    /// `Volume`, `Sftp` ↔ an SFTP access, `Ftp` ↔ an FTP access.
    pub fn check_kind(&self, kind: DestinationKind) -> Result<(), DomainError> {
        let ok = match (kind, self) {
            (DestinationKind::ThisMac, Self::ThisMac) => true,
            (
                DestinationKind::ExternalDisk
                | DestinationKind::UsbStick
                | DestinationKind::NetworkShare,
                Self::Volume { .. },
            ) => true,
            (DestinationKind::Sftp, Self::Remote { access, .. }) => {
                access.kind() == AccessKind::Sftp
            }
            (DestinationKind::Ftp, Self::Remote { access, .. }) => access.kind() == AccessKind::Ftp,
            _ => false,
        };
        if ok {
            Ok(())
        } else {
            Err(DomainError::DestinationKindMismatch {
                kind: kind.as_str(),
                location: match self {
                    Self::Remote { access, .. } => access.kind().as_str(),
                    other => other.as_str(),
                },
            })
        }
    }
}
