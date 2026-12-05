//! [`DestinationRegistry`] (`DestinationStores`): the store of each destination, built once
//! per location (OCP: one family per kind) and wrapped so the writes in flight are counted
//! (`EjectDestination` waits for them, SDD §6.11).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_application::files::ports::RemoteFs;
use arka_application::ops::ports::RepositoryScan;
use arka_application::ports::{
    BandwidthDirection, BandwidthGovernor, BandwidthScope, BrowseEntry, Delivery, DestinationStore,
    RepositoryStatus, SecretError, SecretStore, StoreError, StoredFile, TransferContext,
};
use arka_application::space::ports::SpaceProbe;
use arka_application::storage::objects::{
    ObjectKey, ObjectPrefix, RepositoryObjects, StoredObject,
};
use arka_application::storage::ports::{DestinationStores, VolumeWatcher};
use arka_domain::catalog::RepositoryPath;
use arka_domain::inventory::{AccessKind, SecretRef};
use arka_domain::shared::{ByteSize, DestinationId, Sha256};
use arka_domain::storage::{Destination, DestinationKind, DestinationLocation, FileSystemKind};
use arka_domain::tasks::RepoSubdir;
use async_trait::async_trait;
use futures::io::AsyncRead;
use secrecy::SecretString;
use tokio::sync::Notify;

use super::objects::{CloudObjects, RemoteObjects, VolumeObjects};
use super::remote_store::RemoteDestinationStore;
use super::volume_store::MountedVolumeStore;
use crate::connectors::{FtpConnector, SftpConnector};
use crate::repository::VolumeDestination;
use crate::space::{FtpAvblProbe, SftpStatvfsProbe};

/// The longest `wait_idle` waits for the writes of a destination.
pub const IDLE_WAIT_LIMIT: Duration = Duration::from_secs(600);

/// Writes in flight to one destination.
#[derive(Default)]
pub struct WriteGate {
    in_flight: AtomicUsize,
    idle: Notify,
}

impl WriteGate {
    fn enter(self: &Arc<Self>) -> GateGuard {
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        GateGuard { gate: self.clone() }
    }

    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::SeqCst)
    }

    /// Returns when nothing is being written (or after `limit`). `true` if it is idle.
    pub async fn wait_idle(&self, limit: Duration) -> bool {
        let wait = async {
            loop {
                let notified = self.idle.notified();
                if self.in_flight() == 0 {
                    return;
                }
                notified.await;
            }
        };
        tokio::time::timeout(limit, wait).await.is_ok()
    }
}

struct GateGuard {
    gate: Arc<WriteGate>,
}

impl Drop for GateGuard {
    fn drop(&mut self) {
        if self.gate.in_flight.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.gate.idle.notify_waiters();
        }
    }
}

/// The bandwidth limits of a network destination (SDD §10.17): the general one and its own.
#[derive(Clone)]
pub struct DestinationLimiter {
    governor: Arc<dyn BandwidthGovernor>,
    scopes: [BandwidthScope; 2],
}

impl DestinationLimiter {
    #[must_use]
    pub fn new(governor: Arc<dyn BandwidthGovernor>, destination: DestinationId) -> Self {
        Self {
            governor,
            scopes: [
                BandwidthScope::General,
                BandwidthScope::Destination(destination),
            ],
        }
    }

    fn ctx(&self, ctx: &TransferContext, direction: BandwidthDirection) -> TransferContext {
        ctx.with_throttle(self.governor.throttle(&self.scopes, direction))
    }

    fn reader(
        &self,
        reader: Box<dyn AsyncRead + Unpin + Send>,
        ctx: Option<&TransferContext>,
    ) -> Box<dyn AsyncRead + Unpin + Send> {
        let ctx = match ctx {
            Some(ctx) => self.ctx(ctx, BandwidthDirection::Download),
            None => TransferContext::detached(tokio_util::sync::CancellationToken::new())
                .with_throttle(
                    self.governor
                        .throttle(&self.scopes, BandwidthDirection::Download),
                ),
        };
        crate::bandwidth::throttled_reader(reader, &ctx)
    }
}

/// A store whose writes are counted by its destination's [`WriteGate`] and whose transfers
/// go through its bandwidth limits, when it has them.
pub struct TrackedStore {
    inner: Arc<dyn DestinationStore>,
    gate: Arc<WriteGate>,
    limiter: Option<DestinationLimiter>,
}

impl TrackedStore {
    #[must_use]
    pub fn new(inner: Arc<dyn DestinationStore>, gate: Arc<WriteGate>) -> Self {
        Self {
            inner,
            gate,
            limiter: None,
        }
    }

    #[must_use]
    pub fn limited(mut self, limiter: Option<DestinationLimiter>) -> Self {
        self.limiter = limiter;
        self
    }
}

#[async_trait]
impl DestinationStore for TrackedStore {
    async fn status(&self) -> Result<RepositoryStatus, StoreError> {
        self.inner.status().await
    }

    async fn free_space(&self) -> Result<ByteSize, StoreError> {
        self.inner.free_space().await
    }

    async fn store(
        &self,
        file: &Path,
        target: &RepositoryPath,
        sha256: &Sha256,
        delivery: Delivery,
        ctx: &TransferContext,
    ) -> Result<StoredFile, StoreError> {
        let _guard = self.gate.enter();
        match &self.limiter {
            Some(limiter) => {
                let ctx = limiter.ctx(ctx, BandwidthDirection::Upload);
                self.inner.store(file, target, sha256, delivery, &ctx).await
            }
            None => self.inner.store(file, target, sha256, delivery, ctx).await,
        }
    }

    async fn read_meta(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.read_meta(name).await
    }

    async fn remove_meta(&self, name: &str) -> Result<(), StoreError> {
        let _guard = self.gate.enter();
        self.inner.remove_meta(name).await
    }

    async fn write_meta(&self, name: &str, bytes: Vec<u8>) -> Result<(), StoreError> {
        let _guard = self.gate.enter();
        self.inner.write_meta(name, bytes).await
    }

    async fn delete(&self, path: &RepositoryPath) -> Result<(), StoreError> {
        let _guard = self.gate.enter();
        self.inner.delete(path).await
    }

    async fn store_index(
        &self,
        file: &Path,
        version: &RepositoryPath,
        delivery: Delivery,
    ) -> Result<(), StoreError> {
        let _guard = self.gate.enter();
        self.inner.store_index(file, version, delivery).await
    }

    fn index_file(&self, version: &RepositoryPath) -> Option<PathBuf> {
        self.inner.index_file(version)
    }

    async fn exists(&self, path: &RepositoryPath) -> Result<bool, StoreError> {
        self.inner.exists(path).await
    }

    async fn remove_orphans(&self, subdir: &RepoSubdir) -> Result<u32, StoreError> {
        let _guard = self.gate.enter();
        self.inner.remove_orphans(subdir).await
    }

    async fn open(
        &self,
        path: &RepositoryPath,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let reader = self.inner.open(path).await?;
        Ok(match &self.limiter {
            Some(limiter) => limiter.reader(reader, None),
            None => reader,
        })
    }

    fn local_file(&self, path: &RepositoryPath) -> Option<PathBuf> {
        self.inner.local_file(path)
    }

    async fn browse(&self, dir: &str) -> Result<Vec<BrowseEntry>, StoreError> {
        self.inner.browse(dir).await
    }

    async fn scan(&self) -> Result<RepositoryScan, StoreError> {
        self.inner.scan().await
    }

    fn file_system(&self) -> Option<FileSystemKind> {
        self.inner.file_system()
    }

    async fn checksum(&self, path: &RepositoryPath) -> Result<Option<Sha256>, StoreError> {
        self.inner.checksum(path).await
    }
}

/// The objects of a destination whose writes are counted by its [`WriteGate`] and whose
/// transfers go through its bandwidth limits (like [`TrackedStore`]).
pub struct TrackedObjects {
    inner: Arc<dyn RepositoryObjects>,
    gate: Arc<WriteGate>,
    limiter: Option<DestinationLimiter>,
}

impl TrackedObjects {
    #[must_use]
    pub fn new(inner: Arc<dyn RepositoryObjects>, gate: Arc<WriteGate>) -> Self {
        Self {
            inner,
            gate,
            limiter: None,
        }
    }

    #[must_use]
    pub fn limited(mut self, limiter: Option<DestinationLimiter>) -> Self {
        self.limiter = limiter;
        self
    }
}

#[async_trait]
impl RepositoryObjects for TrackedObjects {
    async fn put(
        &self,
        key: &ObjectKey,
        file: &Path,
        ctx: &TransferContext,
    ) -> Result<StoredObject, StoreError> {
        let _guard = self.gate.enter();
        match &self.limiter {
            Some(limiter) => {
                let ctx = limiter.ctx(ctx, BandwidthDirection::Upload);
                self.inner.put(key, file, &ctx).await
            }
            None => self.inner.put(key, file, ctx).await,
        }
    }

    async fn put_bytes(&self, key: &ObjectKey, bytes: Vec<u8>) -> Result<StoredObject, StoreError> {
        let _guard = self.gate.enter();
        self.inner.put_bytes(key, bytes).await
    }

    async fn get(
        &self,
        key: &ObjectKey,
        ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let reader = self.inner.get(key, ctx).await?;
        Ok(match &self.limiter {
            Some(limiter) => limiter.reader(reader, Some(ctx)),
            None => reader,
        })
    }

    async fn get_range(
        &self,
        key: &ObjectKey,
        offset: u64,
        len: u64,
        ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let reader = self.inner.get_range(key, offset, len, ctx).await?;
        Ok(match &self.limiter {
            Some(limiter) => limiter.reader(reader, Some(ctx)),
            None => reader,
        })
    }

    async fn stat(&self, key: &ObjectKey) -> Result<Option<StoredObject>, StoreError> {
        self.inner.stat(key).await
    }

    async fn list(&self, prefix: &ObjectPrefix) -> Result<Vec<StoredObject>, StoreError> {
        self.inner.list(prefix).await
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), StoreError> {
        let _guard = self.gate.enter();
        self.inner.delete(key).await
    }

    async fn remove_orphans(&self) -> Result<u32, StoreError> {
        let _guard = self.gate.enter();
        self.inner.remove_orphans().await
    }

    fn local_path(&self, key: &ObjectKey) -> Option<PathBuf> {
        self.inner.local_path(key)
    }
}

/// A cached store and what it was built for.
#[derive(Clone)]
pub(crate) struct Cached {
    pub(crate) kind: DestinationKind,
    location: DestinationLocation,
    pub(crate) store: Arc<dyn DestinationStore>,
    objects: Arc<dyn RepositoryObjects>,
}

/// A [`SecretStore`] that answers with the credentials typed in the destination wizard first
/// and the keychain otherwise. It only **reads**: browsing a draft never writes a secret.
struct DraftSecrets {
    inner: Arc<dyn SecretStore>,
    overrides: Vec<(SecretRef, SecretString)>,
}

impl DraftSecrets {
    fn new(inner: Arc<dyn SecretStore>, overrides: &[(SecretRef, SecretString)]) -> Self {
        Self {
            inner,
            overrides: overrides.to_vec(),
        }
    }
}

#[async_trait]
impl SecretStore for DraftSecrets {
    async fn put(&self, reference: &SecretRef, secret: &SecretString) -> Result<(), SecretError> {
        self.inner.put(reference, secret).await
    }

    async fn get(&self, reference: &SecretRef) -> Result<SecretString, SecretError> {
        match self.overrides.iter().find(|(r, _)| r == reference) {
            Some((_, secret)) => Ok(secret.clone()),
            None => self.inner.get(reference).await,
        }
    }

    async fn delete(&self, reference: &SecretRef) -> Result<(), SecretError> {
        self.inner.delete(reference).await
    }
}

/// See the module docs.
pub struct DestinationRegistry {
    this_mac: Arc<VolumeDestination>,
    volumes: Arc<dyn VolumeWatcher>,
    secrets: Arc<dyn SecretStore>,
    sftp: Arc<SftpConnector>,
    ftp: Arc<FtpConnector>,
    /// one HTTP client (and its keep-alive pool) for every S3 and WebDAV store.
    http: arka_engines::cloud::http::HttpClient,
    cache: Mutex<HashMap<DestinationId, Cached>>,
    gates: Mutex<HashMap<DestinationId, Arc<WriteGate>>>,
    /// The bandwidth limits of the network destinations (SDD §10.17).
    governor: Option<Arc<dyn BandwidthGovernor>>,
}

impl std::fmt::Debug for DestinationRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DestinationRegistry")
            .field("cached", &self.cached().len())
            .finish_non_exhaustive()
    }
}

impl DestinationRegistry {
    /// With its own SFTP and FTP connectors (use [`Self::with_connectors`] to share the
    /// app's sessions).
    #[must_use]
    pub fn new(
        this_mac: Arc<VolumeDestination>,
        volumes: Arc<dyn VolumeWatcher>,
        secrets: Arc<dyn SecretStore>,
    ) -> Self {
        Self {
            this_mac,
            volumes,
            secrets,
            sftp: Arc::new(SftpConnector::new()),
            ftp: Arc::new(FtpConnector::new()),
            http: arka_engines::cloud::http::HttpClient::new(),
            cache: Mutex::new(HashMap::new()),
            gates: Mutex::new(HashMap::new()),
            governor: None,
        }
    }

    /// Network destinations go through the bandwidth limits of `governor`.
    #[must_use]
    pub fn with_governor(mut self, governor: Arc<dyn BandwidthGovernor>) -> Self {
        self.governor = Some(governor);
        self
    }

    #[must_use]
    pub fn with_connectors(mut self, sftp: Arc<SftpConnector>, ftp: Arc<FtpConnector>) -> Self {
        self.sftp = sftp;
        self.ftp = ftp;
        self
    }

    fn gate(&self, id: DestinationId) -> Arc<WriteGate> {
        self.gates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(id)
            .or_default()
            .clone()
    }

    /// The writes in flight to a destination.
    #[must_use]
    pub fn in_flight(&self, id: DestinationId) -> usize {
        self.gate(id).in_flight()
    }

    /// The stores built so far (`CatalogReadStore` routes reads through them).
    pub(crate) fn cached(&self) -> Vec<(DestinationId, Cached)> {
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(id, c)| (*id, c.clone()))
            .collect()
    }

    /// The *Este Mac* store (tracked).
    #[must_use]
    pub fn this_mac(&self) -> Arc<dyn DestinationStore> {
        Arc::new(TrackedStore::new(
            self.this_mac.clone(),
            self.gate(arka_domain::storage::THIS_MAC_DESTINATION),
        ))
    }

    /// The store of a destination and the objects of its deduplicated repository, over the
    /// same connections (both tracked by its write gate).
    fn build(&self, destination: &Destination) -> Result<Cached, StoreError> {
        self.build_with(destination, &self.secrets)
    }

    /// [`Self::build`] reading the secrets from `secrets` (a draft typed in the wizard).
    fn build_with(
        &self,
        destination: &Destination,
        secrets: &Arc<dyn SecretStore>,
    ) -> Result<Cached, StoreError> {
        let (inner, objects): (Arc<dyn DestinationStore>, Arc<dyn RepositoryObjects>) =
            match destination.location() {
                DestinationLocation::ThisMac => (
                    self.this_mac.clone(),
                    Arc::new(VolumeObjects::this_mac(self.this_mac.clone())),
                ),
                DestinationLocation::Volume { volume, root, .. } => {
                    let store = Arc::new(MountedVolumeStore::new(
                        volume.clone(),
                        root.clone(),
                        self.volumes.clone(),
                    ));
                    (store.clone(), Arc::new(VolumeObjects::volume(store)))
                }
                DestinationLocation::Remote { host, access, root } => {
                    let (fs, probe): (Arc<dyn RemoteFs>, Arc<dyn SpaceProbe>) = match access.kind()
                    {
                        AccessKind::Sftp => (
                            self.sftp.clone(),
                            Arc::new(SftpStatvfsProbe::new(self.sftp.clone())),
                        ),
                        AccessKind::Ftp => (
                            self.ftp.clone(),
                            Arc::new(FtpAvblProbe::new(self.ftp.clone())),
                        ),
                        other => {
                            return Err(StoreError::Unavailable(format!(
                                "a {other} access cannot be a destination"
                            )));
                        }
                    };
                    let store = Arc::new(RemoteDestinationStore::new(
                        destination.id(),
                        host.clone(),
                        access.clone(),
                        root.clone(),
                        fs,
                        Some(probe),
                        secrets.clone(),
                    ));
                    (store.clone(), Arc::new(RemoteObjects::new(store)))
                }
                location
                @ (DestinationLocation::S3 { .. } | DestinationLocation::WebDav { .. }) => {
                    let store = Arc::new(super::cloud_store::CloudDestinationStore::new(
                        destination.id(),
                        location,
                        secrets.clone(),
                        self.http.clone(),
                    )?);
                    (store.clone(), Arc::new(CloudObjects::new(store)))
                }
            };
        let gate = self.gate(destination.id());
        // This Mac and the volumes mounted here are never limited.
        let limiter = self
            .governor
            .clone()
            .filter(|_| arka_application::bandwidth::destination_is_limitable(destination))
            .map(|g| DestinationLimiter::new(g, destination.id()));
        Ok(Cached {
            kind: destination.kind(),
            location: destination.location().clone(),
            store: Arc::new(TrackedStore::new(inner, gate.clone()).limited(limiter.clone())),
            objects: Arc::new(TrackedObjects::new(objects, gate).limited(limiter)),
        })
    }

    /// The cached store and objects of a destination (built on first use or when its
    /// location changed).
    fn resolve(&self, destination: &Destination) -> Result<Cached, StoreError> {
        if destination.is_removed() {
            return Err(StoreError::Unavailable(format!(
                "{} was removed",
                destination.name()
            )));
        }
        let id = destination.id();
        if let Some(cached) = self
            .cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id)
            .filter(|c| c.location == *destination.location() && c.kind == destination.kind())
        {
            return Ok(cached.clone());
        }
        let built = self.build(destination)?;
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, built.clone());
        Ok(built)
    }
}

#[async_trait]
impl DestinationStores for DestinationRegistry {
    async fn store(
        &self,
        destination: &Destination,
    ) -> Result<Arc<dyn DestinationStore>, StoreError> {
        self.resolve(destination).map(|c| c.store)
    }

    async fn store_with_secrets(
        &self,
        destination: &Destination,
        secrets: &[(SecretRef, SecretString)],
    ) -> Result<Arc<dyn DestinationStore>, StoreError> {
        // Not cached: the draft has a transient id and its credentials are not stored.
        let secrets: Arc<dyn SecretStore> =
            Arc::new(DraftSecrets::new(self.secrets.clone(), secrets));
        Ok(self.build_with(destination, &secrets)?.store)
    }

    async fn objects(
        &self,
        destination: &Destination,
    ) -> Result<Arc<dyn RepositoryObjects>, StoreError> {
        self.resolve(destination).map(|c| c.objects)
    }

    fn forget(&self, destination: DestinationId) {
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&destination);
    }

    async fn wait_idle(&self, destination: DestinationId) {
        let gate = self.gate(destination);
        if gate.in_flight() > 0 {
            tracing::info!(%destination, writes = gate.in_flight(), "waiting for the writes before ejecting");
        }
        if !gate.wait_idle(IDLE_WAIT_LIMIT).await {
            tracing::warn!(%destination, "writes still in flight after the wait limit");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn draft_secrets_answer_from_memory_first() {
        let inner = Arc::new(crate::secrets::MemorySecretStore::new());
        let kept = SecretRef::new("arka/d/sftp/password").unwrap();
        let draft = SecretRef::new("arka/new/sftp/password").unwrap();
        inner
            .put(&kept, &SecretString::from("stored"))
            .await
            .unwrap();
        let overlay = DraftSecrets::new(
            inner,
            &[
                (kept.clone(), SecretString::from("draft")),
                (draft.clone(), SecretString::from("typed")),
            ],
        );
        assert_eq!(
            secrecy::ExposeSecret::expose_secret(&overlay.get(&kept).await.unwrap()),
            "draft"
        );
        assert_eq!(
            secrecy::ExposeSecret::expose_secret(&overlay.get(&draft).await.unwrap()),
            "typed"
        );
        let missing = SecretRef::new("arka/x/sftp/password").unwrap();
        assert!(overlay.get(&missing).await.is_err(), "the keychain decides");
    }

    #[tokio::test]
    async fn wait_idle_waits_for_the_writes() {
        let gate = Arc::new(WriteGate::default());
        assert!(gate.wait_idle(Duration::from_millis(10)).await);
        let guard = gate.enter();
        assert!(!gate.wait_idle(Duration::from_millis(20)).await, "busy");
        let waiter = {
            let gate = gate.clone();
            tokio::spawn(async move { gate.wait_idle(Duration::from_secs(5)).await })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        drop(guard);
        assert!(waiter.await.unwrap());
        assert_eq!(gate.in_flight(), 0);
    }
}
