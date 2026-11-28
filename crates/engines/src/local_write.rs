//! Atomic writes of restored files on this computer (SDD §10.7).
//!
//! Every file is written to a temporary name next to its final one
//! (`.<name>.arka-<n>.partial`), synced, given its modification time and permissions, and
//! renamed over the final name. On any error or cancellation the temporary file is removed,
//! so nothing half written is ever visible with the final name.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::common::{CancellationToken, EngineError, Result};

/// Metadata to restore on a written file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WriteMeta {
    /// Modification time, seconds since the Unix epoch.
    pub mtime: Option<i64>,
    /// Unix permissions (the 12 low bits).
    pub mode: Option<u32>,
}

/// What exists at a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStat {
    pub is_dir: bool,
    pub size: u64,
    pub mtime: Option<i64>,
    /// Unix permissions (the 12 low bits), when the source reports them.
    pub mode: Option<u32>,
}

/// A complete temporary file next to its final name, not visible yet (two-phase atomic
/// write: [`write_temp`] → check → [`commit_temp`] or [`discard_temp`]).
#[derive(Debug)]
pub struct TempFile {
    temp: PathBuf,
    path: PathBuf,
    written: u64,
}

impl TempFile {
    #[must_use]
    pub const fn written(&self) -> u64 {
        self.written
    }
}

/// Suffix of the temporary files of a restore (also used over SFTP).
pub const PARTIAL_SUFFIX: &str = ".partial";

/// `.<name>.arka-<unique>.partial`, unique within the process.
#[must_use]
pub fn temp_name(file_name: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!(
        ".{file_name}.arka-{}-{n}-{nanos}{PARTIAL_SUFFIX}",
        std::process::id()
    )
}

/// Whether a file name is a temporary file of a restore.
#[must_use]
pub fn is_temp_name(file_name: &str) -> bool {
    file_name.starts_with('.')
        && file_name.contains(".arka-")
        && file_name.ends_with(PARTIAL_SUFFIX)
}

fn io(e: &std::io::Error, path: &Path) -> EngineError {
    EngineError::from_io(e, &path.display().to_string())
}

/// The file or folder at `path`, if any (symbolic links are not followed).
pub async fn stat(path: &Path) -> Result<Option<FileStat>> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(md) => Ok(Some(FileStat {
            is_dir: md.is_dir(),
            size: md.len(),
            mtime: md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|d| i64::try_from(d.as_secs()).ok()),
            mode: unix_mode(&md),
        })),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(&e, path)),
    }
}

/// `mkdir -p`.
pub async fn create_dir_all(path: &Path) -> Result<()> {
    tokio::fs::create_dir_all(path)
        .await
        .map_err(|e| io(&e, path))
}

/// Creates `dir` if needed and checks that a file can be written in it.
pub async fn check_writable(dir: &Path) -> Result<()> {
    create_dir_all(dir).await?;
    let probe = dir.join(temp_name("probe"));
    tokio::fs::write(&probe, b"")
        .await
        .map_err(|e| io(&e, dir))?;
    tokio::fs::remove_file(&probe)
        .await
        .map_err(|e| io(&e, &probe))
}

/// Writes `data` to `path` atomically (see the module docs). The parent folder must exist.
/// Returns the bytes written; `progress` receives the running total.
pub async fn write_atomic<R>(
    path: &Path,
    meta: WriteMeta,
    data: R,
    progress: &(dyn Fn(u64) + Send + Sync),
    cancel: &CancellationToken,
) -> Result<u64>
where
    R: AsyncRead + Unpin + Send,
{
    let temp = write_temp(path, meta, data, progress, cancel).await?;
    commit_temp(temp).await
}

/// Phase one: the whole file under a temporary name next to `path`, synced and with its
/// metadata. On error or cancellation nothing is left.
pub async fn write_temp<R>(
    path: &Path,
    meta: WriteMeta,
    mut data: R,
    progress: &(dyn Fn(u64) + Send + Sync),
    cancel: &CancellationToken,
) -> Result<TempFile>
where
    R: AsyncRead + Unpin + Send,
{
    let (dir, name) = split(path)?;
    let temp = dir.join(temp_name(&name));
    let result = async {
        let mut file = tokio::fs::File::create(&temp)
            .await
            .map_err(|e| io(&e, &temp))?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut written = 0u64;
        loop {
            if cancel.is_cancelled() {
                return Err(EngineError::Cancelled);
            }
            let n = data
                .read(&mut buf)
                .await
                .map_err(|e| EngineError::from_io(&e, &path.display().to_string()))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).await.map_err(|e| io(&e, &temp))?;
            written += n as u64;
            progress(written);
        }
        file.flush().await.map_err(|e| io(&e, &temp))?;
        file.sync_all().await.map_err(|e| io(&e, &temp))?;
        let std_file = file.into_std().await;
        apply_meta(std_file, &temp, meta).await?;
        Ok(written)
    }
    .await;
    match result {
        Ok(written) => Ok(TempFile {
            temp,
            path: path.to_path_buf(),
            written,
        }),
        Err(e) => {
            let _ = tokio::fs::remove_file(&temp).await;
            Err(e)
        }
    }
}

/// Phase two: renames the temporary file over its final name (replacing it).
pub async fn commit_temp(temp: TempFile) -> Result<u64> {
    match tokio::fs::rename(&temp.temp, &temp.path).await {
        Ok(()) => Ok(temp.written),
        Err(e) => {
            let _ = tokio::fs::remove_file(&temp.temp).await;
            Err(io(&e, &temp.path))
        }
    }
}

/// Drops a temporary file that will not be committed.
pub async fn discard_temp(temp: TempFile) {
    let _ = tokio::fs::remove_file(&temp.temp).await;
}

#[cfg(unix)]
fn unix_mode(md: &std::fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(md.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn unix_mode(_md: &std::fs::Metadata) -> Option<u32> {
    None
}

/// Creates one folder (its parent exists). An existing name is `AlreadyExists`.
pub async fn create_dir(path: &Path) -> Result<()> {
    tokio::fs::create_dir(path).await.map_err(|e| io(&e, path))
}

/// Renames `from` to `to`. Without `overwrite` an existing target is `AlreadyExists`.
pub async fn rename(from: &Path, to: &Path, overwrite: bool) -> Result<()> {
    if !overwrite && tokio::fs::symlink_metadata(to).await.is_ok() {
        return Err(EngineError::AlreadyExists(to.display().to_string()));
    }
    tokio::fs::rename(from, to).await.map_err(|e| io(&e, from))
}

/// Removes a file, a symbolic link (never followed) or a folder (`recursive` for one with
/// entries), depth first. Checks the cancellation between entries.
pub async fn remove_tree(
    path: &Path,
    recursive: bool,
    progress: &(dyn Fn(crate::sftp_fs::RemoveTotals) + Send + Sync),
    cancel: &CancellationToken,
) -> Result<crate::sftp_fs::RemoveTotals> {
    let mut totals = crate::sftp_fs::RemoveTotals::default();
    let md = tokio::fs::symlink_metadata(path)
        .await
        .map_err(|e| io(&e, path))?;
    if !md.is_dir() {
        tokio::fs::remove_file(path)
            .await
            .map_err(|e| io(&e, path))?;
        totals.files = 1;
        totals.bytes = md.len();
        progress(totals);
        return Ok(totals);
    }
    let mut stack: Vec<(PathBuf, bool)> = vec![(path.to_path_buf(), false)];
    while let Some((dir, listed)) = stack.pop() {
        if cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        if listed {
            tokio::fs::remove_dir(&dir)
                .await
                .map_err(|e| io(&e, &dir))?;
            totals.dirs += 1;
            progress(totals);
            continue;
        }
        let mut read = tokio::fs::read_dir(&dir).await.map_err(|e| io(&e, &dir))?;
        let mut children = Vec::new();
        while let Some(entry) = read.next_entry().await.map_err(|e| io(&e, &dir))? {
            children.push(entry);
        }
        if !children.is_empty() && !recursive {
            return Err(EngineError::InvalidInput(format!(
                "{} is not empty",
                dir.display()
            )));
        }
        stack.push((dir.clone(), true));
        for entry in children {
            if cancel.is_cancelled() {
                return Err(EngineError::Cancelled);
            }
            let child = entry.path();
            let md = tokio::fs::symlink_metadata(&child)
                .await
                .map_err(|e| io(&e, &child))?;
            if md.is_dir() {
                stack.push((child, false));
            } else {
                tokio::fs::remove_file(&child)
                    .await
                    .map_err(|e| io(&e, &child))?;
                totals.files += 1;
                totals.bytes += md.len();
                progress(totals);
            }
        }
    }
    Ok(totals)
}

async fn apply_meta(file: std::fs::File, path: &Path, meta: WriteMeta) -> Result<()> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        if let Some(mtime) = meta.mtime.and_then(|m| u64::try_from(m).ok()) {
            let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(mtime);
            file.set_modified(at).map_err(|e| io(&e, &path))?;
        }
        #[cfg(unix)]
        if let Some(mode) = meta.mode {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(mode & 0o7777))
                .map_err(|e| io(&e, &path))?;
        }
        #[cfg(not(unix))]
        let _ = meta.mode;
        Ok(())
    })
    .await?
}

fn split(path: &Path) -> Result<(PathBuf, String)> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| EngineError::InvalidInput(format!("no file name in {}", path.display())))?;
    let dir = path
        .parent()
        .ok_or_else(|| EngineError::InvalidInput(format!("no folder in {}", path.display())))?;
    Ok((dir.to_path_buf(), name.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn writes_atomically_with_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a").join("b.txt");
        assert_eq!(stat(&target).await.unwrap(), None);
        check_writable(&dir.path().join("a")).await.unwrap();
        let seen = std::sync::Mutex::new(0);
        let n = write_atomic(
            &target,
            WriteMeta {
                mtime: Some(1_600_000_000),
                mode: Some(0o640),
            },
            &b"hello"[..],
            &|w| *seen.lock().unwrap() = w,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(n, 5);
        assert_eq!(*seen.lock().unwrap(), 5);
        assert_eq!(std::fs::read(&target).unwrap(), b"hello");
        let st = stat(&target).await.unwrap().unwrap();
        assert_eq!(st.mtime, Some(1_600_000_000));
        assert!(!st.is_dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o640);
        }
        // Overwrite.
        write_atomic(
            &target,
            WriteMeta::default(),
            &b"bye"[..],
            &|_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"bye");
        // Only the final file is left.
        let names: Vec<_> = std::fs::read_dir(dir.path().join("a"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec!["b.txt".to_owned()]);
    }

    #[tokio::test]
    async fn cancellation_and_errors_leave_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("c.txt");
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = write_atomic(&target, WriteMeta::default(), &b"x"[..], &|_| {}, &cancel)
            .await
            .unwrap_err();
        assert!(err.is_cancelled());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        // A failing source.
        struct Broken;
        impl AsyncRead for Broken {
            fn poll_read(
                self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
                _: &mut tokio::io::ReadBuf<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                std::task::Poll::Ready(Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "crc",
                )))
            }
        }
        assert!(
            write_atomic(
                &target,
                WriteMeta::default(),
                Broken,
                &|_| {},
                &CancellationToken::new()
            )
            .await
            .is_err()
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn temp_names_are_recognised() {
        let t = temp_name("informe.pdf");
        assert!(is_temp_name(&t), "{t}");
        assert_ne!(t, temp_name("informe.pdf"));
        assert!(!is_temp_name("informe.pdf"));
    }
}
