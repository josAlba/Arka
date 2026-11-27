//! Ports of the space watch (SDD §10.9, §11.1 `SpaceProbe`).

use std::sync::Arc;

use arka_domain::inventory::{AccessKind, Server};
use arka_domain::ops::{
    LowSpacePolicy, Shortfall, SpaceLevel, SpacePath, SpaceReading, SpaceSubject, SpaceUnavailable,
    SpaceWatch,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::error::AppError;
use crate::ports::{ConnectorError, RepoError, ResolvedAccess, TransferContext};

/// How a [`SpaceProbe`] measures (one per family; never a command line built by a caller).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpaceMethod {
    /// `df -Pk -- <path>` through exec (SSH with `can_exec`).
    Df,
    /// The `statvfs@openssh.com` extension of the SFTP session.
    SftpStatvfs,
    /// `AVBL <path>` when the FTP server announces it in `FEAT` (free bytes only).
    FtpAvbl,
    /// `statvfs` of this computer.
    Local,
}

impl SpaceMethod {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Df => "df",
            Self::SftpStatvfs => "sftpStatvfs",
            Self::FtpAvbl => "ftpAvbl",
            Self::Local => "local",
        }
    }
}

/// The login folder of an access: measured as `~` (each probe knows what that is).
pub const HOME: &str = "~";

/// Measures the file system of a path. `Unsupported` means the server does not report it
/// (no extension, no `AVBL`, `exec` refused): the caller tries the next method or shows the
/// reason.
#[async_trait]
pub trait SpaceProbe: Send + Sync {
    fn method(&self) -> SpaceMethod;
    fn supports(&self, access: AccessKind) -> bool;
    async fn measure(
        &self,
        conn: &ResolvedAccess,
        path: &SpacePath,
        ctx: &TransferContext,
    ) -> Result<SpaceReading, ConnectorError>;
}

/// The probes by method (OCP: a destination family registers its own in wave 2B).
#[derive(Clone, Default)]
pub struct SpaceProbes {
    probes: Vec<Arc<dyn SpaceProbe>>,
}

impl SpaceProbes {
    #[must_use]
    pub fn new(probes: Vec<Arc<dyn SpaceProbe>>) -> Self {
        Self { probes }
    }

    #[must_use]
    pub fn get(&self, method: SpaceMethod, access: AccessKind) -> Option<Arc<dyn SpaceProbe>> {
        self.probes
            .iter()
            .find(|p| p.method() == method && p.supports(access))
            .cloned()
    }
}

/// Where a database keeps its files (`SELECT @@datadir`, `SHOW data_directory`). `None`
/// when the user may not read it.
#[async_trait]
pub trait DataDirProbe: Send + Sync {
    fn supports(&self, access: AccessKind) -> bool;
    async fn data_dir(&self, conn: &ResolvedAccess) -> Result<Option<String>, ConnectorError>;
}

/// `SpaceWatch` (`space_watch`): the aggregate and its events in one transaction.
#[async_trait]
pub trait SpaceWatchRepository: Send + Sync {
    async fn get(&self, subject: SpaceSubject) -> Result<Option<SpaceWatch>, RepoError>;
    async fn list(&self) -> Result<Vec<SpaceWatch>, RepoError>;
    async fn save(&self, watch: &mut SpaceWatch) -> Result<(), RepoError>;
}

/// The last measure of a path (`rm_space`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpacePathRow {
    pub subject: SpaceSubject,
    pub path: SpacePath,
    pub level: SpaceLevel,
    pub reading: Option<SpaceReading>,
    pub shortfall: Option<Shortfall>,
    pub unavailable: Option<SpaceUnavailable>,
    pub measured_at: Option<DateTime<Utc>>,
    pub observed_at: DateTime<Utc>,
}

/// `rm_space`.
#[async_trait]
pub trait SpaceReader: Send + Sync {
    /// Every measured path, or those of one subject.
    async fn paths(&self, subject: Option<SpaceSubject>) -> Result<Vec<SpacePathRow>, RepoError>;
}

/// Measures where a restore writes (SDD §10.9: the wizard warns and `Preparing` fails if it
/// does not fit). `None`: it cannot be measured (no probe, watch off, server offline). Never
/// takes the slot of the server: a restore already holds it.
#[async_trait]
pub trait SpaceGauge: Send + Sync {
    /// The file system of `path` on `server` (through its file accesses), or of a folder of
    /// this computer (`server = None`).
    async fn free_at(
        &self,
        server: Option<&Server>,
        path: &str,
    ) -> Option<(SpacePath, SpaceReading)>;
    /// The data folder of a database of `server` (`access`: its database access).
    async fn free_for_database(
        &self,
        server: &Server,
        access: AccessKind,
    ) -> Option<(SpacePath, SpaceReading)>;
}

/// Starts the measures of a subject (`CheckSpaceNow` through the bus): the monitor of the
/// infrastructure and the composition root call it.
#[async_trait]
pub trait SpaceChecker: Send + Sync {
    async fn check(&self, subject: SpaceSubject) -> Result<(), AppError>;
}

/// The global thresholds (`Settings.space`) with the override of a watch.
#[must_use]
pub fn effective(watch: Option<&SpaceWatch>, global: &LowSpacePolicy) -> LowSpacePolicy {
    watch.map_or(*global, |w| w.effective_policy(global))
}
