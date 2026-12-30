//! `RebuildCatalog` over every connected destination (RF-25, ADR-009): *Este Mac* first,
//! then each volume or server that answers. A version found in several places is reported
//! once, where it was found first.
//!
//! An encrypted copy (`.zip.age`) that the catalog of its destination does not describe
//! (issue #27) is described here, where the keys are: with its destination unlocked (or its
//! password remembered), the copy is decrypted into a private scratch folder (with its
//! encrypted sidecar index, `.index.sqlite.age`, when there is one) and described like a
//! clear one; locked, it stays unreadable, marked `locked` (unlock and rebuild again).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_application::ops::ports::{
    RepositoryScan, RepositoryScanner, ScannedVersion, SealedScan, UnreadableFile,
};
use arka_application::ports::{
    DestinationStore, INDEX_ZIP_ENTRY, PlanRepository, StoreError, index_sidecar_name,
};
use arka_application::storage::crypto::{DestinationKeys, UnlockedIdentity};
use arka_application::storage::dedup::DedupRepositories;
use arka_application::storage::ports::{DestinationRepository, DestinationStores};
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{ByteSize, DestinationId, Sha256};
use arka_domain::storage::Destination;
use async_trait::async_trait;

/// Why an encrypted copy of a locked destination is not described.
pub(crate) const SEALED_LOCKED: &str =
    "copia cifrada: desbloquea el destino y vuelve a reconstruir el registro";

/// What describing encrypted copies needs.
struct Unsealing {
    keys: Arc<DestinationKeys>,
    /// Private folder of the decrypted files (a subfolder per scan, removed after it).
    scratch: PathBuf,
}

/// See the module docs.
pub struct DestinationsScanner {
    this_mac: Arc<dyn RepositoryScanner>,
    destinations: Arc<dyn DestinationRepository>,
    stores: Arc<dyn DestinationStores>,
    /// The trees of the deduplicated versions (ADR-013 §7), looked for in the folder of
    /// every plan.
    dedup: Option<(Arc<dyn DedupRepositories>, Arc<dyn PlanRepository>)>,
    unsealing: Option<Unsealing>,
}

impl DestinationsScanner {
    #[must_use]
    pub fn new(
        this_mac: Arc<dyn RepositoryScanner>,
        destinations: Arc<dyn DestinationRepository>,
        stores: Arc<dyn DestinationStores>,
    ) -> Self {
        Self {
            this_mac,
            destinations,
            stores,
            dedup: None,
            unsealing: None,
        }
    }

    /// Describes the encrypted copies without a catalog entry with the identities unlocked
    /// in `keys`, decrypting into `scratch` (issue #27).
    #[must_use]
    pub fn with_keys(mut self, keys: Arc<DestinationKeys>, scratch: PathBuf) -> Self {
        self.unsealing = Some(Unsealing { keys, scratch });
        self
    }

    /// Also finds the trees of the deduplicated versions in the folders of the plans.
    #[must_use]
    pub fn with_dedup(
        mut self,
        dedup: Arc<dyn DedupRepositories>,
        plans: Arc<dyn PlanRepository>,
    ) -> Self {
        self.dedup = Some((dedup, plans));
        self
    }
}

#[async_trait]
impl RepositoryScanner for DestinationsScanner {
    async fn scan(&self) -> Result<RepositoryScan, StoreError> {
        let mut out = self.this_mac.scan().await?;
        let destinations = self
            .destinations
            .list()
            .await
            .map_err(|e| StoreError::Io(e.to_string()))?;
        if let Some(mac) = destinations.iter().find(|d| d.is_default())
            && let Ok(store) = self.stores.store(mac).await
        {
            self.unseal(mac, &*store, &mut out).await;
        }
        let mut seen: HashSet<String> = out
            .versions
            .iter()
            .map(|v| v.file.as_str().to_owned())
            .collect();
        // Destinations that could not be looked at: what they hold is unknown.
        // The disabled ones neither: nobody looks at them.
        let mut unscanned: HashSet<DestinationId> = destinations
            .iter()
            .filter(|d| !d.is_enabled())
            .map(Destination::id)
            .collect();
        // The trees (`.tree.zst`) of every connected destination, *Este Mac* included.
        if let Some((dedup, plans)) = &self.dedup {
            let folders: Vec<String> = plans
                .list()
                .await
                .map_err(|e| StoreError::Io(e.to_string()))?
                .iter()
                .map(|p| p.repo_subdir().as_str().to_owned())
                .collect();
            for d in destinations.iter().filter(|d| d.is_enabled()) {
                let Ok(store) = self.stores.store(d).await else {
                    unscanned.insert(d.id());
                    continue;
                };
                if !store.status().await.is_ok_and(|s| s.mounted) {
                    unscanned.insert(d.id());
                    continue;
                }
                match dedup.scan(d, &folders).await {
                    Ok(scan) => {
                        for mut v in scan.versions {
                            v.destination = (!d.is_default()).then(|| d.id());
                            if seen.insert(v.file.as_str().to_owned()) {
                                out.versions.push(v);
                            }
                        }
                        out.unreadable.extend(scan.unreadable);
                    }
                    Err(e) => {
                        tracing::info!(destination = %d.id(), error = %e, "trees not scanned");
                        unscanned.insert(d.id());
                    }
                }
            }
        }
        for d in destinations
            .iter()
            .filter(|d| !d.is_default() && d.is_enabled())
        {
            let Ok(store) = self.stores.store(d).await else {
                unscanned.insert(d.id());
                continue;
            };
            if !store.status().await.is_ok_and(|s| s.mounted) {
                unscanned.insert(d.id());
                continue;
            }
            let mut scan = match store.scan().await {
                Ok(scan) => scan,
                Err(e) => {
                    tracing::info!(destination = %d.id(), error = %e, "destination not scanned");
                    unscanned.insert(d.id());
                    continue;
                }
            };
            self.unseal(d, &*store, &mut scan).await;
            for mut v in scan.versions {
                if seen.insert(v.file.as_str().to_owned()) {
                    v.destination = Some(d.id());
                    out.versions.push(v);
                }
            }
            out.unreadable.extend(scan.unreadable);
        }
        out.unscanned.extend(unscanned);
        Ok(out)
    }
}

impl DestinationsScanner {
    /// Describes the encrypted copies `scan` could not read (issue #27): decrypted when
    /// `destination` is unlocked, marked `locked` otherwise.
    async fn unseal(
        &self,
        destination: &Destination,
        store: &dyn DestinationStore,
        scan: &mut RepositoryScan,
    ) {
        let Some(unsealing) = &self.unsealing else {
            return;
        };
        if !scan.unreadable.iter().any(is_sealed_version) {
            return;
        }
        let identity = match unsealing.keys.identity(destination, store).await {
            Ok(identity) => identity,
            Err(e) => {
                tracing::info!(destination = %destination.id(), error = %e, "keys not read while scanning");
                return;
            }
        };
        let Some(identity) = identity else {
            for u in scan.unreadable.iter_mut().filter(|u| is_sealed_version(u)) {
                u.reason = SEALED_LOCKED.to_owned();
                u.locked = true;
            }
            return;
        };
        let dir = unsealing
            .scratch
            .join(format!("scan-{}", uuid::Uuid::now_v7().simple()));
        let created = tokio::task::spawn_blocking({
            let dir = dir.clone();
            move || crate::repository::fs_ops::create_private_dirs(&dir)
        })
        .await;
        if !matches!(created, Ok(Ok(()))) {
            tracing::warn!(dir = %dir.display(), "scan folder not created");
            return;
        }
        let unreadable = std::mem::take(&mut scan.unreadable);
        for u in unreadable {
            if !is_sealed_version(&u) {
                scan.unreadable.push(u);
                continue;
            }
            match self
                .describe_sealed(destination, store, &identity, &u.file, &dir)
                .await
            {
                Ok(version) => scan.versions.push(version),
                Err(reason) => scan.unreadable.push(UnreadableFile::new(u.file, reason)),
            }
        }
        if let Err(e) = tokio::fs::remove_dir_all(&dir).await {
            tracing::debug!(dir = %dir.display(), error = %e, "scan folder not removed");
        }
    }

    /// One encrypted copy: decrypted (its SHA-256 is that of the clear zip, the one of the
    /// version), described from its decrypted index or from the zip, and recorded as sealed
    /// with the current key of the destination.
    async fn describe_sealed(
        &self,
        destination: &Destination,
        store: &dyn DestinationStore,
        identity: &UnlockedIdentity,
        file: &str,
        dir: &Path,
    ) -> Result<ScannedVersion, String> {
        let Some(unsealing) = &self.unsealing else {
            return Err(crate::ops::SEALED_WITHOUT_CATALOG.to_owned());
        };
        let key = destination
            .encryption()
            .map(|e| e.key.clone())
            .ok_or_else(|| "copia cifrada en un destino que ya no cifra".to_owned())?;
        let sealed = RepositoryPath::new(file).map_err(|e| e.to_string())?;
        let clear = sealed.unsealed();
        let stem = uuid::Uuid::now_v7().simple().to_string();
        let zip = dir.join(format!("{stem}.zip"));
        let index = dir.join(format!("{stem}.index.sqlite"));
        let result = async {
            let (input, download) = fetch(store, &sealed, dir).await?;
            let sealed_hash = tokio::task::spawn_blocking({
                let input = input.clone();
                move || crate::ops::hash_file(&input)
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
            let sealed_size = tokio::fs::metadata(&input).await.map(|m| m.len());
            let decrypted = unsealing
                .keys
                .encryptor()
                .decrypt_file(identity, &input, &zip)
                .await;
            if let Some(tmp) = download {
                remove_quiet(&tmp).await;
            }
            let clear_sha = decrypted.map_err(|e| format!("no se pudo descifrar: {e}"))?;
            let sealed_sha = Sha256::new(sealed_hash?).map_err(|e| e.to_string())?;
            let sealed_size = sealed_size.map_err(|e| e.to_string())?;
            let clear_size = tokio::fs::metadata(&zip)
                .await
                .map_err(|e| e.to_string())?
                .len();
            // The encrypted sidecar index, or the copy inside the zip.
            let index_name = index_sidecar_name(sealed.file_name(), true);
            let sidecar = match sealed.as_str().rsplit_once('/') {
                Some((parent, _)) => format!("{parent}/{index_name}"),
                None => index_name,
            };
            let mut has_index = false;
            if let Ok(sidecar) = RepositoryPath::new(&sidecar)
                && matches!(store.exists(&sidecar).await, Ok(true))
            {
                match fetch(store, &sidecar, dir).await {
                    Ok((input, download)) => {
                        has_index = unsealing
                            .keys
                            .encryptor()
                            .decrypt_file(identity, &input, &index)
                            .await
                            .is_ok();
                        if let Some(tmp) = download {
                            remove_quiet(&tmp).await;
                        }
                    }
                    Err(e) => {
                        tracing::debug!(file = sidecar.as_str(), error = %e, "index not read")
                    }
                }
            }
            if !has_index {
                has_index = tokio::task::spawn_blocking({
                    let zip = zip.clone();
                    let index = index.clone();
                    move || {
                        arka_engines::archive::extract_entry(&zip, INDEX_ZIP_ENTRY, &index)
                            .unwrap_or(false)
                    }
                })
                .await
                .unwrap_or(false);
            }
            let mut version = crate::ops::describe(
                clear.as_str(),
                clear_size,
                clear_sha,
                has_index.then_some(index.as_path()),
                Some(&zip),
            )
            .await?;
            version.sealed = Some(SealedScan {
                key,
                size: ByteSize::new(sealed_size),
                sha256: sealed_sha,
            });
            Ok(version)
        }
        .await;
        remove_quiet(&zip).await;
        remove_quiet(&index).await;
        result
    }
}

/// An encrypted zip copy (trees are scanned by the deduplicated repositories).
fn is_sealed_version(u: &UnreadableFile) -> bool {
    !u.locked && u.file.to_ascii_lowercase().ends_with(".zip.age")
}

/// The file `path` of `store` on this computer: in place on a volume, else downloaded into
/// `dir` (the second path, to remove after use).
async fn fetch(
    store: &dyn DestinationStore,
    path: &RepositoryPath,
    dir: &Path,
) -> Result<(PathBuf, Option<PathBuf>), String> {
    if let Some(local) = store.local_file(path).filter(|p| p.is_file()) {
        return Ok((local, None));
    }
    let tmp = dir.join(format!("{}.download", uuid::Uuid::now_v7().simple()));
    let copied = async {
        let mut reader = store.open(path).await.map_err(|e| e.to_string())?;
        let file = tokio::fs::File::create(&tmp)
            .await
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
        let mut writer = crate::connectors::compat::TokioWrite(file);
        futures::io::copy(&mut reader, &mut writer)
            .await
            .map_err(|e| e.to_string())?;
        futures::io::AsyncWriteExt::close(&mut writer)
            .await
            .map_err(|e| e.to_string())
    }
    .await;
    match copied {
        Ok(()) => Ok((tmp.clone(), Some(tmp))),
        Err(e) => {
            remove_quiet(&tmp).await;
            Err(format!("no se pudo descargar: {e}"))
        }
    }
}

async fn remove_quiet(path: &Path) {
    if let Err(e) = tokio::fs::remove_file(path).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::debug!(file = %path.display(), error = %e, "scan file not removed");
    }
}
