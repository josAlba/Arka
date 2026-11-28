//! Writes over FTP, for restoring files to a server (SDD §10.7, §11.5).
//!
//! - `mkdir -p` folder by folder (`MKD`, an existing folder is fine).
//! - Atomic writes: the data goes to a temporary name next to the final one (`STOR`), gets its
//!   modification time (`MFMT`, or the `MDTM <time> <path>` form of vsftpd) and permissions
//!   (`SITE CHMOD`, best-effort), and is renamed over the final name (`RNFR`/`RNTO`; if the
//!   server refuses to replace a file, the old one is deleted first). On error or
//!   cancellation the temporary file is deleted.

use suppaftp::Status;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use super::listing::{parse_mlsd_line, probe_path};
use super::{FtpClient, OK_STATUSES, format_ftp_time, join, map_ftp_err, mdtm};
use crate::common::{CancellationToken, EngineError, Result};
use crate::local_write::{FileStat, WriteMeta, temp_name};

/// `/a/b/c` → (`/a/b`, `c`).
fn split(path: &str) -> Result<(&str, &str)> {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rsplit_once('/') {
        Some((dir, name)) if !name.is_empty() => Ok((if dir.is_empty() { "/" } else { dir }, name)),
        _ => Err(EngineError::InvalidInput(format!("no file name in {path}"))),
    }
}

impl FtpClient {
    /// The file or folder at `path`, if any.
    pub async fn stat(&mut self, path: &str) -> Result<Option<FileStat>> {
        if self.supports_mlst() {
            match self.stream().mlst(Some(path)).await {
                Ok(line) => {
                    if let Some(e) = parse_mlsd_line(&line) {
                        return Ok(Some(FileStat {
                            is_dir: e.kind == crate::files::EntryKind::Dir,
                            size: e.size,
                            mtime: e.mtime,
                            mode: e.mode,
                        }));
                    }
                }
                Err(e) => match map_ftp_err(e, path) {
                    EngineError::NotFound(_) => return Ok(None),
                    EngineError::Protocol(_) => {}
                    other => return Err(other),
                },
            }
        }
        match probe_path(self, path).await? {
            None => Ok(None),
            Some((true, _)) => Ok(Some(FileStat {
                is_dir: true,
                size: 0,
                mtime: None,
                mode: None,
            })),
            Some((false, size)) => Ok(Some(FileStat {
                is_dir: false,
                size,
                mtime: mdtm(self, path).await,
                mode: None,
            })),
        }
    }

    /// `mkdir -p` (absolute paths).
    pub async fn create_dir_all(&mut self, path: &str) -> Result<()> {
        let mut current = String::new();
        for part in path.split('/').filter(|p| !p.is_empty()) {
            current.push('/');
            current.push_str(part);
            if self.stream().cwd(current.as_str()).await.is_ok() {
                continue;
            }
            if let Err(e) = self.stream().mkdir(current.as_str()).await {
                // Created meanwhile, or a file with that name?
                if self.stream().cwd(current.as_str()).await.is_err() {
                    return Err(match map_ftp_err(e, &current) {
                        EngineError::NotFound(m) => EngineError::InvalidInput(m),
                        other => other,
                    });
                }
            }
        }
        Ok(())
    }

    /// Creates `dir` if needed and checks that a file can be written in it.
    pub async fn check_writable(&mut self, dir: &str) -> Result<()> {
        self.create_dir_all(dir).await?;
        let probe = join(dir, &temp_name("probe"));
        let mut transfer = self
            .stream()
            .put_with_stream(probe.as_str())
            .await
            .map_err(|e| map_ftp_err(e, &probe))?;
        let _ = transfer.shutdown().await;
        transfer
            .finish()
            .await
            .map_err(|e| map_ftp_err(e, &probe))?;
        self.remove_file(&probe).await
    }

    /// Deletes a file (`NotFound` if it does not exist).
    pub async fn remove_file(&mut self, path: &str) -> Result<()> {
        self.stream()
            .rm(path)
            .await
            .map_err(|e| map_ftp_err(e, path))
    }

    async fn set_mtime(&mut self, path: &str, secs: i64) {
        let stamp = format_ftp_time(secs);
        let command = if self.supports_mfmt() {
            format!("MFMT {stamp} {path}")
        } else {
            format!("MDTM {stamp} {path}")
        };
        if let Err(e) = self
            .stream()
            .custom_command(command, &[Status::File, Status::RequestedFileActionOk])
            .await
        {
            tracing::debug!(path, error = %e, "ftp server cannot set the modification time");
        }
    }

    async fn set_mode(&mut self, path: &str, mode: u32) {
        if let Err(e) = self
            .stream()
            .custom_command(
                format!("SITE CHMOD {:o} {path}", mode & 0o7777),
                &OK_STATUSES,
            )
            .await
        {
            tracing::debug!(path, error = %e, "ftp server cannot set permissions");
        }
    }

    /// Writes `data` to `path` atomically (see the module docs). The folder must exist.
    pub async fn write_atomic<R>(
        &mut self,
        path: &str,
        meta: WriteMeta,
        data: R,
        progress: &(dyn Fn(u64) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<u64>
    where
        R: AsyncRead + Unpin + Send,
    {
        let temp = self.write_temp(path, meta, data, progress, cancel).await?;
        self.commit_temp(temp).await
    }

    /// Phase one: the whole file under a temporary name next to `path` (`STOR`), with its
    /// date and permissions when the server allows. On error or cancellation it is deleted.
    pub async fn write_temp<R>(
        &mut self,
        path: &str,
        meta: WriteMeta,
        mut data: R,
        progress: &(dyn Fn(u64) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<FtpTemp>
    where
        R: AsyncRead + Unpin + Send,
    {
        let (dir, name) = split(path)?;
        let temp = join(dir, &temp_name(name));
        let result: Result<u64> = async {
            let mut transfer = self
                .stream()
                .put_with_stream(temp.as_str())
                .await
                .map_err(|e| map_ftp_err(e, &temp))?;
            let mut buf = vec![0u8; 256 * 1024];
            let mut written = 0u64;
            loop {
                if cancel.is_cancelled() {
                    return Err(EngineError::Cancelled);
                }
                let n = data
                    .read(&mut buf)
                    .await
                    .map_err(|e| EngineError::from_io(&e, path))?;
                if n == 0 {
                    break;
                }
                let chunk = buf.get(..n).unwrap_or_default();
                transfer
                    .write_all(chunk)
                    .await
                    .map_err(|e| EngineError::from_io(&e, &temp))?;
                written += n as u64;
                progress(written);
            }
            transfer.finish().await.map_err(|e| map_ftp_err(e, &temp))?;
            if let Some(mtime) = meta.mtime {
                self.set_mtime(&temp, mtime).await;
            }
            if let Some(mode) = meta.mode {
                self.set_mode(&temp, mode).await;
            }
            Ok(written)
        }
        .await;
        match result {
            Ok(written) => Ok(FtpTemp {
                temp,
                path: path.to_owned(),
                written,
            }),
            Err(e) => {
                self.discard_temp_path(&temp).await;
                Err(e)
            }
        }
    }

    /// Phase two: `RNFR`/`RNTO` over the final name (servers that refuse to replace get the
    /// old file deleted first). On error the temporary file is deleted.
    pub async fn commit_temp(&mut self, temp: FtpTemp) -> Result<u64> {
        let result: Result<u64> = async {
            if let Err(e) = self
                .stream()
                .rename(temp.temp.as_str(), temp.path.as_str())
                .await
            {
                // Some servers refuse to rename over an existing file.
                let first = map_ftp_err(e, &temp.path);
                if !matches!(self.stat(&temp.path).await, Ok(Some(_))) {
                    return Err(first);
                }
                self.remove_file(&temp.path).await?;
                self.stream()
                    .rename(temp.temp.as_str(), temp.path.as_str())
                    .await
                    .map_err(|e| map_ftp_err(e, &temp.path))?;
            }
            Ok(temp.written)
        }
        .await;
        if result.is_err() {
            self.discard_temp_path(&temp.temp).await;
        }
        result
    }

    /// Deletes a temporary file that will not be committed.
    pub async fn discard_temp(&mut self, temp: FtpTemp) {
        self.discard_temp_path(&temp.temp).await;
    }

    async fn discard_temp_path(&mut self, temp: &str) {
        // The reply of a dropped transfer is drained by this command.
        if let Err(e) = self.stream().rm(temp).await {
            tracing::debug!(path = %temp, error = %e, "could not remove a temporary file");
        }
    }
}

/// A complete temporary file on the server, not visible yet (see [`FtpClient::write_temp`]).
#[derive(Debug)]
pub struct FtpTemp {
    temp: String,
    path: String,
    written: u64,
}

impl FtpTemp {
    #[must_use]
    pub const fn written(&self) -> u64 {
        self.written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_split_into_folder_and_name() {
        assert_eq!(split("/var/www/a.txt").unwrap(), ("/var/www", "a.txt"));
        assert_eq!(split("/a.txt").unwrap(), ("/", "a.txt"));
        assert!(split("/").is_err());
    }
}
