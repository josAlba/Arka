//! `staging/explore/<id>.sqlite`: the temporary databases of the explorers, in a private
//! folder of the staging volume. Deleted when an explorer closes, and every leftover at
//! start-up and shutdown.

use std::fs::DirBuilder;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_application::ports::{ExplorerWorkspace, StoreError};
use arka_domain::shared::ByteSize;
use async_trait::async_trait;

use crate::repository::LocalStorage;

/// Folder of the staging area for the explorers.
pub const EXPLORE_DIR: &str = "explore";

/// The workspace over the staging of the [`LocalStorage`] (it follows the settings).
#[derive(Clone)]
pub struct LocalExplorerWorkspace {
    storage: Arc<LocalStorage>,
}

impl std::fmt::Debug for LocalExplorerWorkspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalExplorerWorkspace")
            .field("dir", &self.dir())
            .finish()
    }
}

fn io_error(e: &io::Error, path: &Path) -> StoreError {
    let message = format!("{}: {e}", path.display());
    if e.raw_os_error() == Some(28) {
        StoreError::DiskFull(message)
    } else {
        StoreError::Io(message)
    }
}

/// Only plain ids: nothing escapes the folder.
fn safe(explorer: &str) -> Result<&str, StoreError> {
    if !explorer.is_empty()
        && explorer
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        Ok(explorer)
    } else {
        Err(StoreError::NotFound(format!("explorer {explorer}")))
    }
}

async fn blocking<T, F>(f: F) -> Result<T, StoreError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, StoreError> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| StoreError::Io(format!("blocking task: {e}")))?
}

impl LocalExplorerWorkspace {
    #[must_use]
    pub const fn new(storage: Arc<LocalStorage>) -> Self {
        Self { storage }
    }

    /// `staging/explore`.
    #[must_use]
    pub fn dir(&self) -> PathBuf {
        self.storage.config().staging_root.join(EXPLORE_DIR)
    }

    fn files_of(dir: &Path, explorer: &str) -> Vec<PathBuf> {
        ["", "-journal", "-wal", "-shm"]
            .iter()
            .map(|s| dir.join(format!("{explorer}.sqlite{s}")))
            .collect()
    }
}

#[async_trait]
impl ExplorerWorkspace for LocalExplorerWorkspace {
    async fn database(&self, explorer: &str) -> Result<PathBuf, StoreError> {
        let name = format!("{}.sqlite", safe(explorer)?);
        let dir = self.dir();
        blocking(move || {
            let mut builder = DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
                builder.mode(0o700);
                builder.create(&dir).map_err(|e| io_error(&e, &dir))?;
                std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
                    .map_err(|e| io_error(&e, &dir))?;
            }
            #[cfg(not(unix))]
            builder.create(&dir).map_err(|e| io_error(&e, &dir))?;
            Ok(dir.join(name))
        })
        .await
    }

    async fn free_space(&self) -> Result<ByteSize, StoreError> {
        let dir = self.dir();
        blocking(move || {
            let existing = dir.ancestors().find(|p| p.exists()).map_or_else(
                || PathBuf::from(std::path::MAIN_SEPARATOR_STR),
                Path::to_path_buf,
            );
            let stats = fs4::statvfs(&existing).map_err(|e| io_error(&e, &existing))?;
            Ok(ByteSize::new(stats.available_space()))
        })
        .await
    }

    async fn remove(&self, explorer: &str) -> Result<(), StoreError> {
        let explorer = safe(explorer)?.to_owned();
        let dir = self.dir();
        blocking(move || {
            for file in Self::files_of(&dir, &explorer) {
                match std::fs::remove_file(&file) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(io_error(&e, &file)),
                }
            }
            Ok(())
        })
        .await
    }

    async fn purge(&self) -> Result<u32, StoreError> {
        let dir = self.dir();
        blocking(move || {
            let entries = match std::fs::read_dir(&dir) {
                Ok(e) => e,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
                Err(e) => return Err(io_error(&e, &dir)),
            };
            let mut removed = 0;
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() && std::fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            }
            Ok(removed)
        })
        .await
    }

    async fn size(&self, explorer: &str) -> Result<Option<ByteSize>, StoreError> {
        let file = self.dir().join(format!("{}.sqlite", safe(explorer)?));
        blocking(move || match std::fs::metadata(&file) {
            Ok(m) => Ok(Some(ByteSize::new(m.len()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_error(&e, &file)),
        })
        .await
    }
}
