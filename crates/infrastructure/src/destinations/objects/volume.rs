//! [`VolumeObjects`]: the objects of a repository on a folder of this computer (*Este Mac*,
//! an external disk, a pen drive, a mounted NAS share).
//!
//! `put` copies the staged file to a hidden `.<name>.arka-….partial` next to its final
//! name, `fsync`s it, checks its size, renames it over the final name and `fsync`s the
//! folder: a crash leaves either the old object, the new one, or a temporary that
//! `remove_orphans` deletes. All the file-system work runs in `spawn_blocking`.

use arka_time::Timestamp;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_application::ports::{StoreError, Transfer, TransferContext};
use arka_application::storage::objects::{
    ObjectKey, ObjectPrefix, RepositoryObjects, StoredObject,
};
use arka_domain::shared::ByteSize;
use async_trait::async_trait;
use futures::io::AsyncRead;

use super::{InFlight, RangeReader, is_temporary};
use crate::connectors::compat::TokioRead;
use crate::destinations::MountedVolumeStore;
use crate::repository::{StoreConfig, VolumeDestination, blocking, fs_ops, native_join};

type ConfigFn = dyn Fn() -> Result<StoreConfig, StoreError> + Send + Sync;

/// Size of the copy buffer (also the granularity of cancellation and progress).
const COPY_BUFFER: usize = 1024 * 1024;

/// See the module docs.
pub struct VolumeObjects {
    config: Arc<ConfigFn>,
    in_flight: Arc<InFlight>,
}

impl std::fmt::Debug for VolumeObjects {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VolumeObjects").finish_non_exhaustive()
    }
}

fn modified_of(meta: &fs::Metadata) -> Option<Timestamp> {
    meta.modified()
        .ok()
        .and_then(|m| Timestamp::try_from(m).ok())
}

fn object(key: ObjectKey, meta: &fs::Metadata) -> StoredObject {
    StoredObject {
        key,
        size: ByteSize::new(meta.len()),
        modified: modified_of(meta),
    }
}

/// Every file under `dir` (recursively), with its path relative to `root` (`/`-separated).
fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, fs::Metadata)>) -> Result<(), StoreError> {
    let read = match fs::read_dir(dir) {
        Ok(read) => read,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(fs_ops::io_error(&e, dir)),
    };
    for entry in read {
        let entry = entry.map_err(|e| fs_ops::io_error(&e, dir))?;
        let path = entry.path();
        let meta = entry.metadata().map_err(|e| fs_ops::io_error(&e, &path))?;
        if meta.is_dir() {
            walk(root, &path, out)?;
        } else if meta.is_file()
            && let Ok(relative) = path.strip_prefix(root)
        {
            let parts: Vec<String> = relative
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            out.push((parts.join("/"), meta));
        }
    }
    Ok(())
}

/// Writes `fill` into a temporary next to `target`, syncs it, checks it has `expected`
/// bytes and renames it over `target` (then syncs the folder). Nothing is left on error.
fn place(
    target: &Path,
    expected: u64,
    fill: impl FnOnce(&mut fs::File) -> Result<(), StoreError>,
) -> Result<fs::Metadata, StoreError> {
    let dir = target
        .parent()
        .ok_or_else(|| StoreError::Io(format!("{}: no folder", target.display())))?;
    fs_ops::create_private_dirs(dir)?;
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| StoreError::Io(format!("{}: no file name", target.display())))?;
    let temp = dir.join(arka_engines::local_write::temp_name(name));
    let result = (|| {
        let mut file = fs::File::create(&temp).map_err(|e| fs_ops::io_error(&e, &temp))?;
        fill(&mut file)?;
        file.sync_all().map_err(|e| fs_ops::io_error(&e, &temp))?;
        drop(file);
        let written = fs::metadata(&temp)
            .map_err(|e| fs_ops::io_error(&e, &temp))?
            .len();
        if written != expected {
            return Err(StoreError::Io(format!(
                "{}: wrote {written} of {expected} bytes",
                target.display()
            )));
        }
        fs_ops::rename(&temp, target).map_err(|e| fs_ops::io_error(&e, target))?;
        fs_ops::sync_dir(dir);
        fs::metadata(target).map_err(|e| fs_ops::io_error(&e, target))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

impl VolumeObjects {
    /// Over a folder resolved on every call (`Unavailable` when its volume is gone).
    #[must_use]
    pub fn new(
        config: impl Fn() -> Result<StoreConfig, StoreError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            config: Arc::new(config),
            in_flight: Arc::new(InFlight::default()),
        }
    }

    /// The repository of *Este Mac* (follows the settings).
    #[must_use]
    pub fn this_mac(destination: Arc<VolumeDestination>) -> Self {
        Self::new(move || Ok(StoreConfig::clone(&destination.config())))
    }

    /// The repository of a removable or network volume (follows where it is mounted).
    #[must_use]
    pub fn volume(store: Arc<MountedVolumeStore>) -> Self {
        Self::new(move || store.config().map(|(_, config)| config))
    }

    fn config(&self) -> Result<StoreConfig, StoreError> {
        (self.config)()
    }

    fn file(config: &StoreConfig, key: &ObjectKey) -> PathBuf {
        native_join(&config.root, key.as_str())
    }
}

#[async_trait]
impl RepositoryObjects for VolumeObjects {
    async fn put(
        &self,
        key: &ObjectKey,
        file: &Path,
        ctx: &TransferContext,
    ) -> Result<StoredObject, StoreError> {
        if ctx.is_cancelled() {
            return Err(StoreError::Io("write cancelled".into()));
        }
        let config = self.config()?;
        let _flight = self.in_flight.enter(key);
        let (source, target, key_owned, ctx_owned) = (
            file.to_owned(),
            Self::file(&config, key),
            key.clone(),
            ctx.clone(),
        );
        blocking(move || {
            fs_ops::ensure_root(&config)?;
            let mut input = fs::File::open(&source).map_err(|e| fs_ops::io_error(&e, &source))?;
            let expected = input
                .metadata()
                .map_err(|e| fs_ops::io_error(&e, &source))?
                .len();
            let meta = place(&target, expected, |out| {
                let mut buf = vec![0u8; COPY_BUFFER];
                let mut done = 0u64;
                loop {
                    if ctx_owned.is_cancelled() {
                        return Err(StoreError::Io("write cancelled".into()));
                    }
                    let n = input
                        .read(&mut buf)
                        .map_err(|e| fs_ops::io_error(&e, &source))?;
                    if n == 0 {
                        return Ok(());
                    }
                    out.write_all(buf.get(..n).unwrap_or_default())
                        .map_err(|e| fs_ops::io_error(&e, &target))?;
                    done += n as u64;
                    ctx_owned.report(Transfer {
                        bytes: done,
                        items: 0,
                        current_item: Some(key_owned.file_name().to_owned()),
                    });
                }
            })?;
            Ok(object(key_owned, &meta))
        })
        .await
    }

    async fn put_bytes(&self, key: &ObjectKey, bytes: Vec<u8>) -> Result<StoredObject, StoreError> {
        let config = self.config()?;
        let _flight = self.in_flight.enter(key);
        let (target, key_owned) = (Self::file(&config, key), key.clone());
        blocking(move || {
            fs_ops::ensure_root(&config)?;
            let meta = place(&target, bytes.len() as u64, |out| {
                out.write_all(&bytes)
                    .map_err(|e| fs_ops::io_error(&e, &target))
            })?;
            Ok(object(key_owned, &meta))
        })
        .await
    }

    async fn get(
        &self,
        key: &ObjectKey,
        _ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let config = self.config()?;
        fs_ops::require_volume(&config)?;
        let path = Self::file(&config, key);
        let file = tokio::fs::File::open(&path)
            .await
            .map_err(|e| fs_ops::io_error(&e, &path))?;
        Ok(Box::new(TokioRead(file)))
    }

    async fn get_range(
        &self,
        key: &ObjectKey,
        offset: u64,
        len: u64,
        _ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let config = self.config()?;
        let path = Self::file(&config, key);
        let file = blocking(move || {
            fs_ops::require_volume(&config)?;
            let mut file = fs::File::open(&path).map_err(|e| fs_ops::io_error(&e, &path))?;
            let size = file
                .metadata()
                .map_err(|e| fs_ops::io_error(&e, &path))?
                .len();
            if offset.checked_add(len).is_none_or(|end| end > size) {
                return Err(StoreError::Io(format!(
                    "{}: {len} bytes at {offset} are past its end ({size})",
                    path.display()
                )));
            }
            file.seek(SeekFrom::Start(offset))
                .map_err(|e| fs_ops::io_error(&e, &path))?;
            Ok(file)
        })
        .await?;
        Ok(Box::new(RangeReader::new(
            TokioRead(tokio::fs::File::from_std(file)),
            0,
            len,
        )))
    }

    async fn stat(&self, key: &ObjectKey) -> Result<Option<StoredObject>, StoreError> {
        let config = self.config()?;
        let (path, key) = (Self::file(&config, key), key.clone());
        blocking(move || {
            fs_ops::require_volume(&config)?;
            match fs::metadata(&path) {
                Ok(meta) if meta.is_file() => Ok(Some(object(key, &meta))),
                Ok(_) => Ok(None),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(fs_ops::io_error(&e, &path)),
            }
        })
        .await
    }

    async fn list(&self, prefix: &ObjectPrefix) -> Result<Vec<StoredObject>, StoreError> {
        let config = self.config()?;
        let dir = native_join(&config.root, prefix.as_str());
        blocking(move || {
            fs_ops::require_volume(&config)?;
            let mut files = Vec::new();
            walk(&config.root, &dir, &mut files)?;
            let mut out: Vec<StoredObject> = files
                .into_iter()
                .filter_map(|(path, meta)| ObjectKey::new(path).ok().map(|k| object(k, &meta)))
                .collect();
            out.sort_by(|a, b| a.key.cmp(&b.key));
            Ok(out)
        })
        .await
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), StoreError> {
        let config = self.config()?;
        let path = Self::file(&config, key);
        blocking(move || {
            fs_ops::require_volume(&config)?;
            fs_ops::remove_if_exists(&path)
        })
        .await
    }

    async fn remove_orphans(&self) -> Result<u32, StoreError> {
        let config = self.config()?;
        let dir = native_join(&config.root, ObjectPrefix::dedup().as_str());
        let in_flight = self.in_flight.clone();
        blocking(move || {
            fs_ops::require_volume(&config)?;
            let mut files = Vec::new();
            walk(&config.root, &dir, &mut files)?;
            let mut removed = 0;
            for (path, _) in files {
                let name = path.rsplit('/').next().unwrap_or_default();
                if is_temporary(name) && !in_flight.covers(&path) {
                    let file = native_join(&config.root, &path);
                    fs_ops::remove_if_exists(&file)?;
                    tracing::info!(file = %file.display(), "orphan temporary removed");
                    removed += 1;
                }
            }
            Ok(removed)
        })
        .await
    }

    fn local_path(&self, key: &ObjectKey) -> Option<PathBuf> {
        self.config().ok().map(|config| Self::file(&config, key))
    }
}
