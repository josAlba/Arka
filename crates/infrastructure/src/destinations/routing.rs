//! [`CatalogReadStore`]: the store the readers of versions use (restore, explorer, files,
//! version index): a version may live in *Este Mac* or only in another destination (an
//! external disk that is the primary, a pen drive that keeps more versions). Reads try
//! *Este Mac* first, then every volume destination that holds the file, then the remote
//! ones (`open`). Writes go to *Este Mac*, like before the destinations existed.
//!
//! A version kept only encrypted (`.zip.age`, SDD §16.1) is read decrypted: with its
//! destination unlocked, the copy is decrypted into a private scratch folder (removed when
//! the reader is dropped); locked, the read answers `StoreError::Locked` (the UI asks for the
//! password). Its encrypted index (`.index.sqlite.age`) is decrypted the same way for the
//! version index reader.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_application::ops::ports::RepositoryScan;
use arka_application::ports::{
    BrowseEntry, Delivery, DestinationStore, RepositoryStatus, StoreError, StoredFile,
    TransferContext,
};
use arka_application::storage::crypto::DestinationKeys;
use arka_application::storage::ports::{DestinationRepository, DestinationStores};
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::DestinationId;
use arka_domain::shared::{ByteSize, Sha256};
use arka_domain::storage::FileSystemKind;
use arka_domain::storage::THIS_MAC_DESTINATION;
use arka_domain::tasks::RepoSubdir;
use async_trait::async_trait;
use futures::io::AsyncRead;

use super::registry::DestinationRegistry;

/// See the module docs.
pub struct CatalogReadStore {
    registry: Arc<DestinationRegistry>,
    destinations: Arc<dyn DestinationRepository>,
    crypto: Option<Crypto>,
}

/// What decrypting needs.
struct Crypto {
    keys: Arc<DestinationKeys>,
    /// Private folder of the decrypted files (`<staging>/decrypted`).
    scratch: PathBuf,
}

/// A decrypted file that is removed with its reader.
struct Scratch {
    inner: crate::connectors::compat::TokioRead<tokio::fs::File>,
    path: PathBuf,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_file(&self.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %self.path.display(), error = %e, "decrypted copy not removed");
        }
    }
}

impl AsyncRead for Scratch {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut [u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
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
            crypto: None,
        }
    }

    /// Reads encrypted copies with the identities unlocked in `keys`, decrypting into
    /// `scratch`.
    #[must_use]
    pub fn with_keys(mut self, keys: Arc<DestinationKeys>, scratch: PathBuf) -> Self {
        self.crypto = Some(Crypto { keys, scratch });
        self
    }

    /// Removes what a previous session left decrypted (at start-up).
    pub async fn purge_decrypted(&self) {
        if let Some(crypto) = &self.crypto {
            let dir = crypto.scratch.clone();
            let _ = tokio::task::spawn_blocking(move || match std::fs::remove_dir_all(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    tracing::warn!(dir = %dir.display(), error = %e, "decrypted files not purged")
                }
            })
            .await;
        }
    }

    /// Every store with its destination id: *Este Mac* first, then the volumes, then the
    /// remote ones.
    async fn all_stores(&self) -> Vec<(DestinationId, Arc<dyn DestinationStore>)> {
        self.warm().await;
        let mut cached: Vec<_> = self
            .registry
            .cached()
            .into_iter()
            .filter(|(id, _)| *id != THIS_MAC_DESTINATION)
            .collect();
        cached.sort_by_key(|(_, c)| c.kind.is_remote());
        std::iter::once((THIS_MAC_DESTINATION, self.this_mac()))
            .chain(cached.into_iter().map(|(id, c)| (id, c.store)))
            .collect()
    }

    /// The first store holding the encrypted copy `sealed` whose destination is unlocked,
    /// with its identity; `Locked` with the first locked one; `None` if nobody has it.
    async fn sealed_holder(
        &self,
        sealed: &RepositoryPath,
    ) -> Result<
        Option<(
            Arc<dyn DestinationStore>,
            arka_application::storage::crypto::UnlockedIdentity,
        )>,
        StoreError,
    > {
        let Some(crypto) = &self.crypto else {
            return Ok(None);
        };
        let mut locked = None;
        for (id, store) in self.all_stores().await {
            if !matches!(store.exists(sealed).await, Ok(true)) {
                continue;
            }
            let Ok(Some(destination)) = self.destinations.get(id).await else {
                continue;
            };
            match crypto.keys.identity(&destination, &*store).await {
                Ok(Some(identity)) => return Ok(Some((store, identity))),
                Ok(None) => {
                    locked.get_or_insert(id);
                }
                Err(e) => tracing::debug!(destination = %id, error = %e, "keys not read"),
            }
        }
        match locked {
            Some(id) => Err(StoreError::Locked(id.to_string())),
            None => Ok(None),
        }
    }

    /// Decrypts the encrypted `sealed` of `store` into the scratch folder as `name`.
    async fn decrypt_to(
        &self,
        store: &dyn DestinationStore,
        identity: &arka_application::storage::crypto::UnlockedIdentity,
        sealed: &RepositoryPath,
        name: &str,
    ) -> Result<PathBuf, StoreError> {
        let Some(crypto) = &self.crypto else {
            return Err(StoreError::Unavailable("no encryption".into()));
        };
        let scratch = crypto.scratch.clone();
        tokio::task::spawn_blocking({
            let scratch = scratch.clone();
            move || crate::repository::fs_ops::create_private_dirs(&scratch)
        })
        .await
        .map_err(|e| StoreError::Io(e.to_string()))??;
        let (input, download) = match store.local_file(sealed) {
            Some(local) => (local, None),
            None => {
                let tmp = scratch.join(format!("{}.download", uuid::Uuid::now_v7().simple()));
                let mut reader = store.open(sealed).await?;
                let file = tokio::fs::File::create(&tmp)
                    .await
                    .map_err(|e| StoreError::Io(format!("{}: {e}", tmp.display())))?;
                let mut writer = crate::connectors::compat::TokioWrite(file);
                let copied = futures::io::copy(&mut reader, &mut writer).await;
                let closed = futures::io::AsyncWriteExt::close(&mut writer).await;
                if let Err(e) = copied.and(closed) {
                    let _ = tokio::fs::remove_file(&tmp).await;
                    return Err(StoreError::Io(e.to_string()));
                }
                (tmp.clone(), Some(tmp))
            }
        };
        let output = scratch.join(name);
        let result = crypto
            .keys
            .encryptor()
            .decrypt_file(identity, &input, &output)
            .await;
        if let Some(tmp) = download {
            let _ = tokio::fs::remove_file(&tmp).await;
        }
        result.map(|_| output).map_err(StoreError::from)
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
        // A destination that could not be asked is not a destination that says "no": if none
        // has the file and one failed to answer, that failure is the answer (restore and the
        // catalog must show "the server did not answer", not "the version does not exist").
        let mut failed: Option<StoreError> = None;
        match self.this_mac().exists(path).await {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(e) if e.is_transient() => failed = Some(e),
            Err(_) => {}
        }
        for store in self.others().await {
            match store.exists(path).await {
                Ok(true) => return Ok(true),
                Ok(false) => {}
                Err(e) if e.is_transient() && failed.is_none() => failed = Some(e),
                Err(_) => {}
            }
        }
        // Kept only encrypted: it exists (opening it may need the password).
        if self.crypto.is_some() && !path.is_sealed() {
            for (_, store) in self.all_stores().await {
                match store.exists(&path.sealed()).await {
                    Ok(true) => return Ok(true),
                    Ok(false) => {}
                    Err(e) if e.is_transient() && failed.is_none() => failed = Some(e),
                    Err(_) => {}
                }
            }
        }
        match failed {
            Some(e) => Err(e),
            None => Ok(false),
        }
    }

    async fn remove_orphans(&self, subdir: &RepoSubdir) -> Result<u32, StoreError> {
        self.this_mac().remove_orphans(subdir).await
    }

    async fn open(
        &self,
        path: &RepositoryPath,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        // A destination that could not be asked (a timeout, a server that is down) is not one
        // that says "no": its error is kept and returned if no copy can be read anywhere.
        let mut failed: Option<StoreError> = None;
        let first = match self.this_mac().open(path).await {
            Ok(reader) => return Ok(reader),
            Err(e) => {
                if e.is_transient() {
                    failed = Some(e.clone());
                }
                e
            }
        };
        for store in self.others().await {
            match store.exists(path).await {
                Ok(true) => match store.open(path).await {
                    Ok(reader) => return Ok(reader),
                    Err(e) if e.is_transient() && failed.is_none() => failed = Some(e),
                    Err(_) => {}
                },
                Ok(false) => {}
                Err(e) if e.is_transient() && failed.is_none() => failed = Some(e),
                Err(_) => {}
            }
        }
        if path.is_sealed() {
            return Err(failed.unwrap_or(first));
        }
        let sealed = path.sealed();
        let Some((store, identity)) = self.sealed_holder(&sealed).await? else {
            return Err(failed.unwrap_or(first));
        };
        let name = format!("{}-{}", uuid::Uuid::now_v7().simple(), path.file_name());
        let output = self.decrypt_to(&*store, &identity, &sealed, &name).await?;
        let file = tokio::fs::File::open(&output)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", output.display())))?;
        Ok(Box::new(Scratch {
            inner: crate::connectors::compat::TokioRead(file),
            path: output,
        }))
    }

    async fn decrypted_index(
        &self,
        version: &RepositoryPath,
    ) -> Result<Option<PathBuf>, StoreError> {
        let Some(crypto) = &self.crypto else {
            return Ok(None);
        };
        let sealed_version = version.sealed();
        // The encrypted sidecar, where an encrypted copy of the version is.
        let index_name =
            arka_application::ports::index_sidecar_name(sealed_version.file_name(), true);
        let sealed_index = match version.as_str().rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{index_name}"),
            None => index_name,
        };
        let sealed_index =
            RepositoryPath::new(sealed_index).map_err(|e| StoreError::Io(e.to_string()))?;
        let cached = crypto.scratch.join(format!(
            "{}.index.sqlite",
            version.as_str().replace(['/', '\\', ':'], "_")
        ));
        if tokio::fs::try_exists(&cached).await.unwrap_or(false) {
            return Ok(Some(cached));
        }
        let Some((store, identity)) = self.sealed_holder(&sealed_index).await? else {
            return Ok(None);
        };
        let name = cached
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.decrypt_to(&*store, &identity, &sealed_index, &name)
            .await
            .map(Some)
    }

    fn local_file(&self, path: &RepositoryPath) -> Option<PathBuf> {
        if let Some(found) = self.local_candidate(|s| s.local_file(path)) {
            return Some(found);
        }
        // Kept only encrypted: no clear file to read in place (`open` decrypts it).
        if self.crypto.is_some()
            && !path.is_sealed()
            && self
                .local_candidate(|s| s.local_file(&path.sealed()))
                .is_some()
        {
            return None;
        }
        // Not on this computer. With a remote destination that may hold it (SFTP, FTP, S3,
        // WebDAV), no path: the readers then `open` it (and copy it to the staging area)
        // instead of reading a file of Este Mac that is not there.
        if self
            .registry
            .cached()
            .iter()
            .any(|(_, c)| c.kind.is_remote())
        {
            return None;
        }
        self.this_mac().local_file(path)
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
