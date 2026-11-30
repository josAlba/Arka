//! [`CloudDestinationStore`]: a destination on S3-compatible object storage or on a WebDAV
//! server (SDD §11.4, RF-36), over [`ObjectBackend`].
//!
//! - **Atomic**: S3 makes an object visible only once its `PutObject` or
//!   `CompleteMultipartUpload` succeeds (a failed multipart upload is aborted, and
//!   `remove_orphans` aborts the ones a crash left behind with `ListMultipartUploads`);
//!   WebDAV uploads to a hidden `.partial` name and `MOVE`s it (`Overwrite: F`).
//! - The `.sha256` sidecar is written before the version and removed if the version fails;
//!   the size of the written object is checked against the local one.
//! - **Checksums** (`checksum`): S3 gives the SHA-256 it verified on upload for objects
//!   written in one `PutObject` (up to one part) when the provider keeps it; a multipart
//!   object (or WebDAV) has none: its integrity rests on the SHA-256 signed for every part
//!   (S3), the atomic completion and the size.
//! - The credentials are read from the keychain for each operation (a changed secret applies
//!   at once) and never logged. TLS is required (loopback `http://` excepted, SDD §16).
//! - Credentials or permissions refused (`401/403`), a missing bucket or collection →
//!   [`StoreError::Denied`]; the network and `5xx` (after the retries) →
//!   [`StoreError::Unavailable`].

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_application::ops::ports::{RepositoryScan, UnreadableFile};
use arka_application::ports::{
    BrowseEntry, Delivery, DestinationStore, META_DIR, RepositoryStatus, SecretStore, StoreError,
    StoredFile, Transfer, TransferContext, index_sidecar_name, valid_meta_name,
};
use arka_domain::catalog::RepositoryPath;
use arka_domain::inventory::SecretRef;
use arka_domain::shared::{ByteSize, DestinationId, Sha256};
use arka_domain::storage::{DestinationLocation, HttpsUrl};
use arka_domain::tasks::RepoSubdir;
use arka_engines::EngineError;
use arka_engines::cloud::http::{HttpClient, Origin};
use arka_engines::cloud::s3::{S3Client, S3Config};
use arka_engines::cloud::sigv4::Credentials;
use arka_engines::cloud::webdav::{WebDavClient, WebDavConfig};
use async_trait::async_trait;
use bytes::Bytes;
use futures::io::AsyncRead;

use super::cloud_backends::{ObjectBackend, S3Backend, WebDavBackend};
use crate::connectors::compat::TokioRead;
use crate::repository::fs_ops::MARKER_FILE;

/// Biggest file of `.arka/` read back.
const META_LIMIT: usize = 64 * 1024 * 1024;
/// An unfinished S3 upload younger than this may belong to a delivery in flight elsewhere:
/// `remove_orphans` leaves it.
pub const ABORT_GRACE: Duration = Duration::from_secs(15 * 60);

/// An engine error as the destinations classify it.
#[must_use]
pub fn cloud_error(e: &EngineError) -> StoreError {
    let message = e.to_string();
    match e {
        EngineError::Cancelled => StoreError::Io("delivery cancelled".into()),
        EngineError::Auth(_)
        | EngineError::PermissionDenied(_)
        | EngineError::Tls(_)
        | EngineError::HostKeyMismatch { .. }
        | EngineError::UntrustedCertificate { .. }
        | EngineError::HostKeyUnconfirmed { .. } => StoreError::Denied(message),
        EngineError::NotFound(m) if m.contains("NoSuchBucket") || m.contains("bucket") => {
            StoreError::Denied(message)
        }
        EngineError::NotFound(_) => StoreError::NotFound(message),
        EngineError::Network(_) | EngineError::Timeout(_) | EngineError::Lock(_) => {
            StoreError::Unavailable(message)
        }
        EngineError::DiskFull(_) => StoreError::DiskFull(message),
        EngineError::InvalidInput(m) if m.starts_with("too large") => StoreError::TooLarge(message),
        _ => StoreError::Io(message),
    }
}

fn sidecar_line(sha256: &Sha256, name: &str) -> Bytes {
    Bytes::from(format!(
        "{}  {name}\n",
        sha256.as_str().to_ascii_lowercase()
    ))
}

/// How the store reaches the service: the configuration without the secret, read from the
/// keychain for each operation.
#[derive(Debug, Clone)]
enum Target {
    S3 {
        endpoint: Origin,
        base_path: String,
        region: String,
        bucket: String,
        prefix: String,
        path_style: bool,
        access_key: String,
        secret: SecretRef,
    },
    WebDav {
        url: HttpsUrl,
        root: String,
        user: String,
        secret: SecretRef,
    },
}

fn origin_of(url: &HttpsUrl) -> Origin {
    Origin {
        tls: url.is_tls(),
        host: url.host().to_owned(),
        port: url.port(),
    }
}

/// Removes a key from the uploads in flight when dropped.
pub(crate) struct Busy<'a> {
    set: &'a Mutex<HashSet<String>>,
    key: String,
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.set
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.key);
    }
}

/// See the module docs.
pub struct CloudDestinationStore {
    id: DestinationId,
    target: Target,
    secrets: Arc<dyn SecretStore>,
    http: HttpClient,
    /// Repository paths being uploaded by this process (never cleaned as orphans).
    busy: Mutex<HashSet<String>>,
    abort_grace: Duration,
}

impl std::fmt::Debug for CloudDestinationStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudDestinationStore")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl CloudDestinationStore {
    /// The store of an `S3` or `WebDav` location (`Unavailable` for any other).
    pub fn new(
        id: DestinationId,
        location: &DestinationLocation,
        secrets: Arc<dyn SecretStore>,
        http: HttpClient,
    ) -> Result<Self, StoreError> {
        let target = match location {
            DestinationLocation::S3 {
                endpoint,
                region,
                bucket,
                prefix,
                path_style,
                access_key,
                secret,
                ..
            } => {
                let (origin, base_path) = match endpoint {
                    Some(url) => (origin_of(url), url.path().to_owned()),
                    // Amazon S3: the regional endpoint.
                    None => (
                        Origin {
                            tls: true,
                            host: format!("s3.{}.amazonaws.com", region.as_str()),
                            port: 443,
                        },
                        String::new(),
                    ),
                };
                Target::S3 {
                    endpoint: origin,
                    base_path,
                    region: region.as_str().to_owned(),
                    bucket: bucket.as_str().to_owned(),
                    prefix: prefix.as_str().to_owned(),
                    // Dots or capitals break virtual-hosted URLs.
                    path_style: *path_style || !bucket.dns_safe(),
                    access_key: access_key.as_str().to_owned(),
                    secret: secret.clone(),
                }
            }
            DestinationLocation::WebDav {
                url,
                root,
                user,
                secret,
            } => Target::WebDav {
                url: url.clone(),
                root: root.as_str().to_owned(),
                user: user.as_str().to_owned(),
                secret: secret.clone(),
            },
            other => {
                return Err(StoreError::Unavailable(format!(
                    "a {} location is not a cloud destination",
                    other.as_str()
                )));
            }
        };
        Ok(Self {
            id,
            target,
            secrets,
            http,
            busy: Mutex::new(HashSet::new()),
            abort_grace: ABORT_GRACE,
        })
    }

    /// Unfinished uploads younger than `grace` are left by `remove_orphans` (tests: zero).
    #[must_use]
    pub const fn with_abort_grace(mut self, grace: Duration) -> Self {
        self.abort_grace = grace;
        self
    }

    /// How long an unfinished upload is left by `remove_orphans`.
    pub(crate) const fn abort_grace(&self) -> Duration {
        self.abort_grace
    }

    pub(crate) async fn backend(&self) -> Result<Box<dyn ObjectBackend>, StoreError> {
        let secret = |r: &SecretRef| {
            let r = r.clone();
            let secrets = self.secrets.clone();
            async move {
                secrets
                    .get(&r)
                    .await
                    .map_err(|e| StoreError::Denied(format!("secret missing: {e}")))
            }
        };
        Ok(match &self.target {
            Target::S3 {
                endpoint,
                base_path,
                region,
                bucket,
                prefix,
                path_style,
                access_key,
                secret: reference,
            } => Box::new(S3Backend {
                client: S3Client::new(
                    self.http.clone(),
                    S3Config {
                        endpoint: endpoint.clone(),
                        base_path: base_path.clone(),
                        bucket: bucket.clone(),
                        path_style: *path_style,
                        credentials: Credentials {
                            access_key: access_key.clone(),
                            secret_key: secret(reference).await?,
                            region: region.clone(),
                        },
                    },
                ),
                prefix: prefix.trim_matches('/').to_owned(),
            }),
            Target::WebDav {
                url,
                root,
                user,
                secret: reference,
            } => Box::new(WebDavBackend {
                client: WebDavClient::new(
                    self.http.clone(),
                    WebDavConfig {
                        origin: origin_of(url),
                        base_path: url.path().to_owned(),
                        user: user.clone(),
                        password: secret(reference).await?,
                    },
                ),
                url: url.to_string(),
                root: root.trim_matches('/').to_owned(),
            }),
        })
    }

    pub(crate) fn mark_busy(&self, key: &str) -> Busy<'_> {
        self.busy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned());
        Busy {
            set: &self.busy,
            key: key.to_owned(),
        }
    }

    pub(crate) fn busy_now(&self) -> HashSet<String> {
        self.busy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The repository marker (`.arka-repository.json`), written once.
    pub(crate) async fn ensure_marker(
        &self,
        backend: &dyn ObjectBackend,
    ) -> Result<(), StoreError> {
        if backend
            .size(MARKER_FILE)
            .await
            .map_err(|e| cloud_error(&e))?
            .is_some()
        {
            return Ok(());
        }
        let content = serde_json::json!({
            "format": "arka-repository",
            "format_version": 1,
            "repository_id": self.id.to_string(),
            "created_at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "app_version": env!("CARGO_PKG_VERSION"),
        });
        let text = serde_json::to_string_pretty(&content)
            .map_err(|e| StoreError::Io(format!("repository marker: {e}")))?;
        backend
            .put_bytes(MARKER_FILE, Bytes::from(format!("{text}\n")))
            .await
            .map_err(|e| cloud_error(&e))
    }

    async fn remove_quiet(backend: &dyn ObjectBackend, rel: &str) {
        if let Err(e) = backend.delete(rel).await {
            tracing::debug!(error = %e, "cloud: file not removed");
        }
    }

    fn meta_path(name: &str) -> Result<String, StoreError> {
        if !valid_meta_name(name) {
            return Err(StoreError::Io(format!("invalid file name .arka/{name}")));
        }
        Ok(format!("{META_DIR}/{name}"))
    }
}

#[async_trait]
impl DestinationStore for CloudDestinationStore {
    async fn status(&self) -> Result<RepositoryStatus, StoreError> {
        let backend = self.backend().await?;
        let root = std::path::PathBuf::from(backend.describe());
        match backend
            .reach(&tokio_util::sync::CancellationToken::new())
            .await
        {
            Ok(quota) => {
                let (total, free) = quota.unwrap_or((0, 0));
                Ok(RepositoryStatus {
                    root,
                    mounted: true,
                    total: ByteSize::new(total),
                    free: ByteSize::new(free.min(total)),
                })
            }
            Err(e) => match cloud_error(&e) {
                StoreError::Unavailable(_) => Ok(RepositoryStatus {
                    root,
                    mounted: false,
                    total: ByteSize::ZERO,
                    free: ByteSize::ZERO,
                }),
                // A missing bucket or collection cannot hold copies: permanent.
                StoreError::NotFound(m) => Err(StoreError::Denied(m)),
                other => Err(other),
            },
        }
    }

    /// Object storage has no free space (its maximum space limits it, SDD §6.11.3); a
    /// WebDAV quota does.
    async fn free_space(&self) -> Result<ByteSize, StoreError> {
        let backend = self.backend().await?;
        let quota = backend
            .reach(&tokio_util::sync::CancellationToken::new())
            .await
            .map_err(|e| cloud_error(&e))?;
        Ok(quota.map_or(ByteSize::new(u64::MAX), |(_, free)| ByteSize::new(free)))
    }

    async fn store(
        &self,
        file: &Path,
        target: &RepositoryPath,
        sha256: &Sha256,
        _delivery: Delivery,
        ctx: &TransferContext,
    ) -> Result<StoredFile, StoreError> {
        if ctx.is_cancelled() {
            return Err(StoreError::Io("delivery cancelled".into()));
        }
        let size = tokio::fs::metadata(file)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", file.display())))?
            .len();
        let backend = self.backend().await?;
        let rel = target.as_str();
        if backend
            .size(rel)
            .await
            .map_err(|e| cloud_error(&e))?
            .is_some()
        {
            return Err(StoreError::Io(format!("{target} already exists")));
        }
        self.ensure_marker(&*backend).await?;
        let _busy = self.mark_busy(rel);
        let sidecar = format!("{rel}.sha256");
        backend
            .put_bytes(&sidecar, sidecar_line(sha256, target.file_name()))
            .await
            .map_err(|e| cloud_error(&e))?;
        let progress_ctx = ctx.clone();
        let progress: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |bytes| {
            progress_ctx.report(Transfer {
                bytes,
                items: 0,
                current_item: None,
            });
        });
        if let Err(e) = backend
            .put_file(
                rel,
                file,
                size,
                false,
                progress,
                crate::bandwidth::ctx_pace(ctx),
                &ctx.cancel,
            )
            .await
        {
            Self::remove_quiet(&*backend, &sidecar).await;
            return Err(cloud_error(&e));
        }
        let written = backend.size(rel).await.map_err(|e| cloud_error(&e))?;
        if written != Some(size) {
            Self::remove_quiet(&*backend, rel).await;
            Self::remove_quiet(&*backend, &sidecar).await;
            return Err(StoreError::Io(format!(
                "{target}: wrote {} of {size} bytes",
                written.unwrap_or(0)
            )));
        }
        Ok(StoredFile {
            path: target.clone(),
            size: ByteSize::new(size),
        })
    }

    async fn delete(&self, path: &RepositoryPath) -> Result<(), StoreError> {
        let backend = self.backend().await?;
        let rel = path.as_str();
        if !backend.delete(rel).await.map_err(|e| cloud_error(&e))? {
            return Err(StoreError::NotFound(format!("{path}")));
        }
        Self::remove_quiet(&*backend, &format!("{rel}.sha256")).await;
        let index = index_sidecar_name(path.file_name(), path.is_sealed());
        let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
        let index = if dir.is_empty() {
            index
        } else {
            format!("{dir}/{index}")
        };
        Self::remove_quiet(&*backend, &index).await;
        Ok(())
    }

    async fn store_index(
        &self,
        file: &Path,
        version: &RepositoryPath,
        _delivery: Delivery,
    ) -> Result<(), StoreError> {
        let backend = self.backend().await?;
        let dir = version.as_str().rsplit_once('/').map_or("", |(d, _)| d);
        let name = index_sidecar_name(version.file_name(), version.is_sealed());
        let rel = if dir.is_empty() {
            name
        } else {
            format!("{dir}/{name}")
        };
        let size = tokio::fs::metadata(file)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", file.display())))?
            .len();
        let _busy = self.mark_busy(&rel);
        backend
            .put_file(
                &rel,
                file,
                size,
                true,
                Arc::new(|_| {}),
                None,
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
            .map_err(|e| cloud_error(&e))
    }

    async fn exists(&self, path: &RepositoryPath) -> Result<bool, StoreError> {
        let backend = self.backend().await?;
        backend
            .size(path.as_str())
            .await
            .map(|s| s.is_some())
            .map_err(|e| cloud_error(&e))
    }

    async fn remove_orphans(&self, subdir: &RepoSubdir) -> Result<u32, StoreError> {
        let backend = self.backend().await?;
        let busy = self.busy_now();
        let entries = backend
            .files_in(subdir.as_str())
            .await
            .map_err(|e| cloud_error(&e))?;
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        let has = |name: &str| names.contains(&name);
        let in_flight = |name: &str| {
            busy.iter().any(|b| {
                let final_name = b.rsplit('/').next().unwrap_or_default();
                name.starts_with(&format!(".{final_name}.arka-"))
            })
        };
        let mut removed = 0;
        for entry in &entries {
            let name = entry.name.as_str();
            let orphan = (name.ends_with(".partial") && !in_flight(name))
                || name.strip_suffix(".sha256").is_some_and(|zip| {
                    !has(zip) && !busy.contains(&format!("{}/{zip}", subdir.as_str()))
                })
                || name.strip_suffix(".index.sqlite").is_some_and(|stem| {
                    !has(&format!("{stem}.zip")) && !has(&format!("{stem}.zip.age"))
                });
            if orphan {
                Self::remove_quiet(&*backend, &entry.path).await;
                tracing::info!(file = %entry.path, "orphan file removed");
                removed += 1;
            }
        }
        removed += backend
            .abort_uploads(subdir.as_str(), &busy, self.abort_grace)
            .await
            .map_err(|e| cloud_error(&e))?;
        Ok(removed)
    }

    async fn open(
        &self,
        path: &RepositoryPath,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let backend = self.backend().await?;
        let reader = backend
            .read(path.as_str(), &tokio_util::sync::CancellationToken::new())
            .await
            .map_err(|e| cloud_error(&e))?;
        Ok(Box::new(TokioRead(reader)))
    }

    /// Folders of the bucket or the collection (`dir` from its top; empty: the top).
    async fn browse(&self, dir: &str) -> Result<Vec<BrowseEntry>, StoreError> {
        let backend = self.backend().await?;
        let entries = backend.browse(dir).await.map_err(|e| cloud_error(&e))?;
        let mut out = Vec::new();
        for e in entries {
            if e.name.is_empty() || e.name.starts_with('.') {
                continue;
            }
            let is_repository = e.is_dir && backend.has_marker(&e.path).await;
            out.push(BrowseEntry {
                name: e.name,
                path: e.path,
                is_dir: e.is_dir,
                size: (!e.is_dir).then_some(e.size),
                is_repository,
            });
        }
        out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
        Ok(out)
    }

    /// The catalog (`.arka/catalog.json`, SDD §16.2) describes the versions; a version found
    /// in the listing without an entry is reported as unreadable (its manifest is inside
    /// the zip, not downloaded for a scan).
    async fn scan(&self) -> Result<RepositoryScan, StoreError> {
        let backend = self.backend().await?;
        let files = backend.all_files().await.map_err(|e| cloud_error(&e))?;
        let present: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
        let catalog = backend
            .read_small(&format!("{META_DIR}/catalog.json"), META_LIMIT)
            .await
            .map_err(|e| cloud_error(&e))?;
        let entries = crate::storage::catalog_json::entries_by_file(catalog.as_deref());
        let mut out = RepositoryScan::default();
        let mut described = HashSet::new();
        for entry in entries.values() {
            if crate::storage::catalog_json::is_tree(entry) {
                continue;
            }
            let file = if entry.key.is_some() {
                entry.file.sealed()
            } else {
                entry.file.clone()
            };
            if present.contains(file.as_str()) {
                described.insert(file.as_str().to_owned());
                out.versions
                    .push(crate::storage::catalog_json::scanned(entry));
            }
        }
        for f in &files {
            let is_version = f.path.ends_with(".zip") || f.path.ends_with(".zip.age");
            if is_version
                && !f.path.starts_with(&format!("{META_DIR}/"))
                && !described.contains(&f.path)
            {
                out.unreadable.push(UnreadableFile::new(
                    f.path.clone(),
                    "sin entrada en el catálogo del destino (.arka/catalog.json)",
                ));
            }
        }
        out.versions
            .sort_by(|a, b| a.file.as_str().cmp(b.file.as_str()));
        out.unreadable.sort_by(|a, b| a.file.cmp(&b.file));
        Ok(out)
    }

    async fn checksum(&self, path: &RepositoryPath) -> Result<Option<Sha256>, StoreError> {
        let backend = self.backend().await?;
        let hex = backend
            .sha256(path.as_str())
            .await
            .map_err(|e| cloud_error(&e))?;
        Ok(hex.and_then(|h| Sha256::new(h).ok()))
    }

    async fn read_meta(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        let rel = Self::meta_path(name)?;
        let backend = self.backend().await?;
        backend
            .read_small(&rel, META_LIMIT)
            .await
            .map(|b| b.map(|b| b.to_vec()))
            .map_err(|e| cloud_error(&e))
    }

    async fn write_meta(&self, name: &str, bytes: Vec<u8>) -> Result<(), StoreError> {
        let rel = Self::meta_path(name)?;
        let backend = self.backend().await?;
        // The probe of "Probar" does not make the folder a repository.
        if !name.starts_with("probe/") {
            self.ensure_marker(&*backend).await?;
        }
        backend
            .put_bytes(&rel, Bytes::from(bytes))
            .await
            .map_err(|e| cloud_error(&e))
    }

    async fn remove_meta(&self, name: &str) -> Result<(), StoreError> {
        let rel = Self::meta_path(name)?;
        let backend = self.backend().await?;
        backend
            .delete(&rel)
            .await
            .map(drop)
            .map_err(|e| cloud_error(&e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_classified_for_the_destinations() {
        let denied = cloud_error(&EngineError::Auth("s3: HTTP 403 InvalidAccessKeyId".into()));
        assert!(matches!(denied, StoreError::Denied(_)));
        assert!(!denied.is_transient());
        assert!(matches!(
            cloud_error(&EngineError::NotFound(
                "s3 list: HTTP 404 NoSuchBucket: x".into()
            )),
            StoreError::Denied(_)
        ));
        assert!(matches!(
            cloud_error(&EngineError::NotFound("s3 get: HTTP 404 NoSuchKey".into())),
            StoreError::NotFound(_)
        ));
        let net = cloud_error(&EngineError::Network("s3: HTTP 503 SlowDown".into()));
        assert!(net.is_transient());
        assert!(matches!(
            cloud_error(&EngineError::Cancelled),
            StoreError::Io(m) if m == "delivery cancelled"
        ));
        assert!(matches!(
            cloud_error(&EngineError::InvalidInput("too large: x".into())),
            StoreError::TooLarge(_)
        ));
        assert!(matches!(
            cloud_error(&EngineError::DiskFull("dav 507".into())),
            StoreError::DiskFull(_)
        ));
    }

    #[test]
    fn locations_build_their_targets() {
        use arka_domain::storage::{AccessKeyId, BucketName, RelativePath, S3Provider, S3Region};
        let store = CloudDestinationStore::new(
            DestinationId::new(),
            &DestinationLocation::S3 {
                provider: S3Provider::Aws,
                endpoint: None,
                region: S3Region::new("eu-west-1").unwrap(),
                bucket: BucketName::new("my.bucket").unwrap(),
                prefix: RelativePath::new("arka").unwrap(),
                path_style: false,
                access_key: AccessKeyId::new("AK").unwrap(),
                secret: SecretRef::new("arka/d/s3/secret").unwrap(),
            },
            Arc::new(arka_application::testing::MemorySecretStore::default()),
            HttpClient::new(),
        )
        .unwrap();
        match &store.target {
            Target::S3 {
                endpoint,
                path_style,
                ..
            } => {
                assert_eq!(endpoint.host, "s3.eu-west-1.amazonaws.com");
                assert!(*path_style, "a bucket with dots goes path-style");
            }
            Target::WebDav { .. } => panic!("not s3"),
        }
        assert!(
            CloudDestinationStore::new(
                DestinationId::new(),
                &DestinationLocation::ThisMac,
                Arc::new(arka_application::testing::MemorySecretStore::default()),
                HttpClient::new(),
            )
            .is_err()
        );
    }
}
