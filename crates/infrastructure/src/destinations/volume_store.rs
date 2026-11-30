//! [`MountedVolumeStore`]: a destination on a folder of a volume of this computer (external
//! disk, pen drive, NAS share), identified by the UUID of the volume and a path relative to
//! its root. The mount point is resolved through the [`VolumeWatcher`] on every call, so
//! `/Volumes/Backup` and `/Volumes/Backup 1` (or `E:\`) are the same destination.
//!
//! Writes are those of *Este Mac* ([`crate::repository`]): the `.sha256` first, then the
//! version through a temporary name (`.arka-copy`) or a `rename`, never visible half
//! written. A FAT32 volume refuses a version of 4 GiB or more before writing anything.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_application::ops::ports::RepositoryScan;
use arka_application::ports::{
    BrowseEntry, Delivery, DestinationStore, RepositoryStatus, StoreError, StoredFile, Transfer,
    TransferContext,
};
use arka_application::storage::ports::{VolumeInfo, VolumeWatcher, mounted_volume};
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{ByteSize, Sha256};
use arka_domain::storage::{FileSystemKind, RelativePath, VolumeUuid};
use arka_domain::tasks::RepoSubdir;
use async_trait::async_trait;
use futures::io::AsyncRead;

use super::WritesInFlight;
use crate::repository::fs_ops::{self, MARKER_FILE};
use crate::repository::volume::{deliver, index_path};
use crate::repository::{StoreConfig, blocking, native_join};

/// See the module docs.
pub struct MountedVolumeStore {
    volume: VolumeUuid,
    root: RelativePath,
    watcher: Arc<dyn VolumeWatcher>,
    /// The deliveries going on: `remove_orphans` leaves their files alone (SDD §10.6).
    in_flight: Arc<WritesInFlight>,
}

impl std::fmt::Debug for MountedVolumeStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MountedVolumeStore")
            .field("volume", &self.volume)
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// The configuration of the repository folder on a mounted volume. `volumes_dir` is the
/// parent of the mount point, so the store checks that the mount point still exists before
/// every write (and never creates it).
fn config_of(info: &VolumeInfo, root: &RelativePath) -> StoreConfig {
    let repository = native_join(&info.mount_point, root.as_str());
    // The root of the file system (`/`, `E:\`) has no parent: a folder that never prefixes the
    // repository, so only the drive check applies.
    let volumes_dir = info.mount_point.parent().map_or_else(
        || info.mount_point.join(".arka-no-mount-parent"),
        Path::to_path_buf,
    );
    StoreConfig {
        root: repository,
        staging_root: std::env::temp_dir(),
        volumes_dir,
    }
}

impl MountedVolumeStore {
    #[must_use]
    pub fn new(volume: VolumeUuid, root: RelativePath, watcher: Arc<dyn VolumeWatcher>) -> Self {
        Self {
            volume,
            root,
            watcher,
            in_flight: Arc::default(),
        }
    }

    fn mounted(&self) -> Option<VolumeInfo> {
        mounted_volume(&*self.watcher, &self.volume)
    }

    /// The volume and the configuration of the repository, or `Unavailable`.
    pub(crate) fn config(&self) -> Result<(VolumeInfo, StoreConfig), StoreError> {
        let info = self.mounted().ok_or_else(|| {
            StoreError::Unavailable(format!("volume {} is not connected", self.volume))
        })?;
        let config = config_of(&info, &self.root);
        Ok((info, config))
    }

    /// The folder of the repository where it is mounted now.
    #[must_use]
    pub fn root_path(&self) -> Option<PathBuf> {
        self.config().ok().map(|(_, c)| c.root)
    }
}

#[async_trait]
impl DestinationStore for MountedVolumeStore {
    async fn status(&self) -> Result<RepositoryStatus, StoreError> {
        let Ok((_, config)) = self.config() else {
            return Ok(RepositoryStatus {
                root: PathBuf::from(self.root.as_str()),
                mounted: false,
                total: ByteSize::ZERO,
                free: ByteSize::ZERO,
            });
        };
        blocking(move || {
            let mounted = fs_ops::volume_available(&config);
            let (total, free) = if mounted {
                fs_ops::space(&fs_ops::existing_ancestor(&config.root))?
            } else {
                (0, 0)
            };
            Ok(RepositoryStatus {
                root: config.root.clone(),
                mounted,
                total: ByteSize::new(total),
                free: ByteSize::new(free),
            })
        })
        .await
    }

    async fn free_space(&self) -> Result<ByteSize, StoreError> {
        let (_, config) = self.config()?;
        blocking(move || {
            fs_ops::require_volume(&config)?;
            let (_, free) = fs_ops::space(&fs_ops::existing_ancestor(&config.root))?;
            Ok(ByteSize::new(free))
        })
        .await
    }

    async fn store(
        &self,
        file: &Path,
        target: &RepositoryPath,
        sha256: &Sha256,
        delivery: Delivery,
        ctx: &TransferContext,
    ) -> Result<StoredFile, StoreError> {
        if ctx.is_cancelled() {
            return Err(StoreError::Io("delivery cancelled".into()));
        }
        let (info, config) = self.config()?;
        let size = tokio::fs::metadata(file)
            .await
            .map_err(|e| fs_ops::io_error(&e, file))?
            .len();
        if let Some(max) = info.file_system.max_file_size()
            && size > max
        {
            return Err(StoreError::TooLarge(format!(
                "{} uses {} and the version has {size} bytes",
                info.name,
                info.file_system.as_str()
            )));
        }
        let (file, target_owned, hex) =
            (file.to_owned(), target.clone(), sha256.as_str().to_owned());
        // Moved into the thread: it ends with the write, not with this future.
        let busy = self.in_flight.writing(target);
        let stored = blocking(move || {
            let _busy = busy;
            deliver(&config, &file, &target_owned, &hex, delivery)
        })
        .await?;
        ctx.report(Transfer {
            bytes: stored.size.bytes(),
            items: 1,
            current_item: Some(target.file_name().to_owned()),
        });
        Ok(stored)
    }

    async fn read_meta(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        let (_, config) = self.config()?;
        let name = name.to_owned();
        blocking(move || {
            fs_ops::require_volume(&config)?;
            fs_ops::read_meta(&config.root, &name)
        })
        .await
    }

    async fn remove_meta(&self, name: &str) -> Result<(), StoreError> {
        let (_, config) = self.config()?;
        let name = name.to_owned();
        blocking(move || {
            fs_ops::require_volume(&config)?;
            fs_ops::remove_meta(&config.root, &name)
        })
        .await
    }

    async fn write_meta(&self, name: &str, bytes: Vec<u8>) -> Result<(), StoreError> {
        let (_, config) = self.config()?;
        let name = name.to_owned();
        blocking(move || {
            fs_ops::ensure_root(&config)?;
            fs_ops::write_meta(&config.root, &name, &bytes)
        })
        .await
    }

    async fn delete(&self, path: &RepositoryPath) -> Result<(), StoreError> {
        let (_, config) = self.config()?;
        let file = native_join(&config.root, path.as_str());
        let index = index_path(&file);
        blocking(move || {
            fs_ops::require_volume(&config)?;
            std::fs::remove_file(&file).map_err(|e| fs_ops::io_error(&e, &file))?;
            fs_ops::remove_if_exists(&fs_ops::with_suffix(&file, ".sha256"))?;
            if let Some(index) = index {
                fs_ops::remove_if_exists(&index)?;
            }
            Ok(())
        })
        .await
    }

    async fn store_index(
        &self,
        file: &Path,
        version: &RepositoryPath,
        delivery: Delivery,
    ) -> Result<(), StoreError> {
        let (_, config) = self.config()?;
        let target = index_path(&native_join(&config.root, version.as_str()))
            .ok_or_else(|| StoreError::Io(format!("{version}: no file name")))?;
        let file = file.to_owned();
        let busy = self.in_flight.indexing(version);
        blocking(move || {
            let _busy = busy;
            fs_ops::require_volume(&config)?;
            if let Some(dir) = target.parent() {
                fs_ops::create_private_dirs(dir)?;
            }
            fs_ops::remove_if_exists(&target)?;
            match delivery {
                Delivery::Move => fs_ops::move_file(&file, &target),
                Delivery::Copy => fs_ops::copy_file(&file, &target),
            }
        })
        .await
    }

    fn index_file(&self, version: &RepositoryPath) -> Option<PathBuf> {
        let (_, config) = self.config().ok()?;
        index_path(&native_join(&config.root, version.as_str()))
    }

    async fn exists(&self, path: &RepositoryPath) -> Result<bool, StoreError> {
        let (_, config) = self.config()?;
        let file = native_join(&config.root, path.as_str());
        blocking(move || {
            fs_ops::require_volume(&config)?;
            Ok(file.is_file())
        })
        .await
    }

    async fn remove_orphans(&self, subdir: &RepoSubdir) -> Result<u32, StoreError> {
        let (_, config) = self.config()?;
        let dir = native_join(&config.root, subdir.as_str());
        let (in_flight, folder) = (self.in_flight.clone(), subdir.as_str().to_owned());
        blocking(move || {
            fs_ops::require_volume(&config)?;
            fs_ops::remove_orphans(&dir, &|name| in_flight.protects(&folder, name))
        })
        .await
    }

    async fn open(
        &self,
        path: &RepositoryPath,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let (_, config) = self.config()?;
        let file = native_join(&config.root, path.as_str());
        let handle = tokio::fs::File::open(&file)
            .await
            .map_err(|e| fs_ops::io_error(&e, &file))?;
        Ok(Box::new(crate::connectors::compat::TokioRead(handle)))
    }

    fn local_file(&self, path: &RepositoryPath) -> Option<PathBuf> {
        let (_, config) = self.config().ok()?;
        Some(native_join(&config.root, path.as_str()))
    }

    /// Folders of the volume (`dir` relative to its root, not to the repository).
    async fn browse(&self, dir: &str) -> Result<Vec<BrowseEntry>, StoreError> {
        let info = self.mounted().ok_or_else(|| {
            StoreError::Unavailable(format!("volume {} is not connected", self.volume))
        })?;
        let relative = RelativePath::new(dir).map_err(|e| StoreError::Io(e.to_string()))?;
        let base = native_join(&info.mount_point, relative.as_str());
        let prefix = relative.as_str().to_owned();
        blocking(move || browse_dir(&base, &prefix)).await
    }

    async fn scan(&self) -> Result<RepositoryScan, StoreError> {
        let (_, config) = self.config()?;
        crate::ops::scan_root(config.root).await
    }

    fn file_system(&self) -> Option<FileSystemKind> {
        self.mounted().map(|v| v.file_system)
    }
    async fn checksum(&self, path: &RepositoryPath) -> Result<Option<Sha256>, StoreError> {
        let (_, config) = self.config()?;
        let file = native_join(&config.root, path.as_str());
        let hex = blocking(move || {
            fs_ops::require_volume(&config)?;
            fs_ops::sha256_file(&file)
        })
        .await?;
        Sha256::new(hex)
            .map(Some)
            .map_err(|e| StoreError::Io(e.to_string()))
    }

    async fn rename_root(&self, new_root: &str) -> Result<bool, StoreError> {
        let (info, config) = self.config()?;
        let target = RelativePath::new(new_root).map_err(|e| StoreError::Io(e.to_string()))?;
        let to = native_join(&info.mount_point, target.as_str());
        blocking(move || {
            fs_ops::require_volume(&config)?;
            fs_ops::rename_root(&config.root, &to)
        })
        .await
    }
}

/// The visible folders of `base` (`prefix`: its path relative to the volume root).
pub(crate) fn browse_dir(base: &Path, prefix: &str) -> Result<Vec<BrowseEntry>, StoreError> {
    let read = std::fs::read_dir(base).map_err(|e| fs_ops::io_error(&e, base))?;
    let mut out = Vec::new();
    for entry in read.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        out.push(BrowseEntry {
            path: if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            },
            name,
            is_dir: meta.is_dir(),
            size: meta.is_file().then_some(meta.len()),
            is_repository: meta.is_dir() && path.join(MARKER_FILE).is_file(),
        });
    }
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    Ok(out)
}
