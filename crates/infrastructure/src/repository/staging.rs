//! The [`StagingArea`] of this computer: `<staging>/<run>/`, private to the user.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_application::ports::{StagingArea, StoreError};
use arka_domain::shared::{ByteSize, RunId, Sha256};
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncWrite};

use super::{LocalStorage, StoreConfig, blocking, fs_ops};
use crate::connectors::compat::{TokioRead, TokioWrite};

/// The staging folders of [`LocalStorage`].
#[derive(Debug, Clone)]
pub struct LocalStaging {
    storage: Arc<LocalStorage>,
}

impl LocalStaging {
    #[must_use]
    pub const fn new(storage: Arc<LocalStorage>) -> Self {
        Self { storage }
    }

    fn file(config: &StoreConfig, run: RunId, name: &str) -> Result<PathBuf, StoreError> {
        if name.is_empty() || name.contains(['/', '\\']) || name == "." || name == ".." {
            return Err(StoreError::Io(format!(
                "invalid staging file name '{name}'"
            )));
        }
        Ok(config.staging_root.join(run.to_string()).join(name))
    }
}

#[async_trait]
impl StagingArea for LocalStaging {
    async fn free_space(&self) -> Result<ByteSize, StoreError> {
        let config = self.storage.config();
        blocking(move || {
            let (_, free) = fs_ops::space(&fs_ops::existing_ancestor(&config.staging_root))?;
            Ok(ByteSize::new(free))
        })
        .await
    }

    async fn dir(&self, run: RunId) -> Result<PathBuf, StoreError> {
        let config = self.storage.config();
        blocking(move || {
            let dir = config.staging_root.join(run.to_string());
            fs_ops::create_private_dirs(&config.staging_root)?;
            fs_ops::create_private_dirs(&dir)?;
            Ok(dir)
        })
        .await
    }

    async fn path(&self, run: RunId, name: &str) -> Result<PathBuf, StoreError> {
        let path = Self::file(&self.storage.config(), run, name)?;
        self.dir(run).await?;
        Ok(path)
    }

    async fn writer(
        &self,
        run: RunId,
        name: &str,
    ) -> Result<Box<dyn AsyncWrite + Unpin + Send>, StoreError> {
        let path = self.path(run, name).await?;
        let file = tokio::fs::File::create(&path)
            .await
            .map_err(|e| fs_ops::io_error(&e, &path))?;
        Ok(Box::new(TokioWrite(file)))
    }

    async fn reader(
        &self,
        run: RunId,
        name: &str,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let path = Self::file(&self.storage.config(), run, name)?;
        let file = tokio::fs::File::open(&path)
            .await
            .map_err(|e| fs_ops::io_error(&e, &path))?;
        Ok(Box::new(TokioRead(file)))
    }

    async fn cleanup(&self, run: RunId) -> Result<(), StoreError> {
        let dir = self.storage.config().staging_root.join(run.to_string());
        blocking(move || match std::fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(fs_ops::io_error(&e, &dir)),
        })
        .await
    }

    async fn sha256(&self, path: &Path) -> Result<Sha256, StoreError> {
        let path = path.to_path_buf();
        let hex = blocking(move || fs_ops::sha256_file(&path)).await?;
        Sha256::new(&hex).map_err(|e| StoreError::Io(e.to_string()))
    }
}
