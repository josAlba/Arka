//! The [`DestinationStore`] over a folder of a volume of this computer: the *Este Mac*
//! destination (ADR-011). External disks, pen drives and NAS shares will reuse it with their
//! own root.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_application::ports::{
    Delivery, DestinationStore, RepositoryStatus, StoreError, StoredFile, Transfer, TransferContext,
};
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{ByteSize, Sha256};
use arka_domain::tasks::RepoSubdir;
use async_trait::async_trait;

use super::{LocalStorage, StoreConfig, blocking, fs_ops, move_file, native_join};
use crate::destinations::WritesInFlight;

/// The repository folder of [`LocalStorage`].
#[derive(Debug, Clone)]
pub struct VolumeDestination {
    storage: Arc<LocalStorage>,
    /// The deliveries going on: `remove_orphans` leaves their files alone (SDD §10.6).
    in_flight: Arc<WritesInFlight>,
}

impl VolumeDestination {
    #[must_use]
    pub fn new(storage: Arc<LocalStorage>) -> Self {
        Self {
            storage,
            in_flight: Arc::default(),
        }
    }

    /// The current configuration (root of the repository).
    #[must_use]
    pub fn config(&self) -> Arc<StoreConfig> {
        self.storage.config()
    }

    /// Absolute path of a repository file.
    #[must_use]
    pub fn absolute(&self, path: &RepositoryPath) -> PathBuf {
        self.storage.absolute(path)
    }
}

/// The sidecar index of a version file (`a.zip` → `a.index.sqlite`, SDD §12.3).
pub(crate) fn index_path(version: &Path) -> Option<PathBuf> {
    let name = version.file_name()?.to_str()?;
    // The index of an encrypted version (`.zip.age`) is encrypted too (SDD §12.3).
    let sealed = name.ends_with(arka_domain::catalog::SEALED_SUFFIX);
    Some(version.with_file_name(arka_application::ports::index_sidecar_name(name, sealed)))
}

/// Places `file` at `target` (sidecar first) without ever showing a half-written version.
pub(crate) fn deliver(
    config: &StoreConfig,
    file: &Path,
    target: &RepositoryPath,
    hex: &str,
    delivery: Delivery,
) -> Result<StoredFile, StoreError> {
    fs_ops::ensure_root(config)?;
    let final_path = native_join(&config.root, target.as_str());
    if let Some(dir) = final_path.parent() {
        fs_ops::create_private_dirs(dir)?;
    }
    if final_path.exists() {
        return Err(StoreError::Io(format!(
            "{} already exists",
            final_path.display()
        )));
    }
    let sidecar = arka_engines::archive::write_sha256_sidecar(&final_path, hex)
        .map_err(|e| StoreError::Io(e.to_string()))?;
    let placed = match delivery {
        Delivery::Move => move_file(file, &final_path),
        Delivery::Copy => fs_ops::copy_file(file, &final_path),
    };
    if let Err(e) = placed {
        if let Err(cleanup) = fs_ops::remove_if_exists(&sidecar) {
            tracing::warn!(error = %cleanup, "sidecar of a failed delivery not removed");
        }
        return Err(e);
    }
    let size = std::fs::metadata(&final_path)
        .map_err(|e| fs_ops::io_error(&e, &final_path))?
        .len();
    Ok(StoredFile {
        path: target.clone(),
        size: ByteSize::new(size),
    })
}

#[async_trait]
impl DestinationStore for VolumeDestination {
    async fn status(&self) -> Result<RepositoryStatus, StoreError> {
        let config = self.config();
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
        let config = self.config();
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
        let config = self.config();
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
        let config = self.config();
        let name = name.to_owned();
        blocking(move || {
            fs_ops::require_volume(&config)?;
            fs_ops::read_meta(&config.root, &name)
        })
        .await
    }

    async fn remove_meta(&self, name: &str) -> Result<(), StoreError> {
        let config = self.config();
        let name = name.to_owned();
        blocking(move || {
            fs_ops::require_volume(&config)?;
            fs_ops::remove_meta(&config.root, &name)
        })
        .await
    }

    async fn write_meta(&self, name: &str, bytes: Vec<u8>) -> Result<(), StoreError> {
        let config = self.config();
        let name = name.to_owned();
        blocking(move || {
            fs_ops::ensure_root(&config)?;
            fs_ops::write_meta(&config.root, &name, &bytes)
        })
        .await
    }

    async fn delete(&self, path: &RepositoryPath) -> Result<(), StoreError> {
        let config = self.config();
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
        let config = self.config();
        let target = index_path(&native_join(&config.root, version.as_str()))
            .ok_or_else(|| StoreError::Io(format!("{version}: no file name")))?;
        let file = file.to_owned();
        let busy = self.in_flight.indexing(version);
        blocking(move || {
            let _busy = busy;
            // The marker of the root is written by the delivery of the version itself.
            fs_ops::require_volume(&config)?;
            if let Some(dir) = target.parent() {
                fs_ops::create_private_dirs(dir)?;
            }
            // The sidecar can be regenerated: a previous one is replaced.
            fs_ops::remove_if_exists(&target)?;
            match delivery {
                Delivery::Move => move_file(&file, &target),
                Delivery::Copy => fs_ops::copy_file(&file, &target),
            }
        })
        .await
    }

    fn index_file(&self, version: &RepositoryPath) -> Option<PathBuf> {
        index_path(&self.absolute(version))
    }

    async fn exists(&self, path: &RepositoryPath) -> Result<bool, StoreError> {
        let config = self.config();
        let file = native_join(&config.root, path.as_str());
        blocking(move || {
            fs_ops::require_volume(&config)?;
            Ok(file.is_file())
        })
        .await
    }

    async fn remove_orphans(&self, subdir: &RepoSubdir) -> Result<u32, StoreError> {
        let config = self.config();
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
    ) -> Result<Box<dyn futures::io::AsyncRead + Unpin + Send>, StoreError> {
        let config = self.config();
        fs_ops::require_volume(&config)?;
        let file = native_join(&config.root, path.as_str());
        let handle = tokio::fs::File::open(&file)
            .await
            .map_err(|e| fs_ops::io_error(&e, &file))?;
        Ok(Box::new(crate::connectors::compat::TokioRead(handle)))
    }

    /// A volume of this computer: restores read the version in place.
    fn local_file(&self, path: &RepositoryPath) -> Option<PathBuf> {
        Some(self.absolute(path))
    }

    /// Read back from the disk (the check of a transfer to *Este Mac*).
    async fn checksum(&self, path: &RepositoryPath) -> Result<Option<Sha256>, StoreError> {
        let file = self.absolute(path);
        let hex = blocking(move || fs_ops::sha256_file(&file)).await?;
        Sha256::new(hex)
            .map(Some)
            .map_err(|e| StoreError::Io(e.to_string()))
    }

    /// `RebuildCatalog` over *Este Mac* (the same walk as [`crate::ops::VolumeScanner`]).
    async fn scan(&self) -> Result<arka_application::ops::ports::RepositoryScan, StoreError> {
        crate::ops::scan_root(self.config().root.clone()).await
    }
}
