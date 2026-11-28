//! The local storage of Arka: the *Este Mac* destination (a repository of versions on a
//! volume, SDD §12) and the staging area where the runs build their versions (ADR-011).
//!
//! ```text
//! <root>/                               0700
//! ├── .arka-repository.json             id, format version, creation date
//! └── <server>/<db|files>-<resource>/   0700
//!     ├── 2026-11-26_031500.zip
//!     ├── 2026-11-26_031500.zip.sha256
//!     └── 2026-11-27_031500.zip.arka-copy ← being delivered from another volume
//! <staging>/<run>/                      0700, ~/Library/Caches/Arka/staging by default
//!                                       (%LOCALAPPDATA%\Arka\staging on Windows)
//! ```
//!
//! - A version is built and verified in the staging area and then delivered
//!   ([`VolumeDestination`]): a `rename` when both live on the same volume; otherwise the file
//!   is copied to a temporary name next to its final name, synced and renamed. Its `.sha256`
//!   sidecar is written first.
//! - A root under `/Volumes/<disk>` whose disk is not mounted (macOS), or on a drive letter or
//!   network share that does not exist (Windows), is `Unavailable`: the store never creates
//!   the mount point itself.
//! - `0700` only exists on Unix; on Windows the folders inherit the ACL of their parent.
//! - All the file-system work runs in `spawn_blocking`.

pub(crate) mod fs_ops;
mod staging;
pub(crate) mod volume;

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use arka_application::ports::{Settings, StoreError};
use arka_domain::catalog::RepositoryPath;

pub use fs_ops::{MARKER_FILE, move_file};
pub use staging::LocalStaging;
pub use volume::VolumeDestination;

/// Where the store keeps things.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreConfig {
    /// Absolute repository root.
    pub root: PathBuf,
    /// Parent of the `staging/<run>` folders.
    pub staging_root: PathBuf,
    /// Mount point folder of external volumes (`/Volumes`; configurable for tests).
    pub volumes_dir: PathBuf,
}

impl StoreConfig {
    /// `root` with the default staging and `/Volumes`.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            staging_root: default_staging_root(),
            volumes_dir: PathBuf::from("/Volumes"),
        }
    }

    /// From the stored settings (`staging_dir = None` → default staging).
    #[must_use]
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            staging_root: settings
                .staging_dir
                .clone()
                .unwrap_or_else(default_staging_root),
            ..Self::new(settings.repository_root.clone())
        }
    }

    #[must_use]
    pub fn with_staging(mut self, staging_root: impl Into<PathBuf>) -> Self {
        self.staging_root = staging_root.into();
        self
    }

    #[must_use]
    pub fn with_volumes_dir(mut self, volumes_dir: impl Into<PathBuf>) -> Self {
        self.volumes_dir = volumes_dir.into();
        self
    }

    /// The removable volume holding the root, if any: `/Volumes/<disk>`, or the drive /
    /// share root of a Windows path (`E:\`, `\\nas\share\`).
    fn volume(&self) -> Option<PathBuf> {
        if let Ok(rest) = self.root.strip_prefix(&self.volumes_dir) {
            let disk = rest.components().next()?;
            return Some(self.volumes_dir.join(disk));
        }
        drive_root(&self.root)
    }
}

/// `E:\` of `E:\Backups\Arka` (or `\\nas\share\` of a UNC path). Paths only have a prefix
/// component on Windows, so this is `None` on every other platform.
#[must_use]
pub fn drive_root(path: &Path) -> Option<PathBuf> {
    let mut components = path.components();
    match components.next()? {
        Component::Prefix(prefix) => {
            let mut root = PathBuf::from(prefix.as_os_str());
            root.push(Component::RootDir.as_os_str());
            Some(root)
        }
        _ => None,
    }
}

/// `root` + a `/`-separated repository path, with the native separator (`E:\Arka\web\a.zip`
/// on Windows, so the paths shown or handed to the Explorer are well formed).
#[must_use]
pub fn native_join(root: &Path, relative: &str) -> PathBuf {
    relative
        .split('/')
        .filter(|s| !s.is_empty())
        .fold(root.to_path_buf(), |path, segment| path.join(segment))
}

/// The user's home folder (`$HOME`, `%USERPROFILE%`), or the temporary folder.
#[must_use]
pub fn home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(std::env::temp_dir)
}

/// Parent of the staging folders: `~/Library/Caches/Arka/staging` on macOS,
/// `%LOCALAPPDATA%\Arka\staging` on Windows (`~/.cache/Arka/staging` elsewhere).
#[must_use]
pub fn default_staging_root() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| home_dir().join(".cache"))
        .join("Arka")
        .join("staging")
}

/// `~/ArkaBackups` (`%USERPROFILE%\ArkaBackups` on Windows).
#[must_use]
pub fn default_repository_root() -> PathBuf {
    home_dir().join("ArkaBackups")
}

/// The local folders of Arka: the repository root of the *Este Mac* destination and the
/// staging area, configured together from the settings. [`LocalStaging`] and
/// [`VolumeDestination`] are the ports over it.
#[derive(Debug)]
pub struct LocalStorage {
    config: RwLock<Arc<StoreConfig>>,
}

pub(crate) async fn blocking<T, F>(f: F) -> Result<T, StoreError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, StoreError> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| StoreError::Io(format!("blocking task failed: {e}")))?
}

impl LocalStorage {
    #[must_use]
    pub fn new(config: StoreConfig) -> Self {
        Self {
            config: RwLock::new(Arc::new(config)),
        }
    }

    /// The current configuration.
    #[must_use]
    pub fn config(&self) -> Arc<StoreConfig> {
        self.config
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Changes the root or the staging (`UpdateSettings`). Runs in progress keep the paths
    /// they already obtained.
    pub fn reconfigure(&self, config: StoreConfig) {
        *self.config.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(config);
    }

    /// Absolute path of a repository file.
    #[must_use]
    pub fn absolute(&self, path: &RepositoryPath) -> PathBuf {
        native_join(&self.config().root, path.as_str())
    }

    /// Creates the root (`0700` + marker file) if the volume is available.
    pub async fn ensure_root(&self) -> Result<(), StoreError> {
        let config = self.config();
        blocking(move || fs_ops::ensure_root(&config)).await
    }
}

#[cfg(test)]
mod tests;
