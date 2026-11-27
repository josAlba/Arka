//! The file explorer over SFTP (SDD §11.6 `RemoteFs`, §14.12): the home folder, reading a
//! range of a file, one folder, renames that never replace by accident and recursive,
//! cancellable removals. Atomic writes live in [`crate::sftp_write`].

use std::io::SeekFrom;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use russh_sftp::client::fs::File as SftpFile;
use russh_sftp::protocol::StatusCode;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, ReadBuf, Take};

use crate::common::{CancellationToken, EngineError, Result};
use crate::sftp::{SftpClient, map_sftp_error};

/// What a removal deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RemoveTotals {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
}

fn missing(e: &russh_sftp::client::error::Error) -> bool {
    matches!(e, russh_sftp::client::error::Error::Status(s) if s.status_code == StatusCode::NoSuchFile)
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

impl SftpClient {
    /// The folder the session starts in (`realpath .`).
    pub async fn home(&self) -> Result<String> {
        self.session()
            .canonicalize(".")
            .await
            .map_err(|e| map_sftp_error(&e, "."))
    }

    /// Opens `path` from `offset`, reading at most `length` bytes (`None` = to the end).
    pub async fn open_range(
        &self,
        path: &str,
        offset: u64,
        length: Option<u64>,
    ) -> Result<SftpRangeReader> {
        let mut file = self
            .session()
            .open(path)
            .await
            .map_err(|e| map_sftp_error(&e, path))?;
        if offset > 0 {
            file.seek(SeekFrom::Start(offset))
                .await
                .map_err(|e| EngineError::from_io(&e, path))?;
        }
        Ok(SftpRangeReader {
            file: file.take(length.unwrap_or(u64::MAX)),
            _client: Arc::new(self.clone()),
        })
    }

    /// Creates one folder (its parent exists). An existing name is `AlreadyExists`.
    pub async fn create_dir(&self, path: &str) -> Result<()> {
        if self.stat(path).await?.is_some() {
            return Err(EngineError::AlreadyExists(path.to_owned()));
        }
        self.session()
            .create_dir(path)
            .await
            .map_err(|e| map_sftp_error(&e, path))
    }

    /// Renames `from` to `to`. Without `overwrite` an existing target is `AlreadyExists`
    /// (plain SFTP `rename` refuses it too); with it, `posix-rename@openssh.com` replaces it
    /// atomically (or, without the extension, the old one is removed first).
    pub async fn rename_path(&self, from: &str, to: &str, overwrite: bool) -> Result<()> {
        let sftp = self.session();
        if !overwrite {
            if self.stat(to).await?.is_some() {
                return Err(EngineError::AlreadyExists(to.to_owned()));
            }
            return sftp
                .rename(from, to)
                .await
                .map_err(|e| map_sftp_error(&e, from));
        }
        if sftp
            .posix_rename(from, to)
            .await
            .map_err(|e| map_sftp_error(&e, from))?
        {
            return Ok(());
        }
        if let Err(e) = sftp.remove_file(to).await
            && !missing(&e)
        {
            return Err(map_sftp_error(&e, to));
        }
        sftp.rename(from, to)
            .await
            .map_err(|e| map_sftp_error(&e, from))
    }

    /// Removes a file, or a folder (`recursive` for one with entries) depth first. Checks the
    /// cancellation between entries; `progress` receives the running totals. Symbolic links
    /// are removed, never followed.
    pub async fn remove_tree(
        &self,
        path: &str,
        recursive: bool,
        progress: &(dyn Fn(RemoveTotals) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<RemoveTotals> {
        let sftp = self.session();
        let md = sftp
            .symlink_metadata(path)
            .await
            .map_err(|e| map_sftp_error(&e, path))?;
        let mut totals = RemoveTotals::default();
        if !md.is_dir() {
            sftp.remove_file(path)
                .await
                .map_err(|e| map_sftp_error(&e, path))?;
            totals.files = 1;
            totals.bytes = md.len();
            progress(totals);
            return Ok(totals);
        }
        // Depth first: (folder, children listed?).
        let mut stack: Vec<(String, bool)> = vec![(path.to_owned(), false)];
        while let Some((dir, listed)) = stack.pop() {
            if cancel.is_cancelled() {
                return Err(EngineError::Cancelled);
            }
            if listed {
                sftp.remove_dir(dir.as_str())
                    .await
                    .map_err(|e| map_sftp_error(&e, &dir))?;
                totals.dirs += 1;
                progress(totals);
                continue;
            }
            let entries: Vec<_> = sftp
                .read_dir(dir.as_str())
                .await
                .map_err(|e| map_sftp_error(&e, &dir))?
                .filter(|e| e.file_name() != "." && e.file_name() != "..")
                .collect();
            if !entries.is_empty() && !recursive {
                return Err(EngineError::InvalidInput(format!("{dir} is not empty")));
            }
            stack.push((dir.clone(), true));
            for entry in entries {
                if cancel.is_cancelled() {
                    return Err(EngineError::Cancelled);
                }
                let child = join(&dir, &entry.file_name());
                let md = entry.metadata();
                if md.is_dir() && !md.is_symlink() {
                    stack.push((child, false));
                } else {
                    sftp.remove_file(child.as_str())
                        .await
                        .map_err(|e| map_sftp_error(&e, &child))?;
                    totals.files += 1;
                    totals.bytes += md.len();
                    progress(totals);
                }
            }
        }
        Ok(totals)
    }
}

/// A range of a remote file (`AsyncRead`). Keeps the SSH connection alive.
pub struct SftpRangeReader {
    file: Take<SftpFile>,
    _client: Arc<SftpClient>,
}

impl std::fmt::Debug for SftpRangeReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SftpRangeReader")
            .field("remaining", &self.file.limit())
            .finish_non_exhaustive()
    }
}

impl AsyncRead for SftpRangeReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.file).poll_read(cx, buf)
    }
}
