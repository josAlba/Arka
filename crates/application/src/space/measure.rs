//! `SpaceMeasurer`: what is measured on each subject and how (SDD §10.9).
//!
//! - **Servers**: the roots of their file tasks, the login folder (`~`) and the data folder of
//!   their databases when they live on the same host. Through `Local` (this computer), SFTP
//!   (`df` when the access may run commands, else `statvfs@openssh.com`) or FTP (`AVBL`).
//!   Without a file access every path is "no disponible" with the reason.
//! - **This computer**: the volume of the repository, and whether the copies of the next
//!   24 h fit (their last version × 1.2).
//!
//! It never takes the slot of a server: whoever calls it decides (the monitor and
//! `CheckSpaceNow` do; a restore already holds it).

use arka_domain::inventory::{Access, AccessKind, Server, ServerHealth, TunnelHost};
use arka_domain::ops::{
    PathObservation, SpacePath, SpaceReading, SpaceSubject, SpaceUnavailable, UpcomingCopy,
};
use arka_domain::shared::ByteSize;
use arka_domain::tasks::{BackupOptions, Source};
use arka_time::SignedDuration;
use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use super::SpaceContext;
use super::ports::{HOME, SpaceGauge, SpaceMethod};
use crate::error::AppError;
use crate::ports::{ConnectorError, ConnectorErrorKind, ResolvedAccess, TransferContext};
use crate::support::resolve_access;

/// Copies due within this window count for "the next copy does not fit".
pub const UPCOMING_WINDOW: SignedDuration = SignedDuration::from_hours(24);

/// The size of the next version of a plan: its last one (average of the kept ones) × 1.2.
fn next_version_bytes(stored: ByteSize, kept: u32, source: Option<u64>) -> ByteSize {
    let base = if kept > 0 {
        stored.bytes() / u64::from(kept)
    } else {
        source.unwrap_or(0)
    };
    ByteSize::new(base.saturating_mul(6) / 5)
}

/// How a server is measured: the access and the first method to try.
fn plan_for(server: &Server) -> Option<(AccessKind, SpaceMethod)> {
    if server.has_access(AccessKind::Local) {
        Some((AccessKind::Local, SpaceMethod::Local))
    } else if server.has_access(AccessKind::Sftp) {
        Some((AccessKind::Sftp, SpaceMethod::Df))
    } else if server.has_access(AccessKind::Ftp) {
        Some((AccessKind::Ftp, SpaceMethod::FtpAvbl))
    } else {
        None
    }
}

/// Why nothing can be measured on a server without a file access.
fn no_access_reason(server: &Server) -> SpaceUnavailable {
    if server
        .accesses()
        .iter()
        .any(|a| a.kind().supports_databases())
    {
        SpaceUnavailable::DatabaseOnly
    } else {
        SpaceUnavailable::NoFileAccess
    }
}

/// The database of `access` runs on the host reached by the file accesses.
fn same_host(server: &Server, access: &Access) -> bool {
    match access {
        Access::MySql { tunnel, .. } | Access::Postgres { tunnel, .. } => {
            tunnel.as_ref().is_none_or(|t| {
                let db = t.effective_db_host(server.host());
                let ssh_host = match t.via() {
                    TunnelHost::SameServer => server.host(),
                    TunnelHost::Bastion(h) => h,
                };
                // On the loopback of the SSH host (the server itself), or the server's host.
                (db.is_local() && ssh_host == server.host()) || db == *server.host()
            })
        }
        _ => false,
    }
}

fn failed(e: &impl std::fmt::Display) -> SpaceUnavailable {
    SpaceUnavailable::Failed(e.to_string())
}

/// `/var/www/new` → `/var/www`, `/var`, `/` (a restore may write into a folder that does not
/// exist yet). Windows paths (`C:\x`) keep their drive.
fn ancestors(path: &str) -> Vec<String> {
    let sep = if path.contains('\\') && !path.contains('/') {
        '\\'
    } else {
        '/'
    };
    let mut out = vec![path.to_owned()];
    let mut current = path.trim_end_matches(sep).to_owned();
    while let Some(i) = current.rfind(sep) {
        let parent = if i == 0 {
            sep.to_string()
        } else if sep == '\\' && i == 2 {
            format!("{}\\", &current[..2])
        } else {
            current[..i].to_owned()
        };
        if out.last() == Some(&parent) {
            break;
        }
        out.push(parent.clone());
        if parent == "/" || (sep == '\\' && parent.len() <= 3) {
            break;
        }
        current = parent;
    }
    out
}

/// See the module docs.
#[derive(Clone)]
pub struct SpaceMeasurer {
    ctx: SpaceContext,
}

impl SpaceMeasurer {
    #[must_use]
    pub const fn new(ctx: SpaceContext) -> Self {
        Self { ctx }
    }

    async fn connect(&self, server: &Server, kind: AccessKind) -> Result<ResolvedAccess, AppError> {
        let access = server
            .effective_access(kind)
            .ok_or(arka_domain::DomainError::AccessNotFound(kind.as_str()))?;
        Ok(resolve_access(
            &*self.ctx.secrets,
            server.id(),
            server.host(),
            &access,
            BackupOptions::default().connect_timeout(),
        )
        .await?)
    }

    /// `df` only where the access may run commands (its capability, probed for Git, SDD §6.14).
    async fn first_method(
        &self,
        server: &Server,
        access: AccessKind,
        method: SpaceMethod,
    ) -> SpaceMethod {
        if method != SpaceMethod::Df {
            return method;
        }
        match self.ctx.capabilities.get(server.id(), access).await {
            Ok(Some(c)) if c.can_exec => SpaceMethod::Df,
            _ => SpaceMethod::SftpStatvfs,
        }
    }

    /// Measures `path` with `method`, falling back from `df` to the SFTP extension.
    async fn measure_path(
        &self,
        conn: &ResolvedAccess,
        access: AccessKind,
        method: SpaceMethod,
        path: &SpacePath,
    ) -> Result<SpaceReading, SpaceUnavailable> {
        let ctx = TransferContext::detached(CancellationToken::new());
        let mut method = method;
        loop {
            let Some(probe) = self.ctx.probes.get(method, access) else {
                return Err(not_reported(method));
            };
            match probe.measure(conn, path, &ctx).await {
                Ok(reading) => return Ok(reading),
                Err(e) if e.kind == ConnectorErrorKind::Unsupported => {
                    if method == SpaceMethod::Df {
                        method = SpaceMethod::SftpStatvfs;
                        continue;
                    }
                    return Err(not_reported(method));
                }
                Err(e) => return Err(failed(&e)),
            }
        }
    }

    /// The data folders of the databases of `server` that live on its host.
    async fn data_dirs(&self, server: &Server) -> Vec<String> {
        let mut out = Vec::new();
        for access in server.accesses() {
            if !same_host(server, access) {
                continue;
            }
            let Some(probe) = self
                .ctx
                .data_dirs
                .iter()
                .find(|p| p.supports(access.kind()))
            else {
                continue;
            };
            let Ok(conn) = self.connect(server, access.kind()).await else {
                continue;
            };
            match probe.data_dir(&conn).await {
                Ok(Some(dir)) => out.push(dir),
                Ok(None) => {}
                Err(e) => {
                    tracing::debug!(server_id = %server.id(), error = %e, "data folder not read")
                }
            }
        }
        out
    }

    /// The paths that matter on a server, in order: task roots, `~`, data folders.
    async fn server_paths(&self, server: &Server) -> Result<Vec<SpacePath>, AppError> {
        let mut raw: Vec<String> = self
            .ctx
            .plans
            .list_by_server(server.id())
            .await?
            .iter()
            .filter_map(|p| match p.source() {
                Source::Files { root, .. } => Some(root.as_str().to_owned()),
                Source::Database { .. } => None,
            })
            .collect();
        raw.push(HOME.to_owned());
        raw.extend(self.data_dirs(server).await);
        let mut paths: Vec<SpacePath> = Vec::new();
        for p in raw {
            if let Ok(path) = SpacePath::new(&p)
                && !paths.contains(&path)
            {
                paths.push(path);
            }
        }
        Ok(paths)
    }

    /// Every path of a server (see the module docs).
    pub async fn observe_server(&self, server: &Server) -> Result<Vec<PathObservation>, AppError> {
        let home = SpacePath::new(HOME)?;
        let Some((access, method)) = plan_for(server) else {
            return Ok(vec![PathObservation::unavailable(
                home,
                no_access_reason(server),
            )]);
        };
        let paths = self.server_paths(server).await?;
        let conn = match self.connect(server, access).await {
            Ok(conn) => conn,
            Err(e) => {
                return Ok(paths
                    .into_iter()
                    .map(|p| PathObservation::unavailable(p, failed(&e)))
                    .collect());
            }
        };
        let method = self.first_method(server, access, method).await;
        let mut out = Vec::with_capacity(paths.len());
        for path in paths {
            let result = self.measure_path(&conn, access, method, &path).await;
            out.push(PathObservation {
                path,
                result,
                upcoming: Vec::new(),
            });
        }
        Ok(out)
    }

    /// The copies of the next 24 h that land on this computer.
    async fn upcoming_here(&self) -> Result<Vec<UpcomingCopy>, AppError> {
        self.upcoming_for(arka_domain::storage::THIS_MAC_DESTINATION)
            .await
    }

    /// The copies due in the next 24 h that go to `destination` (SDD §10.9, "la próxima
    /// copia no cabe").
    async fn upcoming_for(
        &self,
        destination: arka_domain::shared::DestinationId,
    ) -> Result<Vec<UpcomingCopy>, AppError> {
        let horizon = self.ctx.clock.now() + UPCOMING_WINDOW;
        let plans = self.ctx.plans.list().await?;
        let ids = |wanted: bool| -> std::collections::BTreeSet<_> {
            plans
                .iter()
                .filter(|p| p.targets().contains(destination) == wanted)
                .map(arka_domain::tasks::BackupPlan::id)
                .collect()
        };
        let (targeting, elsewhere) = (ids(true), ids(false));
        // *Este Mac* also counts plans it does not know (the read model may be ahead).
        let this_mac = destination == arka_domain::storage::THIS_MAC_DESTINATION;
        Ok(self
            .ctx
            .schematic
            .resources()
            .await?
            .into_iter()
            .filter(|r| {
                targeting.contains(&r.plan_id) || (this_mac && !elsewhere.contains(&r.plan_id))
            })
            .filter(|r| r.enabled && r.next_run_at.is_some_and(|at| at <= horizon))
            .map(|r| UpcomingCopy {
                plan: r.plan_id,
                plan_name: r.plan_name.clone(),
                bytes: next_version_bytes(r.stored_bytes, r.versions_kept, r.size_bytes),
            })
            .filter(|c| !c.bytes.is_zero())
            .collect())
    }

    /// The volume of the repository (*Este Mac*).
    pub async fn observe_this_mac(&self) -> Result<Vec<PathObservation>, AppError> {
        let status = match self.ctx.destination.status().await {
            Ok(s) => s,
            Err(e) => {
                return Ok(vec![PathObservation::unavailable(
                    SpacePath::new(HOME)?,
                    failed(&e),
                )]);
            }
        };
        let path = SpacePath::new(status.root.to_string_lossy())?;
        if !status.mounted {
            return Ok(vec![PathObservation::unavailable(
                path,
                SpaceUnavailable::Disconnected,
            )]);
        }
        let reading = SpaceReading::new(Some(status.total), status.free.min(status.total))?;
        let upcoming = self.upcoming_here().await?;
        let mut observation = PathObservation::measured(path, reading);
        // *Este Mac* may have a maximum space too (SDD §6.11.3).
        if let Some(storage) = &self.ctx.storage
            && let Ok(Some(mac)) = storage
                .destinations
                .get(arka_domain::storage::THIS_MAC_DESTINATION)
                .await
        {
            observation = with_quota(&*self.ctx.plans, storage, &mac, observation).await;
        }
        Ok(vec![observation.with_upcoming(upcoming)])
    }

    /// A destination (SDD §6.11): a volume is measured with `statvfs` where it is mounted
    /// (the `Local` probe), an SFTP or FTP server with its probe (`statvfs@openssh.com`,
    /// `AVBL`) at the root of the repository. Returns its name too.
    pub async fn observe_destination(
        &self,
        id: arka_domain::shared::DestinationId,
    ) -> Result<(String, Vec<PathObservation>), AppError> {
        use arka_domain::storage::DestinationLocation;
        let Some(storage) = &self.ctx.storage else {
            return Err(AppError::Unavailable("no destinations".into()));
        };
        let destination = storage
            .destinations
            .get(id)
            .await?
            .filter(|d| !d.is_removed())
            .ok_or_else(|| AppError::not_found("destination", id))?;
        let name = destination.name().as_str().to_owned();
        if destination.is_default() {
            return Ok((name, self.observe_this_mac().await?));
        }
        let upcoming = self.upcoming_for(id).await?;
        let observation = match destination.location() {
            DestinationLocation::Remote { host, access, root } => {
                let path = SpacePath::new(root.as_str())?;
                let conn = resolve_access(
                    &*self.ctx.secrets,
                    arka_domain::shared::ServerId::from_uuid(*id.as_uuid()),
                    host,
                    access,
                    BackupOptions::default().connect_timeout(),
                )
                .await;
                match conn {
                    Err(e) => PathObservation::unavailable(path, failed(&e)),
                    Ok(conn) => {
                        let method = if access.kind() == AccessKind::Ftp {
                            SpaceMethod::FtpAvbl
                        } else {
                            SpaceMethod::SftpStatvfs
                        };
                        match self.measure_path(&conn, access.kind(), method, &path).await {
                            Ok(reading) => PathObservation::measured(path, reading),
                            Err(reason) => PathObservation::unavailable(path, reason),
                        }
                    }
                }
            }
            // S3 has no free space (its maximum space limits it, SDD §6.11.3);
            // WebDAV reports its quota (RFC 4331) when the server keeps one.
            DestinationLocation::S3 { .. } | DestinationLocation::WebDav { .. } => {
                let is_s3 = matches!(destination.location(), DestinationLocation::S3 { .. });
                let status = match storage.stores.store(&destination).await {
                    Ok(store) => store.status().await,
                    Err(e) => Err(e),
                };
                let path = SpacePath::new(&name)?;
                match status {
                    Err(e) => PathObservation::unavailable(path, failed(&e)),
                    Ok(s) if !s.mounted => {
                        PathObservation::unavailable(path, SpaceUnavailable::Disconnected)
                    }
                    Ok(s) if !is_s3 && s.total.bytes() > 0 => PathObservation::measured(
                        path,
                        SpaceReading::new(Some(s.total), s.free.min(s.total))?,
                    ),
                    // Not reported: with a maximum space, that is the measure (`with_quota`
                    // tightens an unlimited reading); without one, the reason.
                    Ok(_) if destination.quota().is_some() => PathObservation::measured(
                        path,
                        SpaceReading::new(None, ByteSize::new(u64::MAX))?,
                    ),
                    Ok(_) => PathObservation::unavailable(
                        path,
                        if is_s3 {
                            SpaceUnavailable::ObjectStorage
                        } else {
                            SpaceUnavailable::WebDavNotReported
                        },
                    ),
                }
            }
            DestinationLocation::Volume { .. } | DestinationLocation::ThisMac => {
                let store = storage.stores.store(&destination).await;
                let status = match store {
                    Ok(store) => store.status().await,
                    Err(e) => Err(e),
                };
                match status {
                    Err(e) => PathObservation::unavailable(SpacePath::new(&name)?, failed(&e)),
                    Ok(s) => {
                        let path = SpacePath::new(s.root.to_string_lossy())?;
                        if !s.mounted {
                            PathObservation::unavailable(path, SpaceUnavailable::Disconnected)
                        } else {
                            let conn = ResolvedAccess::new(
                                arka_domain::shared::ServerId::from_uuid(*id.as_uuid()),
                                arka_domain::inventory::Host::localhost(),
                                Access::local(),
                                BackupOptions::default().connect_timeout(),
                                Vec::new(),
                            );
                            match self
                                .measure_path(&conn, AccessKind::Local, SpaceMethod::Local, &path)
                                .await
                            {
                                Ok(reading) => PathObservation::measured(path, reading),
                                // No local probe registered: the status of the store.
                                Err(_) => PathObservation::measured(
                                    path,
                                    SpaceReading::new(Some(s.total), s.free.min(s.total))?,
                                ),
                            }
                        }
                    }
                }
            }
        };
        let observation = with_quota(&*self.ctx.plans, storage, &destination, observation).await;
        Ok((name, vec![observation.with_upcoming(upcoming)]))
    }

    /// Whether the watch of `subject` lets Arka connect for it.
    async fn watched(&self, subject: SpaceSubject) -> bool {
        match self.ctx.watches.get(subject).await {
            Ok(Some(w)) => w.enabled(),
            Ok(None) => true,
            Err(_) => false,
        }
    }

    /// Measures `path` or its nearest existing parent through `access`.
    async fn free_through(
        &self,
        server: &Server,
        access: AccessKind,
        method: SpaceMethod,
        path: &str,
    ) -> Option<(SpacePath, SpaceReading)> {
        let conn = self.connect(server, access).await.ok()?;
        let method = self.first_method(server, access, method).await;
        for candidate in ancestors(path) {
            let Ok(p) = SpacePath::new(&candidate) else {
                continue;
            };
            match self.measure_path(&conn, access, method, &p).await {
                Ok(reading) => return Some((p, reading)),
                Err(SpaceUnavailable::Failed(_)) => {}
                Err(_) => return None,
            }
        }
        None
    }
}

const fn not_reported(method: SpaceMethod) -> SpaceUnavailable {
    match method {
        SpaceMethod::FtpAvbl => SpaceUnavailable::FtpNotReported,
        SpaceMethod::Df | SpaceMethod::SftpStatvfs => SpaceUnavailable::SftpNotReported,
        SpaceMethod::Local => SpaceUnavailable::NoFileAccess,
    }
}

#[async_trait]
impl SpaceGauge for SpaceMeasurer {
    async fn free_at(
        &self,
        server: Option<&Server>,
        path: &str,
    ) -> Option<(SpacePath, SpaceReading)> {
        match server {
            None => {
                let local = self.ctx.probes.get(SpaceMethod::Local, AccessKind::Local)?;
                let conn = ResolvedAccess::new(
                    arka_domain::shared::ServerId::new(),
                    arka_domain::inventory::Host::parse("localhost").ok()?,
                    Access::local(),
                    BackupOptions::default().connect_timeout(),
                    Vec::new(),
                );
                let ctx = TransferContext::detached(CancellationToken::new());
                for candidate in ancestors(path) {
                    let Ok(p) = SpacePath::new(&candidate) else {
                        continue;
                    };
                    if let Ok(reading) = local.measure(&conn, &p, &ctx).await {
                        return Some((p, reading));
                    }
                }
                None
            }
            Some(server) => {
                if server.health() == ServerHealth::Offline
                    || !self.watched(SpaceSubject::Server(server.id())).await
                {
                    return None;
                }
                let (access, method) = plan_for(server)?;
                self.free_through(server, access, method, path).await
            }
        }
    }

    async fn free_for_database(
        &self,
        server: &Server,
        access: AccessKind,
    ) -> Option<(SpacePath, SpaceReading)> {
        if server.health() == ServerHealth::Offline
            || !self.watched(SpaceSubject::Server(server.id())).await
        {
            return None;
        }
        let config = server.accesses().iter().find(|a| a.kind() == access)?;
        if !same_host(server, config) {
            return None;
        }
        let probe = self.ctx.data_dirs.iter().find(|p| p.supports(access))?;
        let conn = self.connect(server, access).await.ok()?;
        let dir = probe.data_dir(&conn).await.ok().flatten()?;
        let (file_access, method) = plan_for(server)?;
        self.free_through(server, file_access, method, &dir).await
    }
}

/// A connector error for a probe that the server does not answer.
#[must_use]
pub fn not_reported_error(what: &str) -> ConnectorError {
    ConnectorError::new(
        ConnectorErrorKind::Unsupported,
        format!("{what}: not reported"),
    )
}

/// The maximum space of a destination (SDD §6.11.3) is tighter than its disk: its level and
/// "la próxima copia no cabe" use what is left of it (with `FreeOldest`, what is left once
/// everything the safeguards allow is freed).
async fn with_quota(
    plans: &dyn crate::ports::PlanRepository,
    storage: &super::SpaceDestinations,
    destination: &arka_domain::storage::Destination,
    observation: PathObservation,
) -> PathObservation {
    use arka_domain::services::DestinationQuotaEvaluator;
    use arka_domain::storage::QuotaPolicy;
    let (Some(quota), Ok(reading)) = (destination.quota(), observation.result.as_ref()) else {
        return observation;
    };
    let Ok((versions, min_keep)) =
        crate::storage::support::quota_inputs_of(plans, &*storage.versions, destination.id()).await
    else {
        return observation;
    };
    let space =
        crate::storage::support::shared_space_of(&*storage.repositories, destination, &versions)
            .await;
    let used = match (quota.when_full(), &space) {
        (QuotaPolicy::StopAndWarn, Some(space)) => {
            DestinationQuotaEvaluator::usage_shared(&versions, destination.id(), space)
        }
        (QuotaPolicy::StopAndWarn, None) => {
            DestinationQuotaEvaluator::usage(&versions, destination.id())
        }
        (QuotaPolicy::FreeOldest, Some(space)) => {
            DestinationQuotaEvaluator::floor_shared(&versions, destination.id(), &min_keep, space)
        }
        (QuotaPolicy::FreeOldest, None) => {
            DestinationQuotaEvaluator::floor(&versions, destination.id(), &min_keep)
        }
    };
    let left = quota.left(used);
    if left >= reading.free() {
        return observation;
    }
    match arka_domain::ops::SpaceReading::new(Some(quota.max()), left) {
        Ok(tighter) => PathObservation {
            result: Ok(tighter),
            ..observation
        },
        Err(_) => observation,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ancestors_walk_up_to_the_root() {
        assert_eq!(
            ancestors("/var/www/new"),
            ["/var/www/new", "/var/www", "/var", "/"]
        );
        assert_eq!(ancestors("/"), ["/"]);
        assert_eq!(
            ancestors("C:\\data\\x"),
            ["C:\\data\\x", "C:\\data", "C:\\"]
        );
        assert_eq!(ancestors("~"), ["~"]);
    }

    #[test]
    fn the_next_version_is_the_last_one_and_a_fifth() {
        assert_eq!(
            next_version_bytes(ByteSize::new(1000), 2, None),
            ByteSize::new(600)
        );
        assert_eq!(
            next_version_bytes(ByteSize::ZERO, 0, Some(500)),
            ByteSize::new(600)
        );
        assert_eq!(next_version_bytes(ByteSize::ZERO, 0, None), ByteSize::ZERO);
    }
}
