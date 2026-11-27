//! `RemoteFs` (SDD §11.6) for SFTP, FTP/FTPS and this computer: the file explorer.
//!
//! - Listings reuse each connector's one-level `read_dir` (the same one the task wizard uses).
//! - Writes are two-phase over the engines' atomic writes: the precondition is checked, the
//!   whole file goes to a temporary name (`write_temp`), the precondition is checked again,
//!   and only then is it renamed over the final name (`commit_temp`); on a conflict, an error
//!   or a cancellation the temporary file is discarded and the target stays as it was.
//! - A file that is replaced keeps its permissions unless the caller gives others.

use std::path::Path;

use arka_application::files::ports::{ByteRange, Precondition, RemoteFs, RemoveStats};
use arka_application::ports::{
    ConnectorError, ConnectorErrorKind, EntryMeta, FileSource, RemoteEntry, RemoteStat,
    ResolvedAccess, Transfer, TransferContext,
};
use arka_domain::inventory::AccessKind;
use arka_domain::tasks::RemotePath;
use arka_engines::local_write::{self, FileStat, WriteMeta};
use arka_engines::sftp_fs::RemoveTotals;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::io::{AsyncRead, AsyncReadExt};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt as _;

use super::compat::{FuturesRead, TokioRead};
use super::errors::{map_engine_error, map_io_error};
use super::local::native_path;
use super::{FtpConnector, LocalConnector, SftpConnector};

fn remote_stat(s: FileStat) -> RemoteStat {
    RemoteStat {
        is_dir: s.is_dir,
        size: s.size,
        modified: s.mtime.and_then(|t| DateTime::<Utc>::from_timestamp(t, 0)),
    }
}

fn conflict(path: &RemotePath, why: &str) -> ConnectorError {
    ConnectorError::new(ConnectorErrorKind::Conflict, format!("{path}: {why}"))
}

/// SHA-256 (hex) of everything `reader` yields.
pub(crate) async fn sha256_of(
    mut reader: Box<dyn AsyncRead + Unpin + Send>,
) -> Result<String, ConnectorError> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .await
            .map_err(|e| map_io_error(&e, "hash"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_digest(&hasher.finalize()))
}

pub fn hex_digest(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The cheap part of a precondition (existence, kind, size and date). `Ok(true)` when the
/// SHA-256 must still be compared.
fn check_stat(
    path: &RemotePath,
    current: Option<&FileStat>,
    expect: &Precondition,
) -> Result<bool, ConnectorError> {
    match (expect, current) {
        (Precondition::Any, _) | (Precondition::NotExists, None) => Ok(false),
        (Precondition::NotExists, Some(_)) => Err(conflict(path, "already exists")),
        (Precondition::Unchanged { .. }, None) => Err(conflict(path, "no longer exists")),
        (Precondition::Unchanged { .. }, Some(s)) if s.is_dir => {
            Err(conflict(path, "is a folder now"))
        }
        (
            Precondition::Unchanged {
                size,
                modified,
                sha256,
            },
            Some(s),
        ) => {
            if s.size != *size {
                return Err(conflict(path, "the size changed"));
            }
            let now = s.mtime.and_then(|t| DateTime::<Utc>::from_timestamp(t, 0));
            if let (Some(expected), Some(now)) = (modified, now)
                && *expected != now
            {
                return Err(conflict(path, "the modification date changed"));
            }
            Ok(sha256.is_some())
        }
    }
}

fn expected_hash(expect: &Precondition) -> Option<&str> {
    match expect {
        Precondition::Unchanged {
            sha256: Some(h), ..
        } => Some(h),
        _ => None,
    }
}

fn write_meta(meta: &EntryMeta, current: Option<&FileStat>) -> WriteMeta {
    WriteMeta {
        mtime: meta.modified.map(|m| m.timestamp()),
        mode: meta
            .unix_mode
            .or_else(|| current.filter(|c| !c.is_dir).and_then(|c| c.mode)),
    }
}

fn byte_progress(ctx: &TransferContext) -> impl Fn(u64) + Send + Sync + '_ {
    move |written| {
        ctx.report(Transfer {
            bytes: written,
            items: 0,
            current_item: None,
        });
    }
}

fn remove_progress(ctx: &TransferContext) -> impl Fn(RemoveTotals) + Send + Sync + '_ {
    move |t| {
        ctx.report(Transfer {
            bytes: t.bytes,
            items: t.files + t.dirs,
            current_item: None,
        });
    }
}

const fn remove_stats(t: RemoveTotals) -> RemoveStats {
    RemoveStats {
        files: t.files,
        dirs: t.dirs,
        bytes: t.bytes,
    }
}

fn invalid(message: String) -> ConnectorError {
    ConnectorError::new(ConnectorErrorKind::InvalidInput, message)
}

/// A reader limited to `length` bytes (`None`: to the end).
fn limited<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
    reader: R,
    length: Option<u64>,
) -> Box<dyn AsyncRead + Unpin + Send> {
    Box::new(TokioRead(reader.take(length.unwrap_or(u64::MAX))))
}

// --- SFTP ----------------------------------------------------------------------------------

#[async_trait]
impl RemoteFs for SftpConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Sftp
    }

    async fn home(&self, conn: &ResolvedAccess) -> Result<RemotePath, ConnectorError> {
        let home = self
            .with_client(conn, |client| async move {
                client.home().await.map_err(map_engine_error)
            })
            .await?;
        RemotePath::new(&home).map_err(|e| invalid(e.to_string()))
    }

    async fn list(
        &self,
        conn: &ResolvedAccess,
        dir: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError> {
        FileSource::read_dir(self, conn, dir).await
    }

    async fn stat(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Option<RemoteStat>, ConnectorError> {
        self.with_client(conn, |client| async move {
            client
                .stat(path.as_str())
                .await
                .map(|s| s.map(remote_stat))
                .map_err(map_engine_error)
        })
        .await
    }

    async fn read(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        range: Option<ByteRange>,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError> {
        let range = range.unwrap_or(ByteRange {
            offset: 0,
            length: None,
        });
        let reader = self
            .with_client(conn, |client| async move {
                if client
                    .stat(path.as_str())
                    .await
                    .map_err(map_engine_error)?
                    .is_some_and(|s| s.is_dir)
                {
                    return Err(invalid(format!("{path} is a folder")));
                }
                client
                    .open_range(path.as_str(), range.offset, range.length)
                    .await
                    .map_err(map_engine_error)
            })
            .await?;
        Ok(Box::new(TokioRead(reader)))
    }

    async fn write_atomic(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        meta: &EntryMeta,
        data: Box<dyn AsyncRead + Unpin + Send>,
        expect: Precondition,
        ctx: &TransferContext,
    ) -> Result<RemoteStat, ConnectorError> {
        let client = self.client(conn).await?;
        let stat = |c: &arka_engines::sftp::SftpClient| {
            let c = c.clone();
            async move { c.stat(path.as_str()).await.map_err(map_engine_error) }
        };
        let current = stat(&client).await?;
        if check_stat(path, current.as_ref(), &expect)?
            && let Some(expected) = expected_hash(&expect)
        {
            let reader = client
                .open_range(path.as_str(), 0, None)
                .await
                .map_err(map_engine_error)?;
            if sha256_of(Box::new(TokioRead(reader))).await? != expected {
                return Err(conflict(path, "the content changed"));
            }
        }
        let progress = byte_progress(ctx);
        let temp = client
            .write_temp(
                path.as_str(),
                write_meta(meta, current.as_ref()),
                FuturesRead(data),
                &progress,
                &ctx.cancel,
            )
            .await
            .map_err(map_engine_error)?;
        // Checked again right before the rename.
        let again = match stat(&client).await {
            Ok(s) => check_stat(path, s.as_ref(), &expect).map(drop),
            Err(e) => Err(e),
        };
        if let Err(e) = again.and_then(|()| ctx.check()) {
            client.discard_temp(temp).await;
            return Err(e);
        }
        client.commit_temp(temp).await.map_err(map_engine_error)?;
        stat(&client)
            .await?
            .map(remote_stat)
            .ok_or_else(|| conflict(path, "vanished after the write"))
    }

    async fn create_dir(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<(), ConnectorError> {
        let client = self.client(conn).await?;
        client
            .create_dir(path.as_str())
            .await
            .map_err(map_engine_error)
    }

    async fn rename(
        &self,
        conn: &ResolvedAccess,
        from: &RemotePath,
        to: &RemotePath,
        overwrite: bool,
    ) -> Result<(), ConnectorError> {
        let client = self.client(conn).await?;
        client
            .rename_path(from.as_str(), to.as_str(), overwrite)
            .await
            .map_err(map_engine_error)
    }

    async fn remove(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        recursive: bool,
        ctx: &TransferContext,
    ) -> Result<RemoveStats, ConnectorError> {
        let client = self.client(conn).await?;
        let progress = remove_progress(ctx);
        client
            .remove_tree(path.as_str(), recursive, &progress, &ctx.cancel)
            .await
            .map(remove_stats)
            .map_err(map_engine_error)
    }
}

// --- FTP / FTPS ----------------------------------------------------------------------------

/// Runs an engine call on the connection handed to a [`FtpConnector::run`] closure.
macro_rules! on_ftp {
    ($client:ident, $body:expr) => {
        Box::pin(async move {
            let mut $client = $client;
            let res = $body.await.map_err(map_engine_error);
            ($client, res)
        })
    };
}

#[async_trait]
impl RemoteFs for FtpConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Ftp
    }

    async fn home(&self, conn: &ResolvedAccess) -> Result<RemotePath, ConnectorError> {
        let home = self.run(conn, |c| on_ftp!(c, c.home())).await?;
        RemotePath::new(&home).map_err(|e| invalid(e.to_string()))
    }

    async fn list(
        &self,
        conn: &ResolvedAccess,
        dir: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError> {
        FileSource::read_dir(self, conn, dir).await
    }

    async fn stat(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Option<RemoteStat>, ConnectorError> {
        Ok(self
            .run(conn, |c| on_ftp!(c, c.stat(path.as_str())))
            .await?
            .map(remote_stat))
    }

    async fn read(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        range: Option<ByteRange>,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError> {
        if RemoteFs::stat(self, conn, path)
            .await?
            .is_some_and(|s| s.is_dir)
        {
            return Err(invalid(format!("{path} is a folder")));
        }
        let range = range.unwrap_or(ByteRange {
            offset: 0,
            length: None,
        });
        let reader = self.open_at(conn, path.as_str(), range.offset).await?;
        Ok(limited(reader, range.length))
    }

    async fn write_atomic(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        meta: &EntryMeta,
        data: Box<dyn AsyncRead + Unpin + Send>,
        expect: Precondition,
        ctx: &TransferContext,
    ) -> Result<RemoteStat, ConnectorError> {
        let current = self
            .run(conn, |c| on_ftp!(c, c.stat(path.as_str())))
            .await?;
        if check_stat(path, current.as_ref(), &expect)?
            && let Some(expected) = expected_hash(&expect)
        {
            // Another connection of the pool reads it (one transfer per connection).
            let reader = self.open_at(conn, path.as_str(), 0).await?;
            if sha256_of(Box::new(TokioRead(reader))).await? != expected {
                return Err(conflict(path, "the content changed"));
            }
        }
        let wmeta = write_meta(meta, current.as_ref());
        let progress = byte_progress(ctx);
        let expect = &expect;
        let progress = &progress;
        self.run(conn, move |mut client| {
            Box::pin(async move {
                let res = async {
                    let temp = client
                        .write_temp(
                            path.as_str(),
                            wmeta,
                            FuturesRead(data),
                            progress,
                            &ctx.cancel,
                        )
                        .await
                        .map_err(map_engine_error)?;
                    let again = match client.stat(path.as_str()).await {
                        Ok(s) => check_stat(path, s.as_ref(), expect).map(drop),
                        Err(e) => Err(map_engine_error(e)),
                    };
                    if let Err(e) = again.and_then(|()| ctx.check()) {
                        client.discard_temp(temp).await;
                        return Err(e);
                    }
                    client.commit_temp(temp).await.map_err(map_engine_error)?;
                    client
                        .stat(path.as_str())
                        .await
                        .map_err(map_engine_error)?
                        .map(remote_stat)
                        .ok_or_else(|| conflict(path, "vanished after the write"))
                }
                .await;
                (client, res)
            })
        })
        .await
    }

    async fn create_dir(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<(), ConnectorError> {
        self.run(conn, |c| on_ftp!(c, c.create_dir(path.as_str())))
            .await
    }

    async fn rename(
        &self,
        conn: &ResolvedAccess,
        from: &RemotePath,
        to: &RemotePath,
        overwrite: bool,
    ) -> Result<(), ConnectorError> {
        self.run(conn, |c| {
            on_ftp!(c, c.rename_path(from.as_str(), to.as_str(), overwrite))
        })
        .await
    }

    async fn remove(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        recursive: bool,
        ctx: &TransferContext,
    ) -> Result<RemoveStats, ConnectorError> {
        let progress = remove_progress(ctx);
        let progress = &progress;
        self.run(conn, |c| {
            on_ftp!(c, async {
                c.remove_tree(path.as_str(), recursive, progress, &ctx.cancel)
                    .await
                    .map(remove_stats)
            })
        })
        .await
    }
}

// --- This computer -------------------------------------------------------------------------

fn local(path: &RemotePath) -> std::path::PathBuf {
    native_path(path.as_str())
}

#[async_trait]
impl RemoteFs for LocalConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Local
    }

    async fn home(&self, _conn: &ResolvedAccess) -> Result<RemotePath, ConnectorError> {
        let home = dirs::home_dir()
            .ok_or_else(|| ConnectorError::new(ConnectorErrorKind::NotFound, "no home folder"))?;
        RemotePath::new(home.to_string_lossy()).map_err(|e| invalid(e.to_string()))
    }

    async fn list(
        &self,
        conn: &ResolvedAccess,
        dir: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError> {
        FileSource::read_dir(self, conn, dir).await
    }

    async fn stat(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Option<RemoteStat>, ConnectorError> {
        local_write::stat(&local(path))
            .await
            .map(|s| s.map(remote_stat))
            .map_err(map_engine_error)
    }

    async fn read(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
        range: Option<ByteRange>,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError> {
        use tokio::io::AsyncSeekExt;
        let native = local(path);
        if tokio::fs::metadata(&native).await.is_ok_and(|m| m.is_dir()) {
            return Err(invalid(format!("{path} is a folder")));
        }
        let mut file = tokio::fs::File::open(&native)
            .await
            .map_err(|e| map_io_error(&e, path.as_str()))?;
        let range = range.unwrap_or(ByteRange {
            offset: 0,
            length: None,
        });
        if range.offset > 0 {
            file.seek(std::io::SeekFrom::Start(range.offset))
                .await
                .map_err(|e| map_io_error(&e, path.as_str()))?;
        }
        Ok(limited(file, range.length))
    }

    async fn write_atomic(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
        meta: &EntryMeta,
        data: Box<dyn AsyncRead + Unpin + Send>,
        expect: Precondition,
        ctx: &TransferContext,
    ) -> Result<RemoteStat, ConnectorError> {
        let native = local(path);
        let stat = |p: &Path| {
            let p = p.to_path_buf();
            async move { local_write::stat(&p).await.map_err(map_engine_error) }
        };
        let current = stat(&native).await?;
        if check_stat(path, current.as_ref(), &expect)?
            && let Some(expected) = expected_hash(&expect)
        {
            let file = tokio::fs::File::open(&native)
                .await
                .map_err(|e| map_io_error(&e, path.as_str()))?;
            if sha256_of(Box::new(TokioRead(file))).await? != expected {
                return Err(conflict(path, "the content changed"));
            }
        }
        let progress = byte_progress(ctx);
        let temp = local_write::write_temp(
            &native,
            write_meta(meta, current.as_ref()),
            FuturesRead(data),
            &progress,
            &ctx.cancel,
        )
        .await
        .map_err(map_engine_error)?;
        let again = match stat(&native).await {
            Ok(s) => check_stat(path, s.as_ref(), &expect).map(drop),
            Err(e) => Err(e),
        };
        if let Err(e) = again.and_then(|()| ctx.check()) {
            local_write::discard_temp(temp).await;
            return Err(e);
        }
        local_write::commit_temp(temp)
            .await
            .map_err(map_engine_error)?;
        stat(&native)
            .await?
            .map(remote_stat)
            .ok_or_else(|| conflict(path, "vanished after the write"))
    }

    async fn create_dir(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<(), ConnectorError> {
        local_write::create_dir(&local(path))
            .await
            .map_err(map_engine_error)
    }

    async fn rename(
        &self,
        _conn: &ResolvedAccess,
        from: &RemotePath,
        to: &RemotePath,
        overwrite: bool,
    ) -> Result<(), ConnectorError> {
        local_write::rename(&local(from), &local(to), overwrite)
            .await
            .map_err(map_engine_error)
    }

    async fn remove(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
        recursive: bool,
        ctx: &TransferContext,
    ) -> Result<RemoveStats, ConnectorError> {
        let progress = remove_progress(ctx);
        local_write::remove_tree(&local(path), recursive, &progress, &ctx.cancel)
            .await
            .map(remove_stats)
            .map_err(map_engine_error)
    }
}
