//! `FileWriter` for SFTP and for this computer (SDD §11.5): atomic writes of restored files
//! over `arka_engines::{sftp_write, local_write}`.

use arka_application::ports::{
    ConnectorError, EntryMeta, FileWriter, RemoteStat, ResolvedAccess, Transfer, TransferContext,
};
use arka_domain::inventory::AccessKind;
use arka_domain::tasks::RemotePath;
use arka_engines::local_write::{self, FileStat, WriteMeta};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::io::AsyncRead;

use super::compat::FuturesRead;
use super::errors::map_engine_error;
use super::local::native_path;
use super::{LocalConnector, SftpConnector};

fn write_meta(meta: &EntryMeta) -> WriteMeta {
    WriteMeta {
        mtime: meta.modified.map(|m| m.timestamp()),
        mode: meta.unix_mode,
    }
}

fn stat(s: FileStat) -> RemoteStat {
    RemoteStat {
        is_dir: s.is_dir,
        size: s.size,
        modified: s.mtime.and_then(|t| DateTime::<Utc>::from_timestamp(t, 0)),
    }
}

fn report(ctx: &TransferContext) -> impl Fn(u64) + Send + Sync + '_ {
    move |written| {
        ctx.report(Transfer {
            bytes: written,
            items: 0,
            current_item: None,
        });
    }
}

#[async_trait]
impl FileWriter for SftpConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Sftp
    }

    async fn check_writable(
        &self,
        conn: &ResolvedAccess,
        dir: &RemotePath,
    ) -> Result<(), ConnectorError> {
        self.with_client(conn, |client| async move {
            client
                .check_writable(dir.as_str())
                .await
                .map_err(map_engine_error)
        })
        .await
    }

    async fn exists(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Option<RemoteStat>, ConnectorError> {
        self.with_client(conn, |client| async move {
            client
                .stat(path.as_str())
                .await
                .map(|s| s.map(stat))
                .map_err(map_engine_error)
        })
        .await
    }

    async fn create_dir_all(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<(), ConnectorError> {
        self.with_client(conn, |client| async move {
            client
                .create_dir_all(path.as_str())
                .await
                .map_err(map_engine_error)
        })
        .await
    }

    async fn write_atomic(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        meta: &EntryMeta,
        data: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
    ) -> Result<u64, ConnectorError> {
        // The stream is consumed by the write: a broken session is not retried here.
        let client = self.client(conn).await?;
        let progress = report(ctx);
        client
            .write_atomic(
                path.as_str(),
                write_meta(meta),
                FuturesRead(data),
                &progress,
                &ctx.cancel,
            )
            .await
            .map_err(map_engine_error)
    }
}

#[async_trait]
impl FileWriter for LocalConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Local
    }

    async fn check_writable(
        &self,
        _conn: &ResolvedAccess,
        dir: &RemotePath,
    ) -> Result<(), ConnectorError> {
        local_write::check_writable(&native_path(dir.as_str()))
            .await
            .map_err(map_engine_error)
    }

    async fn exists(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Option<RemoteStat>, ConnectorError> {
        local_write::stat(&native_path(path.as_str()))
            .await
            .map(|s| s.map(stat))
            .map_err(map_engine_error)
    }

    async fn create_dir_all(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<(), ConnectorError> {
        local_write::create_dir_all(&native_path(path.as_str()))
            .await
            .map_err(map_engine_error)
    }

    async fn write_atomic(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
        meta: &EntryMeta,
        data: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
    ) -> Result<u64, ConnectorError> {
        let progress = report(ctx);
        local_write::write_atomic(
            &native_path(path.as_str()),
            write_meta(meta),
            FuturesRead(data),
            &progress,
            &ctx.cancel,
        )
        .await
        .map_err(map_engine_error)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use arka_domain::inventory::{Access, Host};
    use arka_domain::shared::ServerId;
    use futures::io::Cursor;
    use tokio_util::sync::CancellationToken;

    use super::*;

    fn conn() -> ResolvedAccess {
        ResolvedAccess::new(
            ServerId::new(),
            Host::parse("localhost").unwrap(),
            Access::local(),
            Duration::from_secs(5),
            vec![],
        )
    }

    #[tokio::test]
    async fn local_writes_are_atomic_and_keep_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let root = RemotePath::new(dir.path().join("out").to_str().unwrap()).unwrap();
        let w = LocalConnector::new();
        w.check_writable(&conn(), &root).await.unwrap();
        let file = RemotePath::new(format!("{root}/a/b.txt")).unwrap();
        assert_eq!(w.exists(&conn(), &file).await.unwrap(), None);
        w.create_dir_all(&conn(), &RemotePath::new(format!("{root}/a")).unwrap())
            .await
            .unwrap();
        let modified = DateTime::<Utc>::from_timestamp(1_700_000_000, 0);
        let n = w
            .write_atomic(
                &conn(),
                &file,
                &EntryMeta {
                    size: Some(5),
                    modified,
                    unix_mode: Some(0o600),
                },
                Box::new(Cursor::new(b"hello".to_vec())),
                &TransferContext::detached(CancellationToken::new()),
            )
            .await
            .unwrap();
        assert_eq!(n, 5);
        let st = w.exists(&conn(), &file).await.unwrap().unwrap();
        assert_eq!(st.size, 5);
        assert_eq!(st.modified, modified);
        assert!(w.exists(&conn(), &root).await.unwrap().unwrap().is_dir);
    }
}

/// `FileWriter` for a Docker volume (RF-58): the files of a restore go to its mount point
/// through the SSH login of the Docker access (as SFTP), or straight to this computer.
#[derive(Default)]
pub struct DockerVolumeWriter {
    sftp: SftpConnector,
    local: LocalConnector,
}

impl DockerVolumeWriter {
    #[must_use]
    pub fn new() -> Self {
        Self {
            sftp: SftpConnector::new(),
            local: LocalConnector::new(),
        }
    }

    fn files(conn: &ResolvedAccess) -> Result<(ResolvedAccess, bool), ConnectorError> {
        let access = conn.docker_files_access().ok_or_else(|| {
            ConnectorError::new(
                arka_application::ports::ConnectorErrorKind::InvalidInput,
                "a Docker volume needs the resolved SSH login of the Docker access",
            )
        })?;
        let local = access.kind() == AccessKind::Local;
        Ok((conn.clone().with_access(access), local))
    }

    fn writer(&self, local: bool) -> &dyn FileWriter {
        if local { &self.local } else { &self.sftp }
    }
}

#[async_trait]
impl FileWriter for DockerVolumeWriter {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Docker
    }

    async fn check_writable(
        &self,
        conn: &ResolvedAccess,
        dir: &RemotePath,
    ) -> Result<(), ConnectorError> {
        let (conn, local) = Self::files(conn)?;
        self.writer(local).check_writable(&conn, dir).await
    }

    async fn exists(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Option<RemoteStat>, ConnectorError> {
        let (conn, local) = Self::files(conn)?;
        self.writer(local).exists(&conn, path).await
    }

    async fn create_dir_all(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<(), ConnectorError> {
        let (conn, local) = Self::files(conn)?;
        self.writer(local).create_dir_all(&conn, path).await
    }

    async fn write_atomic(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        meta: &EntryMeta,
        data: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
    ) -> Result<u64, ConnectorError> {
        let (conn, local) = Self::files(conn)?;
        self.writer(local)
            .write_atomic(&conn, path, meta, data, ctx)
            .await
    }
}
