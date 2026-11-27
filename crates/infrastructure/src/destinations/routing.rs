//! [`CatalogReadStore`]: the store the readers of versions use (restore, explorer, files,
//! version index): a version may live in *Este Mac* or only in another destination (an
//! external disk that is the primary, a pen drive that keeps more versions). Reads try
//! *Este Mac* first, then every volume destination that holds the file, then the remote
//! ones (`open`). Writes go to *Este Mac*, like before the destinations existed.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_application::ops::ports::RepositoryScan;
use arka_application::ports::{
    BrowseEntry, Delivery, DestinationStore, RepositoryStatus, StoreError, StoredFile,
    TransferContext,
};
use arka_application::storage::ports::{DestinationRepository, DestinationStores};
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{ByteSize, Sha256};
use arka_domain::storage::FileSystemKind;
use arka_domain::tasks::RepoSubdir;
use async_trait::async_trait;
use futures::io::AsyncRead;

use super::registry::DestinationRegistry;

/// See the module docs.
pub struct CatalogReadStore {
    registry: Arc<DestinationRegistry>,
    destinations: Arc<dyn DestinationRepository>,
}

impl std::fmt::Debug for CatalogReadStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatalogReadStore").finish_non_exhaustive()
    }
}

impl CatalogReadStore {
    #[must_use]
    pub fn new(
        registry: Arc<DestinationRegistry>,
        destinations: Arc<dyn DestinationRepository>,
    ) -> Self {
        Self {
            registry,
            destinations,
        }
    }

    fn this_mac(&self) -> Arc<dyn DestinationStore> {
        self.registry.this_mac()
    }

    /// Builds the store of every destination, so the synchronous reads (`local_file`) find
    /// them. Called at start-up and before every asynchronous read.
    pub async fn warm(&self) {
        match self.destinations.list().await {
            Ok(list) => {
                for d in list.iter().filter(|d| !d.is_default() && d.is_enabled()) {
                    if let Err(e) = self.registry.store(d).await {
                        tracing::debug!(destination = %d.id(), error = %e, "store not built");
                    }
                }
            }
            Err(e) => tracing::debug!(error = %e, "destinations not read"),
        }
    }

    /// The other stores, volumes first (they read in place).
    async fn others(&self) -> Vec<Arc<dyn DestinationStore>> {
        self.warm().await;
        let mut cached: Vec<_> = self
            .registry
            .cached()
            .into_iter()
            .filter(|(id, _)| *id != arka_domain::storage::THIS_MAC_DESTINATION)
            .map(|(_, c)| c)
            .collect();
        cached.sort_by_key(|c| c.kind.is_remote());
        cached.into_iter().map(|c| c.store).collect()
    }

    /// The first local candidate that exists (sync: the cached volume stores only).
    fn local_candidate(
        &self,
        pick: impl Fn(&dyn DestinationStore) -> Option<PathBuf>,
    ) -> Option<PathBuf> {
        let mac = self.this_mac();
        if let Some(path) = pick(&*mac)
            && path.is_file()
        {
            return Some(path);
        }
        self.registry
            .cached()
            .into_iter()
            .filter(|(_, c)| !c.kind.is_remote())
            .filter_map(|(_, c)| pick(&*c.store))
            .find(|p| p.is_file())
    }
}

#[async_trait]
impl DestinationStore for CatalogReadStore {
    async fn status(&self) -> Result<RepositoryStatus, StoreError> {
        self.this_mac().status().await
    }

    async fn free_space(&self) -> Result<ByteSize, StoreError> {
        self.this_mac().free_space().await
    }

    async fn store(
        &self,
        file: &Path,
        target: &RepositoryPath,
        sha256: &Sha256,
        delivery: Delivery,
        ctx: &TransferContext,
    ) -> Result<StoredFile, StoreError> {
        self.this_mac()
            .store(file, target, sha256, delivery, ctx)
            .await
    }

    async fn delete(&self, path: &RepositoryPath) -> Result<(), StoreError> {
        self.this_mac().delete(path).await
    }

    async fn store_index(
        &self,
        file: &Path,
        version: &RepositoryPath,
        delivery: Delivery,
    ) -> Result<(), StoreError> {
        self.this_mac().store_index(file, version, delivery).await
    }

    /// The index next to the version, where the version is (the first one that has it).
    fn index_file(&self, version: &RepositoryPath) -> Option<PathBuf> {
        let mac = self.this_mac();
        if let Some(local) = self.local_file(version) {
            let from = |store: &dyn DestinationStore| {
                store
                    .local_file(version)
                    .filter(|p| *p == local)
                    .and_then(|_| store.index_file(version))
            };
            if let Some(index) = from(&*mac) {
                return Some(index);
            }
            for (_, c) in self.registry.cached() {
                if let Some(index) = from(&*c.store) {
                    return Some(index);
                }
            }
        }
        mac.index_file(version)
    }

    async fn exists(&self, path: &RepositoryPath) -> Result<bool, StoreError> {
        if matches!(self.this_mac().exists(path).await, Ok(true)) {
            return Ok(true);
        }
        for store in self.others().await {
            if matches!(store.exists(path).await, Ok(true)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn remove_orphans(&self, subdir: &RepoSubdir) -> Result<u32, StoreError> {
        self.this_mac().remove_orphans(subdir).await
    }

    async fn open(
        &self,
        path: &RepositoryPath,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let first = match self.this_mac().open(path).await {
            Ok(reader) => return Ok(reader),
            Err(e) => e,
        };
        for store in self.others().await {
            if matches!(store.exists(path).await, Ok(true))
                && let Ok(reader) = store.open(path).await
            {
                return Ok(reader);
            }
        }
        Err(first)
    }

    fn local_file(&self, path: &RepositoryPath) -> Option<PathBuf> {
        self.local_candidate(|s| s.local_file(path))
            .or_else(|| self.this_mac().local_file(path))
    }

    async fn browse(&self, dir: &str) -> Result<Vec<BrowseEntry>, StoreError> {
        self.this_mac().browse(dir).await
    }

    async fn scan(&self) -> Result<RepositoryScan, StoreError> {
        self.this_mac().scan().await
    }

    fn file_system(&self) -> Option<FileSystemKind> {
        self.this_mac().file_system()
    }
}
