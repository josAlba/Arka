//! The file explorer over FTP/FTPS (SDD §11.6 `RemoteFs`, §14.12): the home folder (`PWD`),
//! one folder (`MKD`), renames that never replace by accident (`RNFR`/`RNTO`) and recursive,
//! cancellable removals (`DELE`/`RMD`). Reading from an offset is `FtpClient::open_at`.

use super::{FtpClient, join, map_ftp_err};
use crate::common::{CancellationToken, EngineError, Result};
use crate::files::{EntryKind, ListOptions};
use crate::sftp_fs::RemoveTotals;

impl FtpClient {
    /// The folder the session starts in (`PWD`).
    pub async fn home(&mut self) -> Result<String> {
        self.stream().pwd().await.map_err(|e| map_ftp_err(e, "PWD"))
    }

    /// Creates one folder (its parent exists). An existing name is `AlreadyExists`.
    pub async fn create_dir(&mut self, path: &str) -> Result<()> {
        if self.stat(path).await?.is_some() {
            return Err(EngineError::AlreadyExists(path.to_owned()));
        }
        self.stream()
            .mkdir(path)
            .await
            .map_err(|e| map_ftp_err(e, path))
    }

    /// Renames `from` to `to`. Without `overwrite` an existing target is `AlreadyExists`;
    /// with it, a server that refuses to replace gets the old one deleted first.
    pub async fn rename_path(&mut self, from: &str, to: &str, overwrite: bool) -> Result<()> {
        let exists = self.stat(to).await?.is_some();
        if exists && !overwrite {
            return Err(EngineError::AlreadyExists(to.to_owned()));
        }
        match self.stream().rename(from, to).await {
            Ok(()) => Ok(()),
            Err(e) if exists => {
                tracing::debug!(error = %e, "ftp rename over an existing file refused, replacing");
                self.remove_file(to).await?;
                self.stream()
                    .rename(from, to)
                    .await
                    .map_err(|e| map_ftp_err(e, from))
            }
            Err(e) => Err(map_ftp_err(e, from)),
        }
    }

    /// Removes a file, or a folder (`recursive` for one with entries) depth first. Checks the
    /// cancellation between entries; `progress` receives the running totals.
    pub async fn remove_tree(
        &mut self,
        path: &str,
        recursive: bool,
        progress: &(dyn Fn(RemoveTotals) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<RemoveTotals> {
        let Some(stat) = self.stat(path).await? else {
            return Err(EngineError::NotFound(path.to_owned()));
        };
        let mut totals = RemoveTotals::default();
        if !stat.is_dir {
            self.remove_file(path).await?;
            totals.files = 1;
            totals.bytes = stat.size;
            progress(totals);
            return Ok(totals);
        }
        let mut stack: Vec<(String, bool)> = vec![(path.to_owned(), false)];
        while let Some((dir, listed)) = stack.pop() {
            if cancel.is_cancelled() {
                return Err(EngineError::Cancelled);
            }
            if listed {
                self.stream()
                    .rmdir(dir.as_str())
                    .await
                    .map_err(|e| map_ftp_err(e, &dir))?;
                totals.dirs += 1;
                progress(totals);
                continue;
            }
            let entries = self
                .list_detailed(&dir, &[], &["*/*".to_owned()], ListOptions::default())
                .await?
                .entries;
            if !entries.is_empty() && !recursive {
                return Err(EngineError::InvalidInput(format!("{dir} is not empty")));
            }
            stack.push((dir.clone(), true));
            for entry in entries {
                if cancel.is_cancelled() {
                    return Err(EngineError::Cancelled);
                }
                let child = join(&dir, &entry.rel_path);
                if entry.kind == EntryKind::Dir {
                    stack.push((child, false));
                } else {
                    self.remove_file(&child).await?;
                    totals.files += 1;
                    totals.bytes += entry.size;
                    progress(totals);
                }
            }
        }
        Ok(totals)
    }
}
