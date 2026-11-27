//! Value objects of the Storage context (SDD §6.11).

use std::fmt;

use chrono::{DateTime, Utc};

use crate::shared::DomainError;
use crate::shared::text::text_newtype;

text_newtype!(
    /// Name of a destination ("Pendrive azul", "NAS oficina"). Unique, case-insensitive.
    DestinationName,
    "destination_name",
    48
);

impl DestinationName {
    /// Key of the uniqueness check (case-insensitive).
    #[must_use]
    pub fn key(&self) -> String {
        self.as_str().to_lowercase()
    }
}

/// Identifier of a volume, stable across mounts (SDD §6.11, §6.3.1): the UUID of the volume
/// on macOS (DiskArbitration), the volume GUID on Windows (`\\?\Volume{…}\` → `{…}`) and the
/// `/dev/disk/by-uuid` name on Linux (`1234-ABCD` for FAT). Never the mount point, which
/// changes (`/Volumes/Backup`, `/Volumes/Backup 1`, `E:\`).
///
/// Normalised to upper case without braces.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VolumeUuid(String);

impl VolumeUuid {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let value = raw
            .as_ref()
            .trim()
            .trim_start_matches('{')
            .trim_end_matches('}')
            .to_uppercase();
        if value.is_empty() || value.len() > 64 {
            return Err(DomainError::invalid(
                "volume_uuid",
                "must be 1..=64 characters",
            ));
        }
        if !value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(DomainError::invalid(
                "volume_uuid",
                "only letters, digits and '-' are allowed",
            ));
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for VolumeUuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A path relative to the root of a volume, `/`-separated, without `..` (the empty path is
/// the root of the volume itself). Backslashes are accepted and normalised.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RelativePath(String);

impl RelativePath {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let raw = raw.as_ref().trim().replace('\\', "/");
        if raw.chars().any(char::is_control) || raw.len() > 1024 {
            return Err(DomainError::invalid(
                "relative_path",
                "invalid characters or too long",
            ));
        }
        let mut segments = Vec::new();
        for segment in raw.split('/') {
            match segment {
                "" | "." => {}
                ".." => {
                    return Err(DomainError::invalid(
                        "relative_path",
                        "'..' segments are not allowed",
                    ));
                }
                s if s.contains(':') => {
                    return Err(DomainError::invalid("relative_path", "must be relative"));
                }
                s => segments.push(s),
            }
        }
        Ok(Self(segments.join("/")))
    }

    /// The root of the volume.
    #[must_use]
    pub fn root() -> Self {
        Self(String::new())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    /// `true` if `self` is `other` or inside it.
    #[must_use]
    pub fn is_within(&self, other: &Self) -> bool {
        other.is_root()
            || self.0 == other.0
            || self
                .0
                .strip_prefix(&other.0)
                .is_some_and(|rest| rest.starts_with('/'))
    }
}

impl fmt::Display for RelativePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// URL of a network share Arka may mount itself (`smb://nas/backups`, `nfs://…`, `afp://…`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ShareUrl(String);

impl ShareUrl {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let value = raw.as_ref().trim();
        let lower = value.to_lowercase();
        let scheme_ok = ["smb://", "nfs://", "afp://", "cifs://"]
            .iter()
            .any(|s| lower.starts_with(s) && lower.len() > s.len());
        if !scheme_ok || value.len() > 512 || value.chars().any(char::is_control) {
            return Err(DomainError::invalid(
                "share_url",
                "must be smb://, nfs:// or afp:// followed by a host",
            ));
        }
        Ok(Self(value.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

text_newtype!(
    /// Identifier of an `age` identity of a destination (SDD §16.1). Changes when the key
    /// is rotated. Wave 2B-crypt.
    KeyId,
    "key_id",
    64
);

/// Public `age` X25519 recipient (`age1…`). Not a secret.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AgeRecipient(String);

impl AgeRecipient {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let value = raw.as_ref().trim();
        if !value.starts_with("age1")
            || value.len() < 20
            || value.len() > 128
            || !value.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return Err(DomainError::invalid(
                "age_recipient",
                "not an age recipient",
            ));
        }
        Ok(Self(value.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Encryption of the copies of a destination (SDD §16.1). Only **public** data: the
/// identity lives encrypted with the password inside the destination. Wave 2B-crypt turns it
/// on; until then every destination has `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationEncryption {
    pub recipient: AgeRecipient,
    pub key: KeyId,
    pub previous: Vec<(KeyId, AgeRecipient)>,
    pub enabled_at: DateTime<Utc>,
}

/// Whether a destination can be reached right now (updated by the `VolumeWatcher` and the
/// checks of the remote destinations, like `ServerHealth`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DestinationStatus {
    /// Never checked.
    #[default]
    Unknown,
    Connected {
        since: DateTime<Utc>,
    },
    /// Volume unplugged, server unreachable.
    Disconnected {
        since: DateTime<Utc>,
    },
    /// Reachable but unusable (credentials rejected, read-only…).
    Unavailable {
        reason: String,
        since: DateTime<Utc>,
    },
}

impl DestinationStatus {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Connected { .. } => "connected",
            Self::Disconnected { .. } => "disconnected",
            Self::Unavailable { .. } => "unavailable",
        }
    }

    #[must_use]
    pub const fn is_connected(&self) -> bool {
        matches!(self, Self::Connected { .. })
    }

    #[must_use]
    pub const fn since(&self) -> Option<DateTime<Utc>> {
        match self {
            Self::Unknown => None,
            Self::Connected { since }
            | Self::Disconnected { since }
            | Self::Unavailable { since, .. } => Some(*since),
        }
    }
}

/// File system of a volume (avisos: FAT32 cannot hold files of 4 GiB or more).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileSystemKind {
    Apfs,
    HfsPlus,
    ExFat,
    Fat32,
    Ntfs,
    Ext,
    Btrfs,
    Smb,
    Nfs,
    Other,
}

impl FileSystemKind {
    /// FAT32 limit: a file is at most 4 GiB − 1 byte.
    pub const FAT32_MAX_FILE: u64 = 4 * 1024 * 1024 * 1024 - 1;

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Apfs => "apfs",
            Self::HfsPlus => "hfs",
            Self::ExFat => "exfat",
            Self::Fat32 => "fat32",
            Self::Ntfs => "ntfs",
            Self::Ext => "ext",
            Self::Btrfs => "btrfs",
            Self::Smb => "smb",
            Self::Nfs => "nfs",
            Self::Other => "other",
        }
    }

    /// From a file system name as the OS reports it (`msdos`, `vfat`, `FAT32`, `exfat`,
    /// `apfs`, `NTFS`, `smbfs`…).
    #[must_use]
    pub fn detect(raw: &str) -> Self {
        let lower = raw.trim().to_lowercase();
        match lower.as_str() {
            "apfs" => Self::Apfs,
            "hfs" | "hfs+" | "hfsplus" => Self::HfsPlus,
            "exfat" => Self::ExFat,
            "msdos" | "vfat" | "fat" | "fat32" | "fat16" | "fat12" => Self::Fat32,
            "ntfs" | "ntfs3" | "fuseblk" => Self::Ntfs,
            "ext2" | "ext3" | "ext4" => Self::Ext,
            "btrfs" => Self::Btrfs,
            "smbfs" | "cifs" | "smb" | "smb2" | "smb3" => Self::Smb,
            "nfs" | "nfs4" => Self::Nfs,
            _ => Self::Other,
        }
    }

    /// The largest file the file system can hold, when it has a small limit.
    #[must_use]
    pub const fn max_file_size(self) -> Option<u64> {
        match self {
            Self::Fat32 => Some(Self::FAT32_MAX_FILE),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_uuid_is_normalised() {
        let id = VolumeUuid::new("{0a1b-c2}").unwrap();
        assert_eq!(id.as_str(), "0A1B-C2");
        assert!(VolumeUuid::new("").is_err());
        assert!(VolumeUuid::new("a/b").is_err());
    }

    #[test]
    fn relative_paths() {
        assert_eq!(RelativePath::new("/Arka//x/").unwrap().as_str(), "Arka/x");
        assert_eq!(RelativePath::new("a\\b").unwrap().as_str(), "a/b");
        assert!(RelativePath::new("../x").is_err());
        assert!(RelativePath::new("C:/x").is_err());
        assert!(RelativePath::new("").unwrap().is_root());
        let inner = RelativePath::new("Fotos/2026").unwrap();
        assert!(inner.is_within(&RelativePath::new("Fotos").unwrap()));
        assert!(inner.is_within(&RelativePath::root()));
        assert!(!inner.is_within(&RelativePath::new("Foto").unwrap()));
    }

    #[test]
    fn share_urls_and_recipients() {
        assert!(ShareUrl::new("smb://nas/backups").is_ok());
        assert!(ShareUrl::new("http://nas").is_err());
        assert!(AgeRecipient::new("age1qqqqqqqqqqqqqqqqqqqqqqqq").is_ok());
        assert!(AgeRecipient::new("ssh-ed25519 x").is_err());
    }

    #[test]
    fn file_systems() {
        assert_eq!(FileSystemKind::detect("msdos"), FileSystemKind::Fat32);
        assert_eq!(FileSystemKind::detect("ExFAT"), FileSystemKind::ExFat);
        assert_eq!(FileSystemKind::Fat32.max_file_size(), Some(4_294_967_295));
        assert_eq!(FileSystemKind::Apfs.max_file_size(), None);
    }
}
