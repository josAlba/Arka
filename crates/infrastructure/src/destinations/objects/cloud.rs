//! [`CloudObjects`]: the objects of a repository on S3-compatible storage or on a WebDAV
//! server, through the backends of [`CloudDestinationStore`] (same clients, credentials and
//! writes in flight).
//!
//! - **S3**: an object exists only once its `PutObject` or `CompleteMultipartUpload`
//!   succeeds (a pack of 32 MiB is 4 parts; a failed or cancelled upload is aborted);
//!   `remove_orphans` aborts the multipart uploads under `.arka/dedup/` older than 15 minutes
//!   that this process is not running.
//! - **WebDAV**: `.<name>.arka-<id>.partial` → `MOVE` over the final name.
//! - The size kept by the service is checked after every write (a wrong one removes it).
//! - A range the service ignores (`200` instead of `206`) is skipped to on the client.

use std::path::Path;
use std::sync::Arc;

use arka_application::ports::{StoreError, Transfer, TransferContext};
use arka_application::storage::objects::{
    ObjectKey, ObjectPrefix, RepositoryObjects, StoredObject,
};
use arka_domain::shared::ByteSize;
use async_trait::async_trait;
use bytes::Bytes;
use futures::io::AsyncRead;

use super::{RangeReader, is_temporary, parse_date};
use crate::connectors::compat::TokioRead;
use crate::destinations::cloud_backends::ObjectBackend;
use crate::destinations::{CloudDestinationStore, cloud_error};

/// See the module docs.
pub struct CloudObjects {
    store: Arc<CloudDestinationStore>,
}

impl std::fmt::Debug for CloudObjects {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudObjects")
            .field("store", &self.store)
            .finish_non_exhaustive()
    }
}

impl CloudObjects {
    #[must_use]
    pub const fn new(store: Arc<CloudDestinationStore>) -> Self {
        Self { store }
    }

    /// Checks the size the service kept; a wrong one is removed.
    async fn check_size(
        backend: &dyn ObjectBackend,
        key: &ObjectKey,
        expected: u64,
    ) -> Result<StoredObject, StoreError> {
        let kept = backend
            .size(key.as_str())
            .await
            .map_err(|e| cloud_error(&e))?;
        if kept != Some(expected) {
            if let Err(e) = backend.delete(key.as_str()).await {
                tracing::debug!(key = %key, error = %e, "object of a wrong size not removed");
            }
            return Err(StoreError::Io(format!(
                "{key}: wrote {} of {expected} bytes",
                kept.unwrap_or(0)
            )));
        }
        Ok(StoredObject {
            key: key.clone(),
            size: ByteSize::new(expected),
            modified: None,
        })
    }
}

#[async_trait]
impl RepositoryObjects for CloudObjects {
    async fn put(
        &self,
        key: &ObjectKey,
        file: &Path,
        ctx: &TransferContext,
    ) -> Result<StoredObject, StoreError> {
        if ctx.is_cancelled() {
            return Err(StoreError::Io("write cancelled".into()));
        }
        let size = tokio::fs::metadata(file)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", file.display())))?
            .len();
        let backend = self.store.backend().await?;
        let _busy = self.store.mark_busy(key.as_str());
        let progress_ctx = ctx.clone();
        let name = key.file_name().to_owned();
        let progress: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |bytes| {
            progress_ctx.report(Transfer {
                bytes,
                items: 0,
                current_item: Some(name.clone()),
            });
        });
        backend
            .put_file(
                key.as_str(),
                file,
                size,
                true,
                progress,
                crate::bandwidth::ctx_pace(ctx),
                &ctx.cancel,
            )
            .await
            .map_err(|e| cloud_error(&e))?;
        Self::check_size(&*backend, key, size).await
    }

    async fn put_bytes(&self, key: &ObjectKey, bytes: Vec<u8>) -> Result<StoredObject, StoreError> {
        let size = bytes.len() as u64;
        let backend = self.store.backend().await?;
        let _busy = self.store.mark_busy(key.as_str());
        backend
            .put_bytes(key.as_str(), Bytes::from(bytes))
            .await
            .map_err(|e| cloud_error(&e))?;
        Self::check_size(&*backend, key, size).await
    }

    async fn get(
        &self,
        key: &ObjectKey,
        ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let backend = self.store.backend().await?;
        let reader = backend
            .read(key.as_str(), &ctx.cancel)
            .await
            .map_err(|e| cloud_error(&e))?;
        Ok(Box::new(TokioRead(reader)))
    }

    async fn get_range(
        &self,
        key: &ObjectKey,
        offset: u64,
        len: u64,
        ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let backend = self.store.backend().await?;
        let size = backend
            .size(key.as_str())
            .await
            .map_err(|e| cloud_error(&e))?
            .ok_or_else(|| StoreError::NotFound(key.to_string()))?;
        if offset.checked_add(len).is_none_or(|end| end > size) {
            return Err(StoreError::Io(format!(
                "{key}: {len} bytes at {offset} are past its end ({size})"
            )));
        }
        if len == 0 {
            return Ok(Box::new(futures::io::empty()));
        }
        let (reader, partial) = backend
            .read_range(key.as_str(), offset, len, &ctx.cancel)
            .await
            .map_err(|e| cloud_error(&e))?;
        let skip = if partial { 0 } else { offset };
        Ok(Box::new(RangeReader::new(TokioRead(reader), skip, len)))
    }

    async fn stat(&self, key: &ObjectKey) -> Result<Option<StoredObject>, StoreError> {
        let backend = self.store.backend().await?;
        Ok(backend
            .size(key.as_str())
            .await
            .map_err(|e| cloud_error(&e))?
            .map(|size| StoredObject {
                key: key.clone(),
                size: ByteSize::new(size),
                modified: None,
            }))
    }

    async fn list(&self, prefix: &ObjectPrefix) -> Result<Vec<StoredObject>, StoreError> {
        let backend = self.store.backend().await?;
        let mut out: Vec<StoredObject> = backend
            .files_under(prefix.as_str())
            .await
            .map_err(|e| cloud_error(&e))?
            .into_iter()
            .filter_map(|(entry, modified)| {
                ObjectKey::new(entry.path).ok().map(|key| StoredObject {
                    key,
                    size: ByteSize::new(entry.size),
                    modified: modified.as_deref().and_then(parse_date),
                })
            })
            .collect();
        out.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(out)
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), StoreError> {
        let backend = self.store.backend().await?;
        backend
            .delete(key.as_str())
            .await
            .map(drop)
            .map_err(|e| cloud_error(&e))
    }

    async fn remove_orphans(&self) -> Result<u32, StoreError> {
        let backend = self.store.backend().await?;
        let busy = self.store.busy_now();
        let dedup = ObjectPrefix::dedup();
        let in_flight = |path: &str| {
            let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
            busy.iter().any(|b| {
                let (bdir, bname) = b.rsplit_once('/').unwrap_or(("", b.as_str()));
                bdir == dir && name.starts_with(&format!(".{bname}.arka-"))
            })
        };
        let mut removed = 0;
        for (entry, _) in backend
            .files_under(dedup.as_str())
            .await
            .map_err(|e| cloud_error(&e))?
        {
            if is_temporary(&entry.name) && !in_flight(&entry.path) {
                if let Err(e) = backend.delete(&entry.path).await {
                    tracing::debug!(file = %entry.path, error = %e, "orphan temporary not removed");
                    continue;
                }
                tracing::info!(file = %entry.path, "orphan temporary removed");
                removed += 1;
            }
        }
        removed += backend
            .abort_uploads(dedup.as_str(), &busy, self.store.abort_grace())
            .await
            .map_err(|e| cloud_error(&e))?;
        Ok(removed)
    }
}
