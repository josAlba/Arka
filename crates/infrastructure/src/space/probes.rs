//! The `SpaceProbe`s of every family (SDD §10.9) and the data folder of the databases. None
//! of them builds a command line: `df` runs through `RemoteCommand` with fixed arguments.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use arka_application::ports::{
    ConnectorError, ConnectorErrorKind, ResolvedAccess, TransferContext,
};
use arka_application::source_control::ports::{ExecLimits, RemoteCommands};
use arka_application::space::ports::{DataDirProbe, SpaceMethod, SpaceProbe, SpaceProbes};
use arka_domain::inventory::AccessKind;
use arka_domain::ops::{SpacePath, SpaceReading};
use arka_domain::shared::ByteSize;
use arka_engines::{mysql_dump, postgres};
use async_trait::async_trait;

use crate::connectors::{FtpConnector, HostKeyPolicy, SftpConnector, map_engine_error};

fn unsupported(message: impl Into<String>) -> ConnectorError {
    ConnectorError::new(ConnectorErrorKind::Unsupported, message)
}

fn reading(total: Option<u64>, free: u64) -> Result<SpaceReading, ConnectorError> {
    let free = total.map_or(free, |t| free.min(t));
    SpaceReading::new(total.map(ByteSize::new), ByteSize::new(free))
        .map_err(|e| ConnectorError::new(ConnectorErrorKind::Protocol, e.to_string()))
}

/// `(total, available)` bytes of the output of `df -Pk` (POSIX: 1024-byte blocks). The
/// capacity column (`93%`) anchors the numbers, so a file system name with spaces is fine.
#[must_use]
pub fn parse_df(output: &str) -> Option<(u64, u64)> {
    let line = output.lines().rev().find(|l| l.contains('%'))?;
    let words: Vec<&str> = line.split_whitespace().collect();
    let capacity = words.iter().position(|w| {
        w.len() > 1 && w.ends_with('%') && w[..w.len() - 1].bytes().all(|b| b.is_ascii_digit())
    })?;
    if capacity < 3 {
        return None;
    }
    let total: u64 = words.get(capacity - 3)?.parse().ok()?;
    let available: u64 = words.get(capacity - 1)?.parse().ok()?;
    Some((total.saturating_mul(1024), available.saturating_mul(1024)))
}

/// `df -Pk -- <path>` through exec (SSH with `can_exec`). A server without `df` (Windows) or
/// that refuses exec answers `Unsupported`: the caller falls back to the SFTP extension.
pub struct DfSpaceProbe {
    commands: RemoteCommands,
}

impl DfSpaceProbe {
    #[must_use]
    pub const fn new(commands: RemoteCommands) -> Self {
        Self { commands }
    }
}

#[async_trait]
impl SpaceProbe for DfSpaceProbe {
    fn method(&self) -> SpaceMethod {
        SpaceMethod::Df
    }

    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Sftp && self.commands.for_access(access).is_some()
    }

    async fn measure(
        &self,
        conn: &ResolvedAccess,
        path: &SpacePath,
        ctx: &TransferContext,
    ) -> Result<SpaceReading, ConnectorError> {
        let exec = self
            .commands
            .for_access(conn.kind())
            .ok_or_else(|| unsupported("this access cannot run commands"))?;
        // `~`: the login folder (the working folder of the exec).
        let target = if path.as_str() == "~" {
            "."
        } else {
            path.as_str()
        };
        let limits = ExecLimits {
            timeout: Duration::from_secs(15),
            max_output: 64 * 1024,
        };
        let args = ["-Pk".to_owned(), "--".to_owned(), target.to_owned()];
        let out = exec.run(conn, None, "df", &args, &limits, ctx).await?;
        if !out.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            let lower = stderr.to_lowercase();
            // Only a problem of the path is an answer; anything else (no `df`, an
            // `internal-sftp` login that swallows the command, Windows) means `df` cannot
            // tell: the caller falls back to the SFTP extension.
            return Err(if lower.contains("no such file") {
                ConnectorError::new(ConnectorErrorKind::NotFound, format!("{path}: {stderr}"))
            } else if lower.contains("permission denied") {
                ConnectorError::new(
                    ConnectorErrorKind::PermissionDenied,
                    format!("{path}: {stderr}"),
                )
            } else {
                unsupported(format!("df {path}: {stderr} ({:?})", out.status))
            });
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        let (total, free) = parse_df(&stdout)
            .ok_or_else(|| unsupported(format!("df: unexpected output {stdout:?}")))?;
        reading(Some(total), free)
    }
}

/// The `statvfs@openssh.com` extension of the SFTP session.
pub struct SftpStatvfsProbe {
    connector: Arc<SftpConnector>,
}

impl SftpStatvfsProbe {
    #[must_use]
    pub const fn new(connector: Arc<SftpConnector>) -> Self {
        Self { connector }
    }
}

#[async_trait]
impl SpaceProbe for SftpStatvfsProbe {
    fn method(&self) -> SpaceMethod {
        SpaceMethod::SftpStatvfs
    }

    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Sftp
    }

    async fn measure(
        &self,
        conn: &ResolvedAccess,
        path: &SpacePath,
        _ctx: &TransferContext,
    ) -> Result<SpaceReading, ConnectorError> {
        let client = self.connector.client(conn).await?;
        match client
            .statvfs(path.as_str())
            .await
            .map_err(map_engine_error)?
        {
            Some((total, free)) => reading(Some(total), free),
            None => Err(unsupported(
                "the SFTP server does not report its free space (statvfs@openssh.com)",
            )),
        }
    }
}

/// `AVBL` of FTP (free bytes only: the size of the volume is unknown).
pub struct FtpAvblProbe {
    connector: Arc<FtpConnector>,
}

impl FtpAvblProbe {
    #[must_use]
    pub const fn new(connector: Arc<FtpConnector>) -> Self {
        Self { connector }
    }
}

#[async_trait]
impl SpaceProbe for FtpAvblProbe {
    fn method(&self) -> SpaceMethod {
        SpaceMethod::FtpAvbl
    }

    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Ftp
    }

    async fn measure(
        &self,
        conn: &ResolvedAccess,
        path: &SpacePath,
        _ctx: &TransferContext,
    ) -> Result<SpaceReading, ConnectorError> {
        let free = self.connector.avbl(conn, path.as_str()).await?;
        reading(None, free)
    }
}

/// `statvfs` of this computer (`GetDiskFreeSpaceExW` on Windows).
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalSpaceProbe;

#[async_trait]
impl SpaceProbe for LocalSpaceProbe {
    fn method(&self) -> SpaceMethod {
        SpaceMethod::Local
    }

    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Local
    }

    async fn measure(
        &self,
        _conn: &ResolvedAccess,
        path: &SpacePath,
        _ctx: &TransferContext,
    ) -> Result<SpaceReading, ConnectorError> {
        let target: PathBuf = if path.as_str() == "~" {
            dirs::home_dir().ok_or_else(|| {
                ConnectorError::new(ConnectorErrorKind::NotFound, "no home folder")
            })?
        } else {
            // `/C:/Users/ana` → `C:\Users\ana` on Windows (the path as Arka stores it).
            crate::connectors::native_path(path.as_str())
        };
        let shown = path.to_string();
        let (total, free) = tokio::task::spawn_blocking(move || {
            if !target.exists() {
                return Err(ConnectorError::new(
                    ConnectorErrorKind::NotFound,
                    format!("{shown}: no such folder"),
                ));
            }
            let stats =
                fs4::statvfs(&target).map_err(|e| crate::connectors::map_io_error(&e, &shown))?;
            Ok((stats.total_space(), stats.available_space()))
        })
        .await
        .map_err(|e| ConnectorError::new(ConnectorErrorKind::Internal, e.to_string()))??;
        reading(Some(total), free)
    }
}

/// `SELECT @@datadir` (MySQL/MariaDB) and `SHOW data_directory` (PostgreSQL), through the
/// tunnel of the access if it has one.
#[derive(Debug, Clone, Copy, Default)]
pub struct DbDataDirProbe;

#[async_trait]
impl DataDirProbe for DbDataDirProbe {
    fn supports(&self, access: AccessKind) -> bool {
        matches!(access, AccessKind::MySql | AccessKind::Postgres)
    }

    async fn data_dir(&self, conn: &ResolvedAccess) -> Result<Option<String>, ConnectorError> {
        match conn.kind() {
            AccessKind::MySql => {
                let (info, _endpoint) =
                    crate::connectors::mysql_session(conn, HostKeyPolicy::RequireTrusted).await?;
                mysql_dump::data_dir(&info).await.map_err(map_engine_error)
            }
            AccessKind::Postgres => {
                let (info, _endpoint) =
                    crate::connectors::postgres_session(conn, HostKeyPolicy::RequireTrusted)
                        .await?;
                postgres::data_directory(&info)
                    .await
                    .map_err(map_engine_error)
            }
            other => Err(unsupported(format!("{other} has no data folder"))),
        }
    }
}

/// Every probe: `df` (through `commands`), the SFTP extension, FTP `AVBL` and this computer.
#[must_use]
pub fn default_probes(commands: RemoteCommands) -> SpaceProbes {
    SpaceProbes::new(vec![
        Arc::new(DfSpaceProbe::new(commands)),
        Arc::new(SftpStatvfsProbe::new(Arc::new(SftpConnector::new()))),
        Arc::new(FtpAvblProbe::new(Arc::new(FtpConnector::new()))),
        Arc::new(LocalSpaceProbe),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn df_output_is_parsed() {
        let out = "Filesystem     1024-blocks     Used Available Capacity Mounted on\n\
                   /dev/sda1         81120924 71234560   5730312      93% /\n";
        assert_eq!(parse_df(out), Some((81_120_924 * 1024, 5_730_312 * 1024)));
        let spaced = "Filesystem 1024-blocks Used Available Capacity Mounted on\n\
                      map auto_home 0 0 0 100% /System/Volumes/Data/home\n";
        assert_eq!(parse_df(spaced), Some((0, 0)));
        assert_eq!(parse_df("garbage"), None);
        assert_eq!(parse_df(""), None);
    }
}
