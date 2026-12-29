//! Writes over SFTP, for restoring files to a server (SDD §10.7, §11.5).
//!
//! - `mkdir -p` folder by folder.
//! - Atomic writes: a temporary file next to the final one, `setstat` of the modification
//!   time and permissions, then `posix-rename@openssh.com` over the final name (or, if the
//!   server lacks it, remove + rename). On error or cancellation the temporary file is
//!   removed.

use russh_sftp::client::fs::Metadata;
use russh_sftp::protocol::StatusCode;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::common::{CancellationToken, EngineError, Result};
use crate::local_write::{FileStat, WriteMeta, temp_name};

/// A complete temporary file on the server, not visible yet (see [`SftpClient::write_temp`]).
#[derive(Debug)]
pub struct SftpTemp {
    temp: String,
    path: String,
    written: u64,
}

impl SftpTemp {
    #[must_use]
    pub const fn written(&self) -> u64 {
        self.written
    }
}
use crate::sftp::{SftpClient, map_sftp_error};

fn is_missing(e: &russh_sftp::client::error::Error) -> bool {
    matches!(e, russh_sftp::client::error::Error::Status(s) if s.status_code == StatusCode::NoSuchFile)
}

/// `/a/b/c` → (`/a/b`, `c`).
fn split(path: &str) -> Result<(&str, &str)> {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rsplit_once('/') {
        Some((dir, name)) if !name.is_empty() => Ok((if dir.is_empty() { "/" } else { dir }, name)),
        _ => Err(EngineError::InvalidInput(format!("no file name in {path}"))),
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

impl SftpClient {
    /// The file or folder at `path`, if any (symbolic links are not followed).
    pub async fn stat(&self, path: &str) -> Result<Option<FileStat>> {
        match self.session().symlink_metadata(path).await {
            Ok(md) => Ok(Some(FileStat {
                is_dir: md.is_dir(),
                size: md.len(),
                mtime: md.mtime.map(i64::from),
                mode: md.permissions.map(|p| p & 0o7777),
            })),
            Err(e) if is_missing(&e) => Ok(None),
            Err(e) => Err(map_sftp_error(&e, path)),
        }
    }

    /// `mkdir -p` (absolute paths).
    pub async fn create_dir_all(&self, path: &str) -> Result<()> {
        let mut current = String::new();
        for part in path.split('/').filter(|p| !p.is_empty()) {
            current.push('/');
            current.push_str(part);
            match self.session().metadata(current.as_str()).await {
                Ok(md) if md.is_dir() => continue,
                Ok(_) => {
                    return Err(EngineError::InvalidInput(format!(
                        "{current} exists and is not a folder"
                    )));
                }
                Err(e) if is_missing(&e) => {}
                Err(e) => return Err(map_sftp_error(&e, &current)),
            }
            if let Err(e) = self.session().create_dir(current.as_str()).await {
                // Created meanwhile by someone else?
                match self.session().metadata(current.as_str()).await {
                    Ok(md) if md.is_dir() => {}
                    _ => return Err(map_sftp_error(&e, &current)),
                }
            }
        }
        Ok(())
    }

    /// Creates `dir` if needed and checks that a file can be written in it.
    pub async fn check_writable(&self, dir: &str) -> Result<()> {
        self.create_dir_all(dir).await?;
        let probe = join(dir, &temp_name("probe"));
        let mut file = self
            .session()
            .create(probe.as_str())
            .await
            .map_err(|e| map_sftp_error(&e, &probe))?;
        let _ = file.shutdown().await;
        drop(file);
        self.session()
            .remove_file(probe.as_str())
            .await
            .map_err(|e| map_sftp_error(&e, &probe))
    }

    /// Writes `data` to `path` atomically (see the module docs). The folder must exist.
    pub async fn write_atomic<R>(
        &self,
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

    /// Phase one: the whole file under a temporary name next to `path`, with its date and
    /// permissions. On error or cancellation the temporary file is removed.
    pub async fn write_temp<R>(
        &self,
        path: &str,
        meta: WriteMeta,
        mut data: R,
        progress: &(dyn Fn(u64) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<SftpTemp>
    where
        R: AsyncRead + Unpin + Send,
    {
        let (dir, name) = split(path)?;
        let temp = join(dir, &temp_name(name));
        let sftp = self.session();
        let result = async {
            let mut file = sftp
                .create(temp.as_str())
                .await
                .map_err(|e| map_sftp_error(&e, &temp))?;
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
                file.write_all(&buf[..n])
                    .await
                    .map_err(|e| EngineError::from_io(&e, &temp))?;
                written += n as u64;
                progress(written);
            }
            file.flush()
                .await
                .map_err(|e| EngineError::from_io(&e, &temp))?;
            file.shutdown()
                .await
                .map_err(|e| EngineError::from_io(&e, &temp))?;
            drop(file);
            if meta.mtime.is_some() || meta.mode.is_some() {
                let mtime = meta.mtime.and_then(|m| u32::try_from(m).ok());
                let attrs = Metadata {
                    size: None,
                    uid: None,
                    user: None,
                    gid: None,
                    group: None,
                    permissions: meta.mode.map(|m| m & 0o7777),
                    atime: mtime,
                    mtime,
                };
                // Best effort, like FTP and the local destination: some servers accept
                // `chmod` but not the dates (or the other way round). Losing a complete
                // upload because a date cannot be set is worse than the date.
                if let Err(e) = sftp.set_metadata(temp.as_str(), attrs).await {
                    // The dates may be what it refuses: a private file stays private.
                    if mtime.is_some() && meta.mode.is_some() {
                        let only_mode = Metadata {
                            size: None,
                            uid: None,
                            user: None,
                            gid: None,
                            group: None,
                            permissions: meta.mode.map(|m| m & 0o7777),
                            atime: None,
                            mtime: None,
                        };
                        if let Err(e) = sftp.set_metadata(temp.as_str(), only_mode).await {
                            tracing::warn!(path = %temp, error = %e, "sftp: permissions not applied");
                        }
                    }
                    tracing::warn!(path = %temp, error = %e, "sftp: metadata not applied; the file is kept");
                }
            }
            Ok(written)
        }
        .await;
        match result {
            Ok(written) => Ok(SftpTemp {
                temp,
                path: path.to_owned(),
                written,
            }),
            Err(e) => {
                let _ = sftp.remove_file(temp.as_str()).await;
                Err(e)
            }
        }
    }

    /// Phase two: renames the temporary file over its final name (`posix-rename`, or remove +
    /// rename on servers without it). On error the temporary file is removed.
    pub async fn commit_temp(&self, temp: SftpTemp) -> Result<u64> {
        let sftp = self.session();
        let result = async {
            let renamed = sftp
                .posix_rename(temp.temp.as_str(), temp.path.as_str())
                .await
                .map_err(|e| map_sftp_error(&e, &temp.path))?;
            if !renamed {
                // Plain SFTP rename refuses an existing target.
                if let Err(e) = sftp.remove_file(temp.path.as_str()).await
                    && !is_missing(&e)
                {
                    return Err(map_sftp_error(&e, &temp.path));
                }
                sftp.rename(temp.temp.as_str(), temp.path.as_str())
                    .await
                    .map_err(|e| map_sftp_error(&e, &temp.path))?;
            }
            Ok(temp.written)
        }
        .await;
        if result.is_err() {
            let _ = sftp.remove_file(temp.temp.as_str()).await;
        }
        result
    }

    /// Removes a temporary file that will not be committed.
    pub async fn discard_temp(&self, temp: SftpTemp) {
        let _ = self.session().remove_file(temp.temp.as_str()).await;
    }

    /// Removes a file (`NotFound` if it does not exist).
    pub async fn remove_file(&self, path: &str) -> Result<()> {
        self.session()
            .remove_file(path)
            .await
            .map_err(|e| map_sftp_error(&e, path))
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
        assert_eq!(join("/", "a"), "/a");
        assert_eq!(join("/x", "a"), "/x/a");
    }
}
