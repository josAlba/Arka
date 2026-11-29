//! The objects of a deduplicated repository in a destination (ADR-013 §3, SDD §11.1, §12.4):
//! [`RepositoryObjects`], one small port per destination family, and [`RepositoryLocks`],
//! the repository lock (`.arka/dedup/locks/<install-id>.json`) that keeps a second
//! installation of Arka from writing to the same destination.
//!
//! Nothing here knows the format of the repository (packs, segments, trees): that lives in
//! the `arka-dedup` crate, which the infrastructure adapts on top of these ports.

use std::path::{Path, PathBuf};

use arka_domain::shared::ByteSize;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::io::AsyncRead;

use crate::ports::{StoreError, TransferContext};

/// Folder of the deduplicated repository inside the root of a destination.
pub const DEDUP_PREFIX: &str = ".arka/dedup";

/// Longest key accepted (well under the limits of S3, SFTP, FTP and the volumes).
const MAX_KEY: usize = 512;

/// Whether one segment of a key or a prefix is acceptable: not empty, not `.` or `..`, no
/// separators, no control characters.
fn valid_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment.len() <= 255
        && !segment.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
}

/// The name of an object, relative to the root of the destination: `/`-separated plain
/// segments (`.arka/dedup/packs/ab/ab12….pack`, `web-01/files-www/2026-11-26_031500.tree.zst`).
///
/// The last segment never starts with `.`: hidden names are reserved for the temporary
/// files of the atomic writes, which are never listed as objects.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectKey(String);

impl ObjectKey {
    /// Validates a key.
    pub fn new(key: impl Into<String>) -> Result<Self, StoreError> {
        let key = key.into();
        let invalid = || StoreError::Io(format!("invalid object name: {key:?}"));
        if key.is_empty() || key.len() > MAX_KEY || key.starts_with('/') || key.ends_with('/') {
            return Err(invalid());
        }
        if !key.split('/').all(valid_segment) {
            return Err(invalid());
        }
        if key
            .rsplit('/')
            .next()
            .is_some_and(|name| name.starts_with('.'))
        {
            return Err(invalid());
        }
        Ok(Self(key))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The last segment.
    #[must_use]
    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }

    /// The folder of the object (`""` at the root).
    #[must_use]
    pub fn parent(&self) -> &str {
        self.0.rsplit_once('/').map_or("", |(dir, _)| dir)
    }

    /// Whether it lies under `prefix`.
    #[must_use]
    pub fn is_under(&self, prefix: &ObjectPrefix) -> bool {
        prefix.0.is_empty()
            || self
                .0
                .strip_prefix(&prefix.0)
                .is_some_and(|rest| rest.starts_with('/'))
    }
}

impl std::fmt::Display for ObjectKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A folder whose objects [`RepositoryObjects::list`] returns (recursively):
/// `.arka/dedup/index`, `.arka/dedup/packs/ab`. Same rules as [`ObjectKey`], without the
/// trailing `/`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ObjectPrefix(String);

impl ObjectPrefix {
    /// Validates a prefix (a trailing `/` is accepted and dropped).
    pub fn new(prefix: impl Into<String>) -> Result<Self, StoreError> {
        let prefix = prefix.into();
        let trimmed = prefix.strip_suffix('/').unwrap_or(&prefix);
        if trimmed.is_empty()
            || trimmed.len() > MAX_KEY
            || trimmed.starts_with('/')
            || !trimmed.split('/').all(valid_segment)
        {
            return Err(StoreError::Io(format!("invalid object prefix: {prefix:?}")));
        }
        Ok(Self(trimmed.to_owned()))
    }

    /// The root of the destination: every object, the trees of every task included (the
    /// compaction needs every tree present, SDD §10.16).
    #[must_use]
    pub fn root() -> Self {
        Self(String::new())
    }

    /// Whether it is [`Self::root`].
    #[must_use]
    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    /// `.arka/dedup`: everything of the repository but the trees.
    #[must_use]
    pub fn dedup() -> Self {
        Self(DEDUP_PREFIX.to_owned())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An object of a destination as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredObject {
    pub key: ObjectKey,
    pub size: ByteSize,
    /// When it was last written, when the destination reports it in listings and `stat`
    /// (volumes, SFTP, FTP and S3; WebDAV does not).
    pub modified: Option<DateTime<Utc>>,
}

/// The objects of `.arka/dedup/` and the version trees of one destination (ADR-013 §3).
/// One implementation per destination family (volume, SFTP, FTP/FTPS, S3-compatible,
/// WebDAV), each passing the same contract battery.
///
/// Invariants:
/// - an object is **never visible under its key until it is complete**: `put` writes a
///   hidden temporary name (or an unfinished multipart upload) and makes it visible at once;
///   a failed or cancelled `put` leaves nothing under the key;
/// - `list` and `stat` only show complete objects (never the temporaries);
/// - `get_range` yields exactly the bytes asked for, or an error.
#[async_trait]
pub trait RepositoryObjects: Send + Sync {
    /// Writes `file` (of the staging area) as `key`, atomically, replacing an existing
    /// object. Checks the size written. Honours the cancellation of `ctx` and reports the
    /// bytes sent.
    async fn put(
        &self,
        key: &ObjectKey,
        file: &Path,
        ctx: &TransferContext,
    ) -> Result<StoredObject, StoreError>;
    /// Writes a small object held in memory (`repo.json`, lock files), atomically.
    async fn put_bytes(&self, key: &ObjectKey, bytes: Vec<u8>) -> Result<StoredObject, StoreError>;
    /// Reads a whole object (`NotFound` if it does not exist).
    async fn get(
        &self,
        key: &ObjectKey,
        ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError>;
    /// Reads `[offset, offset + len)` of an object: exactly `len` bytes, or an error if the
    /// object is shorter (`NotFound` if it does not exist).
    async fn get_range(
        &self,
        key: &ObjectKey,
        offset: u64,
        len: u64,
        ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError>;
    /// The object, or `None` if it does not exist.
    async fn stat(&self, key: &ObjectKey) -> Result<Option<StoredObject>, StoreError>;
    /// Every complete object under `prefix`, recursively, sorted by key (empty if the
    /// folder does not exist).
    async fn list(&self, prefix: &ObjectPrefix) -> Result<Vec<StoredObject>, StoreError>;
    /// Deletes an object (absent is fine).
    async fn delete(&self, key: &ObjectKey) -> Result<(), StoreError>;
    /// Removes what interrupted writes left under `.arka/dedup/`: hidden temporaries and, in
    /// S3, multipart uploads older than 15 minutes that this process is not running. Never
    /// touches a complete object. Returns how many.
    async fn remove_orphans(&self) -> Result<u32, StoreError>;
    /// The file of the object on this computer, when the destination is a volume (reads in
    /// place).
    fn local_path(&self, key: &ObjectKey) -> Option<PathBuf> {
        let _ = key;
        None
    }
}

/// What the lock of a repository is held for (`kind` of the lock file).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryLockKind {
    /// Writing versions.
    Write,
    /// Compacting.
    Prune,
}

/// Who holds a repository lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockHolder {
    pub install_id: String,
    /// Name of its computer ("Otro equipo está usando este destino": *Mac mini*).
    pub host: String,
    pub kind: RepositoryLockKind,
    pub acquired_at: Option<DateTime<Utc>>,
    pub refreshed_at: Option<DateTime<Utc>>,
}

/// The answer of [`RepositoryLocks::acquire`] and [`RepositoryLocks::refresh`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockOutcome {
    /// This installation holds the lock now.
    Acquired,
    /// Another installation holds a live lock (`Permanent(RepositoryInUse)` for a run).
    Held(LockHolder),
}

/// This installation as a lock holder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockOwner {
    /// Id of this installation (a key segment: letters, digits, `-`).
    pub install_id: String,
    /// Name of this computer.
    pub host: String,
}

/// The repository lock (ADR-013 §3, format §9): one file per installation under
/// `.arka/dedup/locks/`, renewed every 5 minutes and stale after 30. Works on any
/// [`RepositoryObjects`].
#[async_trait]
pub trait RepositoryLocks: Send + Sync {
    /// Takes the lock unless another installation holds a live one. Stale locks of other
    /// installations are removed.
    async fn acquire(
        &self,
        objects: &dyn RepositoryObjects,
        owner: &LockOwner,
        kind: RepositoryLockKind,
        now: DateTime<Utc>,
    ) -> Result<LockOutcome, StoreError>;
    /// Renews the lock (keeping when it was acquired); `Held` if another installation took
    /// it in the meantime (this one let it expire).
    async fn refresh(
        &self,
        objects: &dyn RepositoryObjects,
        owner: &LockOwner,
        kind: RepositoryLockKind,
        now: DateTime<Utc>,
    ) -> Result<LockOutcome, StoreError>;
    /// Gives the lock up (absent is fine).
    async fn release(
        &self,
        objects: &dyn RepositoryObjects,
        owner: &LockOwner,
    ) -> Result<(), StoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_plain_relative_paths() {
        let key = ObjectKey::new(".arka/dedup/packs/ab/ab12.pack").unwrap();
        assert_eq!(key.file_name(), "ab12.pack");
        assert_eq!(key.parent(), ".arka/dedup/packs/ab");
        assert!(key.is_under(&ObjectPrefix::dedup()));
        assert!(key.is_under(&ObjectPrefix::new(".arka/dedup/packs/").unwrap()));
        assert!(!key.is_under(&ObjectPrefix::new(".arka/dedup/pack").unwrap()));
        assert_eq!(ObjectKey::new("repo.json").unwrap().parent(), "");
        for bad in [
            "",
            "/a",
            "a/",
            "a//b",
            "a/../b",
            "./a",
            "a/.hidden",
            "a/.x.arka-1.partial",
            "a\\b",
            "a/b\n",
        ] {
            assert!(ObjectKey::new(bad).is_err(), "{bad:?}");
        }
        assert!(ObjectKey::new("x".repeat(600)).is_err());
    }

    #[test]
    fn prefixes_drop_the_trailing_slash() {
        assert_eq!(
            ObjectPrefix::new(".arka/dedup/index/").unwrap().as_str(),
            ".arka/dedup/index"
        );
        assert_eq!(ObjectPrefix::dedup().as_str(), DEDUP_PREFIX);
        let root = ObjectPrefix::root();
        assert!(root.is_root() && root.as_str().is_empty());
        assert!(ObjectKey::new("a/b.tree.zst").unwrap().is_under(&root));
        for bad in ["", "/", "/a", "a/../b"] {
            assert!(ObjectPrefix::new(bad).is_err(), "{bad:?}");
        }
    }
}
