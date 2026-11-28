//! Kinds and locations of the destinations (SDD §6.11, ADR-011 §1).

use std::fmt;

use super::{
    AccessKeyId, BucketName, HttpsUrl, RelativePath, S3Provider, S3Region, ShareUrl, VolumeUuid,
};
use crate::inventory::{Access, AccessKind, Host, SecretRef, Username};
use crate::shared::DomainError;
use crate::tasks::RemotePath;

/// What a destination is. Volumes are file systems mounted on this computer; the others are
/// reached through the network: SFTP and FTP servers, S3-compatible object storage and WebDAV
/// (roadmap phase 3). (The OAuth clouds arrive in roadmap phase 4.)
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
    /// S3-compatible object storage (Amazon S3, Cloudflare R2, Backblaze B2, Wasabi, MinIO…):
    /// the provider lives in the location.
    S3Compatible,
    /// A WebDAV collection (Nextcloud, ownCloud, a NAS…).
    WebDav,
}

/// Volumes or remote destinations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DestinationFamily {
    Volume,
    Remote,
}

impl DestinationKind {
    pub const ALL: [Self; 8] = [
        Self::ThisMac,
        Self::ExternalDisk,
        Self::UsbStick,
        Self::NetworkShare,
        Self::Sftp,
        Self::Ftp,
        Self::S3Compatible,
        Self::WebDav,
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
            Self::S3Compatible => "s3Compatible",
            Self::WebDav => "webDav",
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
            Self::Sftp | Self::Ftp | Self::S3Compatible | Self::WebDav => DestinationFamily::Remote,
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
    /// A prefix of an S3 bucket (SDD §6.11, RF-36). `endpoint`: `None` only for Amazon S3
    /// (derived from the region). `path_style`: `https://endpoint/bucket/key` instead of
    /// `https://bucket.endpoint/key` (MinIO, buckets with dots). The secret access key lives
    /// in the keychain (`secret`).
    S3 {
        provider: S3Provider,
        endpoint: Option<HttpsUrl>,
        region: S3Region,
        bucket: BucketName,
        prefix: RelativePath,
        path_style: bool,
        access_key: AccessKeyId,
        secret: SecretRef,
    },
    /// A folder (`root`) of a WebDAV collection (`url`), with basic authentication over TLS.
    WebDav {
        url: HttpsUrl,
        root: RelativePath,
        user: Username,
        secret: SecretRef,
    },
}

impl DestinationLocation {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::ThisMac => "thisMac",
            Self::Volume { .. } => "volume",
            Self::Remote { .. } => "remote",
            Self::S3 { .. } => "s3",
            Self::WebDav { .. } => "webDav",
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
    /// `Volume`, `Sftp` ↔ an SFTP access, `Ftp` ↔ an FTP access, `S3Compatible` ↔ `S3` (with
    /// an endpoint unless it is Amazon S3), `WebDav` ↔ `WebDav`.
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
            (DestinationKind::S3Compatible, Self::S3 { .. })
            | (DestinationKind::WebDav, Self::WebDav { .. }) => true,
            _ => false,
        };
        if let Self::S3 {
            provider,
            endpoint: None,
            ..
        } = self
            && provider.needs_endpoint()
        {
            return Err(DomainError::invalid(
                "endpoint",
                format!("{provider} needs the URL of its endpoint"),
            ));
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn s3(provider: S3Provider, endpoint: Option<&str>) -> DestinationLocation {
        DestinationLocation::S3 {
            provider,
            endpoint: endpoint.map(|e| HttpsUrl::new(e).unwrap()),
            region: S3Region::new("auto").unwrap(),
            bucket: BucketName::new("arka-backups").unwrap(),
            prefix: RelativePath::new("arka").unwrap(),
            path_style: false,
            access_key: AccessKeyId::new("AKIA1").unwrap(),
            secret: SecretRef::new("arka/d/s3/secret").unwrap(),
        }
    }

    #[test]
    fn cloud_kinds_fit_their_locations() {
        for kind in DestinationKind::ALL {
            assert_eq!(DestinationKind::parse(kind.as_str()).unwrap(), kind);
        }
        assert!(DestinationKind::S3Compatible.is_remote());
        assert!(DestinationKind::WebDav.is_remote());
        assert!(!DestinationKind::S3Compatible.is_removable());
        let r2 = s3(
            S3Provider::CloudflareR2,
            Some("https://acc.r2.cloudflarestorage.com"),
        );
        assert!(r2.check_kind(DestinationKind::S3Compatible).is_ok());
        assert!(r2.check_kind(DestinationKind::WebDav).is_err());
        assert!(
            s3(S3Provider::Aws, None)
                .check_kind(DestinationKind::S3Compatible)
                .is_ok()
        );
        assert!(
            s3(S3Provider::Minio, None)
                .check_kind(DestinationKind::S3Compatible)
                .is_err(),
            "MinIO needs an endpoint"
        );
        let dav = DestinationLocation::WebDav {
            url: HttpsUrl::new("https://cloud.example.com/remote.php/dav/files/jose").unwrap(),
            root: RelativePath::new("Arka").unwrap(),
            user: Username::new("jose").unwrap(),
            secret: SecretRef::new("arka/d/webdav/password").unwrap(),
        };
        assert_eq!(dav.as_str(), "webDav");
        assert!(dav.check_kind(DestinationKind::WebDav).is_ok());
        assert!(dav.check_kind(DestinationKind::Sftp).is_err());
    }
}
