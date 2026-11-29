//! A SQLite database of a server, through its SFTP access (SDD §11.2):
//!
//! - **With `sqlite3` on the server** (and a login that can run commands): an empty
//!   temporary file is created with permissions `0600` (next to the database, or in `/tmp`
//!   if its folder is not writable), `sqlite3 <db> ".timeout 30000" ".backup '<tmp>'"` fills
//!   it with the online backup API (a consistent copy even while the application writes),
//!   it is downloaded and removed — always, also on failure or cancellation.
//! - **Otherwise**: the file and its journal (`-wal`, `-journal`) are downloaded as they
//!   are. If the database was being written meanwhile the copy may be inconsistent, so the
//!   result says so ([`RemoteMethod::Download`]) and the caller warns.
//!
//! The program and its arguments are separate words ([`crate::ssh_exec`]): the path of the
//! database is quoted, and the temporary path is chosen here (no user text inside the
//! `.backup` command).

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::AsyncWriteExt;

use crate::common::{CancellationToken, EngineError, Result};
use crate::local_write::{WriteMeta, temp_name};
use crate::sftp::SftpClient;
use crate::ssh_exec::{EXEC_REFUSED, ExecLimits, ExecRequest, SshExec};

/// How the copy of a remote database was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteMethod {
    /// `sqlite3 … .backup` on the server: consistent.
    Backup,
    /// The file (and its journal) downloaded as it was: maybe inconsistent.
    Download,
}

/// The files of a remote copy in the work folder: the database first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCopy {
    pub method: RemoteMethod,
    pub database: PathBuf,
    /// Journals downloaded next to it (`Download` only).
    pub journals: Vec<PathBuf>,
    /// Bytes downloaded.
    pub bytes: u64,
    /// Why `sqlite3` was not used (`Download` only).
    pub reason: Option<String>,
}

/// How long `sqlite3 .backup` may take.
pub const BACKUP_TIMEOUT: Duration = Duration::from_secs(6 * 3600);

fn parent(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some(("", _)) | None => "/",
        Some((dir, _)) => dir,
    }
}

/// Downloads `remote` to `local` (created), reporting the bytes of this file.
pub async fn download(
    client: &SftpClient,
    remote: &str,
    local: &Path,
    progress: &(dyn Fn(u64) + Send + Sync),
    cancel: &CancellationToken,
) -> Result<u64> {
    use tokio::io::AsyncReadExt;
    let mut reader = client.open(remote).await?;
    let mut file = tokio::fs::File::create(local)
        .await
        .map_err(|e| EngineError::from_io(&e, &local.display().to_string()))?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        if cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        let n = reader
            .read(&mut buf)
            .await
            .map_err(|e| EngineError::from_io(&e, remote))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .await
            .map_err(|e| EngineError::from_io(&e, &local.display().to_string()))?;
        total += n as u64;
        progress(total);
    }
    file.flush()
        .await
        .map_err(|e| EngineError::from_io(&e, &local.display().to_string()))?;
    Ok(total)
}

/// Creates an empty file only the login can read, next to `db` or in `/tmp`.
async fn private_temp(client: &SftpClient, db: &str, cancel: &CancellationToken) -> Result<String> {
    // No text of the user inside the `.backup` command: a fixed name, and a folder without
    // quotes (else `/tmp`).
    let name = temp_name("sqlite-backup");
    let meta = WriteMeta {
        mtime: None,
        mode: Some(0o600),
    };
    let mut last = None;
    let near = parent(db);
    let dirs: &[&str] = if near.contains(['\'', '\\']) {
        &["/tmp"]
    } else {
        &[near, "/tmp"]
    };
    for dir in dirs.iter().copied() {
        let path = if dir == "/" {
            format!("/{name}")
        } else {
            format!("{dir}/{name}")
        };
        match client
            .write_atomic(&path, meta, tokio::io::empty(), &|_| {}, cancel)
            .await
        {
            Ok(_) => return Ok(path),
            Err(EngineError::Cancelled) => return Err(EngineError::Cancelled),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| EngineError::Internal("no temporary folder".into())))
}

/// Why `sqlite3` could not make the copy, when the fallback applies (`None`: a real error).
fn fallback_reason(error: &EngineError) -> Option<String> {
    match error {
        EngineError::PermissionDenied(m) if m == EXEC_REFUSED => {
            Some("el servidor no permite ejecutar comandos".to_owned())
        }
        _ => None,
    }
}

/// `sqlite3 <db> .backup <tmp>` (see the module docs). `Ok(None)`: `sqlite3` is not there.
async fn sqlite3_backup(
    exec: &SshExec,
    db: &str,
    tmp: &str,
    cancel: &CancellationToken,
) -> Result<Option<String>> {
    let request = ExecRequest::new(
        "sqlite3",
        [
            "-batch".to_owned(),
            "-bail".to_owned(),
            db.to_owned(),
            ".timeout 30000".to_owned(),
            format!(".backup '{tmp}'"),
        ],
    );
    let limits = ExecLimits {
        timeout: BACKUP_TIMEOUT,
        max_output: 64 * 1024,
    };
    let out = exec.run(&request, &limits, cancel).await?;
    if out.success() {
        return Ok(None);
    }
    let stderr = out.stderr_text();
    // 127: the shell did not find the program.
    if out.status == Some(127) || stderr.contains("not found") && stderr.contains("sqlite3") {
        return Ok(Some("sqlite3 no está instalado en el servidor".to_owned()));
    }
    let lower = stderr.to_ascii_lowercase();
    Err(if lower.contains("locked") || lower.contains("busy") {
        EngineError::Lock(format!("sqlite3: {stderr}"))
    } else if lower.contains("not a database") {
        EngineError::InvalidInput(format!("sqlite3: {stderr}"))
    } else if lower.contains("unable to open") || lower.contains("permission") {
        EngineError::PermissionDenied(format!("sqlite3: {stderr}"))
    } else {
        EngineError::Protocol(format!("sqlite3 terminó con {:?}: {stderr}", out.status))
    })
}

/// Copies the remote database `db` into `work` (see the module docs).
pub async fn fetch(
    client: &SftpClient,
    exec: Option<&SshExec>,
    db: &str,
    work: &Path,
    progress: &(dyn Fn(u64) + Send + Sync),
    cancel: &CancellationToken,
) -> Result<RemoteCopy> {
    match client.stat(db).await? {
        Some(stat) if !stat.is_dir => {}
        Some(_) => return Err(EngineError::InvalidInput(format!("{db} is a folder"))),
        None => return Err(EngineError::NotFound(db.to_owned())),
    }
    let database = work.join("remote.sqlite");
    let mut reason = exec
        .is_none()
        .then(|| "el servidor no permite ejecutar comandos".to_owned());
    if let Some(exec) = exec {
        let tmp = private_temp(client, db, cancel).await?;
        let result = async {
            match sqlite3_backup(exec, db, &tmp, cancel).await {
                Ok(None) => download(client, &tmp, &database, progress, cancel)
                    .await
                    .map(Some),
                Ok(Some(why)) => {
                    reason = Some(why);
                    Ok(None)
                }
                Err(e) => match fallback_reason(&e) {
                    Some(why) => {
                        reason = Some(why);
                        Ok(None)
                    }
                    None => Err(e),
                },
            }
        }
        .await;
        // Always: the temporary copy never stays on the server.
        if let Err(e) = client.remove_file(&tmp).await {
            tracing::warn!(path = %tmp, error = %e, "temporary SQLite copy not removed");
        }
        if let Some(bytes) = result? {
            return Ok(RemoteCopy {
                method: RemoteMethod::Backup,
                database,
                journals: Vec::new(),
                bytes,
                reason: None,
            });
        }
    }
    // The file as it is, with its journal (the -shm is an index SQLite rebuilds).
    let mut bytes = download(client, db, &database, progress, cancel).await?;
    let mut journals = Vec::new();
    for suffix in ["-wal", "-journal"] {
        let remote = format!("{db}{suffix}");
        if matches!(client.stat(&remote).await?, Some(s) if !s.is_dir) {
            let local = work.join(format!("remote.sqlite{suffix}"));
            let base = bytes;
            bytes += download(client, &remote, &local, &|n| progress(base + n), cancel).await?;
            journals.push(local);
        }
    }
    Ok(RemoteCopy {
        method: RemoteMethod::Download,
        database,
        journals,
        bytes,
        reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_the_remote_paths() {
        assert_eq!(parent("/srv/app/data.db"), "/srv/app");
        assert_eq!(parent("/data.db"), "/");
    }
}
