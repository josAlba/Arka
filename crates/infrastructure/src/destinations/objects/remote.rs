//! [`RemoteObjects`]: the objects of a repository on an SFTP or FTP/FTPS server, through the
//! [`RemoteFs`](arka_application::files::ports::RemoteFs) of the store (same sessions, TOFU
//! checks and atomic writes as the zip versions).
//!
//! `put` is the connectors' `write_atomic`: a hidden temporary next to the final name
//! (flushed with `fsync@openssh.com` when the SFTP server offers it), renamed once complete
//! (`posix-rename`, or `RNFR`/`RNTO`), then the size written is checked; a wrong size
//! removes the object.

use arka_time::Timestamp;
use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use arka_application::dto::EntryKind;
use arka_application::files::ports::{ByteRange, Precondition};
use arka_application::ports::{
    ConnectorError, ConnectorErrorKind, EntryMeta, ResolvedAccess, StoreError, TransferContext,
};
use arka_application::storage::objects::{
    ObjectKey, ObjectPrefix, RepositoryObjects, StoredObject,
};
use arka_domain::shared::ByteSize;
use arka_domain::tasks::RemotePath;
use async_trait::async_trait;
use futures::io::AsyncRead;
use tokio_util::sync::CancellationToken;

use super::{InFlight, RangeReader, is_temporary};
use crate::connectors::compat::TokioRead;
use crate::destinations::RemoteDestinationStore;
use crate::destinations::remote_store::{join, store_error};

/// Folders deeper than this are not walked (the repository has four levels).
const MAX_DEPTH: usize = 16;

/// See the module docs.
pub struct RemoteObjects {
    store: Arc<RemoteDestinationStore>,
    in_flight: InFlight,
    /// Folders known to exist (no `stat` per level on every write).
    folders: Mutex<HashSet<String>>,
}

impl std::fmt::Debug for RemoteObjects {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteObjects")
            .field("store", &self.store)
            .finish_non_exhaustive()
    }
}

fn write_error(e: &ConnectorError) -> StoreError {
    if e.is_cancelled() {
        StoreError::Io("write cancelled".into())
    } else {
        store_error(e)
    }
}

impl RemoteObjects {
    #[must_use]
    pub fn new(store: Arc<RemoteDestinationStore>) -> Self {
        Self {
            store,
            in_flight: InFlight::default(),
            folders: Mutex::new(HashSet::new()),
        }
    }

    fn path(&self, relative: &str) -> Result<RemotePath, StoreError> {
        join(self.store.root(), relative)
    }

    async fn ensure_folder(
        &self,
        conn: &ResolvedAccess,
        key: &ObjectKey,
    ) -> Result<(), StoreError> {
        let dir = self.path(key.parent())?;
        let known = self
            .folders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(dir.as_str());
        if !known {
            self.store.create_dir_all(conn, &dir).await?;
            self.store.ensure_marker(conn).await?;
            self.folders
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(dir.as_str().to_owned());
        }
        Ok(())
    }

    /// Writes `data` (`size` bytes) as `key` and checks what the server kept.
    async fn write(
        &self,
        key: &ObjectKey,
        data: Box<dyn AsyncRead + Unpin + Send>,
        size: u64,
        ctx: &TransferContext,
    ) -> Result<StoredObject, StoreError> {
        let conn = self.store.conn().await?;
        self.ensure_folder(&conn, key).await?;
        let path = self.path(key.as_str())?;
        let _flight = self.in_flight.enter(key);
        let meta = EntryMeta {
            size: Some(size),
            modified: None,
            unix_mode: Some(0o600),
        };
        let written = self
            .store
            .fs()
            .write_atomic(&conn, &path, &meta, data, Precondition::Any, ctx)
            .await;
        let stat = match written {
            Ok(stat) => stat,
            Err(e) if e.kind == ConnectorErrorKind::NotFound => {
                // The folder vanished (removed from outside): forget it and say so.
                self.folders
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clear();
                return Err(write_error(&e));
            }
            Err(e) => return Err(write_error(&e)),
        };
        if stat.size != size {
            self.store.remove_quiet(&conn, &path).await;
            return Err(StoreError::Io(format!(
                "{key}: wrote {} of {size} bytes",
                stat.size
            )));
        }
        Ok(StoredObject {
            key: key.clone(),
            size: ByteSize::new(stat.size),
            modified: stat.modified,
        })
    }

    /// Every file under `dir` (recursively, hidden ones included): path relative to the
    /// repository root, size and date.
    async fn walk(
        &self,
        conn: &ResolvedAccess,
        relative: &str,
    ) -> Result<Vec<(String, u64, Option<Timestamp>)>, StoreError> {
        let mut out = Vec::new();
        let mut pending = vec![(relative.to_owned(), 0usize)];
        while let Some((dir, depth)) = pending.pop() {
            let listed = match self.store.fs().list(conn, &self.path(&dir)?).await {
                Ok(entries) => entries,
                Err(e) if e.kind == ConnectorErrorKind::NotFound => continue,
                Err(e) => return Err(store_error(&e)),
            };
            for entry in listed {
                let name = entry.relative.rsplit('/').next().unwrap_or_default();
                if name.is_empty() || name == "." || name == ".." {
                    continue;
                }
                let path = if dir.is_empty() {
                    name.to_owned()
                } else {
                    format!("{dir}/{name}")
                };
                match entry.kind {
                    EntryKind::Directory if depth < MAX_DEPTH => pending.push((path, depth + 1)),
                    EntryKind::File => out.push((path, entry.size, entry.modified)),
                    _ => {}
                }
            }
        }
        Ok(out)
    }
}

#[async_trait]
impl RepositoryObjects for RemoteObjects {
    async fn put(
        &self,
        key: &ObjectKey,
        file: &Path,
        ctx: &TransferContext,
    ) -> Result<StoredObject, StoreError> {
        if ctx.is_cancelled() {
            return Err(StoreError::Io("write cancelled".into()));
        }
        let handle = tokio::fs::File::open(file)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", file.display())))?;
        let size = handle
            .metadata()
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", file.display())))?
            .len();
        let data = crate::bandwidth::throttled_reader(Box::new(TokioRead(handle)), ctx);
        self.write(key, data, size, ctx).await
    }

    async fn put_bytes(&self, key: &ObjectKey, bytes: Vec<u8>) -> Result<StoredObject, StoreError> {
        let size = bytes.len() as u64;
        let ctx = TransferContext::detached(CancellationToken::new());
        self.write(key, Box::new(futures::io::Cursor::new(bytes)), size, &ctx)
            .await
    }

    async fn get(
        &self,
        key: &ObjectKey,
        _ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let conn = self.store.conn().await?;
        let path = self.path(key.as_str())?;
        self.store
            .fs()
            .read(&conn, &path, None)
            .await
            .map_err(|e| store_error(&e))
    }

    async fn get_range(
        &self,
        key: &ObjectKey,
        offset: u64,
        len: u64,
        _ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let conn = self.store.conn().await?;
        let path = self.path(key.as_str())?;
        let size = match self.store.fs().stat(&conn, &path).await {
            Ok(Some(stat)) if !stat.is_dir => stat.size,
            Ok(_) => return Err(StoreError::NotFound(key.to_string())),
            Err(e) => return Err(store_error(&e)),
        };
        if offset.checked_add(len).is_none_or(|end| end > size) {
            return Err(StoreError::Io(format!(
                "{key}: {len} bytes at {offset} are past its end ({size})"
            )));
        }
        if len == 0 {
            return Ok(Box::new(futures::io::empty()));
        }
        let reader = self
            .store
            .fs()
            .read(
                &conn,
                &path,
                Some(ByteRange {
                    offset,
                    length: Some(len),
                }),
            )
            .await
            .map_err(|e| store_error(&e))?;
        Ok(Box::new(RangeReader::new(reader, 0, len)))
    }

    async fn stat(&self, key: &ObjectKey) -> Result<Option<StoredObject>, StoreError> {
        let conn = self.store.conn().await?;
        let path = self.path(key.as_str())?;
        match self.store.fs().stat(&conn, &path).await {
            Ok(Some(stat)) if !stat.is_dir => Ok(Some(StoredObject {
                key: key.clone(),
                size: ByteSize::new(stat.size),
                modified: stat.modified,
            })),
            Ok(_) => Ok(None),
            Err(e) if e.kind == ConnectorErrorKind::NotFound => Ok(None),
            Err(e) => Err(store_error(&e)),
        }
    }

    async fn list(&self, prefix: &ObjectPrefix) -> Result<Vec<StoredObject>, StoreError> {
        let conn = self.store.conn().await?;
        let mut out: Vec<StoredObject> = self
            .walk(&conn, prefix.as_str())
            .await?
            .into_iter()
            .filter_map(|(path, size, modified)| {
                ObjectKey::new(path).ok().map(|key| StoredObject {
                    key,
                    size: ByteSize::new(size),
                    modified,
                })
            })
            .collect();
        out.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(out)
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), StoreError> {
        let conn = self.store.conn().await?;
        let path = self.path(key.as_str())?;
        let ctx = TransferContext::detached(CancellationToken::new());
        match self.store.fs().remove(&conn, &path, false, &ctx).await {
            Ok(_) => Ok(()),
            Err(e) if e.kind == ConnectorErrorKind::NotFound => Ok(()),
            Err(e) => Err(store_error(&e)),
        }
    }

    async fn remove_orphans(&self) -> Result<u32, StoreError> {
        let conn = self.store.conn().await?;
        let mut removed = 0;
        for (path, _, _) in self.walk(&conn, ObjectPrefix::dedup().as_str()).await? {
            let name = path.rsplit('/').next().unwrap_or_default();
            if is_temporary(name) && !self.in_flight.covers(&path) {
                let remote = self.path(&path)?;
                self.store.remove_quiet(&conn, &remote).await;
                tracing::info!(path = %remote.as_str(), "orphan temporary removed");
                removed += 1;
            }
        }
        Ok(removed)
    }
}
