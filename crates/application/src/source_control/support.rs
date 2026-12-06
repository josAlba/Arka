//! Helpers shared by the Git handlers.

use arka_time::Timestamp;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_domain::DomainError;
use arka_domain::inventory::{AccessKind, Server};
use arka_domain::shared::{GitRepoId, ServerId};
use arka_domain::source_control::{GitMode, GitRepository};
use arka_domain::tasks::{BackupOptions, BackupPlan, RemotePath, Source};
use tokio_util::sync::CancellationToken;

use super::SourceControlContext;
use super::dto::ExecCapabilityDto;
use super::ports::{ExecCapability, ExecLimits, GitRepositoryRepository, RemoteCommands};
use crate::dto::timestamp;
use crate::error::AppError;
use crate::ports::{
    ConnectorErrorKind, PlanRepository, ResolvedAccess, SecretStore, TransferContext,
};
use crate::support::{load_server, resolve_access};

/// The accesses that reach a working tree, by preference: SFTP (it can run `git`), this
/// computer, then FTP (read-only).
pub(crate) const GIT_ACCESSES: [AccessKind; 3] =
    [AccessKind::Sftp, AccessKind::Local, AccessKind::Ftp];

/// The access a server would use for its repositories.
pub(crate) fn preferred_access(server: &Server) -> Option<AccessKind> {
    GIT_ACCESSES.into_iter().find(|k| server.has_access(*k))
}

pub(crate) async fn load_repo(
    repos: &dyn GitRepositoryRepository,
    id: GitRepoId,
) -> Result<GitRepository, AppError> {
    repos
        .get(id)
        .await?
        .ok_or_else(|| AppError::not_found("git_repository", id))
}

/// The access of a server with its secrets.
pub(crate) async fn connect(
    secrets: &dyn SecretStore,
    server: &Server,
    access: AccessKind,
) -> Result<ResolvedAccess, AppError> {
    let config = server
        .effective_access(access)
        .ok_or(DomainError::AccessNotFound(access.as_str()))?;
    Ok(resolve_access(
        secrets,
        server.id(),
        server.host(),
        &config,
        BackupOptions::default().connect_timeout(),
    )
    .await?)
}

/// A context for a live read or an operation (no cancellation from the UI).
pub(crate) fn detached() -> TransferContext {
    TransferContext::detached(CancellationToken::new())
}

/// `git --version` through exec. Only an access that refuses to run commands at all (an
/// `internal-sftp` login, FTP) is `can_exec: false`; network or credential errors propagate
/// (the capability stays unknown).
pub(crate) async fn probe_capability(
    commands: &RemoteCommands,
    conn: &ResolvedAccess,
    now: Timestamp,
) -> Result<ExecCapability, AppError> {
    let access = conn.kind();
    let unable = |checked_at| ExecCapability {
        server: conn.server_id,
        access,
        can_exec: false,
        git_version: None,
        checked_at,
    };
    let Some(exec) = commands.for_access(access) else {
        return Ok(unable(now));
    };
    let limits = ExecLimits {
        timeout: Duration::from_secs(15),
        max_output: 4096,
    };
    match exec
        .run(
            conn,
            None,
            "git",
            &["--version".to_owned()],
            &limits,
            &detached(),
        )
        .await
    {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout);
            let version = text
                .trim()
                .strip_prefix("git version ")
                .and_then(|v| v.split_whitespace().next())
                .filter(|v| v.starts_with(|c: char| c.is_ascii_digit()))
                .map(str::to_owned);
            Ok(ExecCapability {
                server: conn.server_id,
                access,
                can_exec: true,
                git_version: if out.success() { version } else { None },
                checked_at: now,
            })
        }
        Err(e) if matches!(e.kind, ConnectorErrorKind::Unsupported) => Ok(unable(now)),
        // `git` itself is missing: commands run, there is just no git.
        Err(e) if e.kind == ConnectorErrorKind::NotFound => Ok(ExecCapability {
            can_exec: true,
            ..unable(now)
        }),
        Err(e) => Err(e.into()),
    }
}

/// The capability of an access: the stored one, or a probe (stored).
pub(crate) async fn capability(
    ctx: &SourceControlContext,
    conn: &ResolvedAccess,
    refresh: bool,
) -> Result<ExecCapability, AppError> {
    let access = conn.kind();
    if access == AccessKind::Ftp {
        return Ok(ExecCapability {
            server: conn.server_id,
            access,
            can_exec: false,
            git_version: None,
            checked_at: ctx.clock.now(),
        });
    }
    if !refresh && let Some(known) = ctx.capabilities.get(conn.server_id, access).await? {
        return Ok(known);
    }
    let probed = probe_capability(&ctx.commands, conn, ctx.clock.now()).await?;
    ctx.capabilities.put(&probed).await?;
    Ok(probed)
}

/// The mode an access gives (FTP: always read-only).
pub(crate) fn mode_of(
    access: AccessKind,
    capability: &ExecCapability,
) -> Result<GitMode, AppError> {
    GitMode::for_access(access, capability.runs_git()).ok_or_else(|| {
        DomainError::IncompatibleAccess {
            source_kind: "git",
            access: access.as_str(),
        }
        .into()
    })
}

/// The live (enabled) file task whose root contains `path`, the deepest one.
pub(crate) async fn covering_plan(
    plans: &dyn PlanRepository,
    server: ServerId,
    path: &RemotePath,
) -> Result<Option<BackupPlan>, AppError> {
    let mut best: Option<(usize, BackupPlan)> = None;
    for plan in plans.list_by_server(server).await? {
        if !plan.is_enabled() || plan.is_deleted() {
            continue;
        }
        if let Source::Files { root, .. } = plan.source()
            && arka_domain::source_control::is_within(path, root)
        {
            let depth = root.as_str().len();
            if best.as_ref().is_none_or(|(d, _)| depth > *d) {
                best = Some((depth, plan));
            }
        }
    }
    Ok(best.map(|(_, p)| p))
}

/// The roots of the file tasks of a server.
pub(crate) async fn task_roots(
    plans: &dyn PlanRepository,
    server: ServerId,
) -> Result<Vec<RemotePath>, AppError> {
    Ok(plans
        .list_by_server(server)
        .await?
        .iter()
        .filter(|p| !p.is_deleted())
        .filter_map(|p| match p.source() {
            Source::Files { root, .. } => Some(root.clone()),
            Source::Database { .. } => None,
        })
        .collect())
}

pub(crate) async fn load(ctx: &SourceControlContext, server: ServerId) -> Result<Server, AppError> {
    load_server(&*ctx.servers, server).await
}

pub(crate) fn capability_dto(c: &ExecCapability) -> ExecCapabilityDto {
    ExecCapabilityDto {
        server_id: c.server.to_string(),
        access: c.access.into(),
        can_exec: c.can_exec,
        git_version: c.git_version.clone(),
        checked_at: timestamp(c.checked_at),
    }
}

/// One operation at a time per repository (`git_busy` otherwise).
#[derive(Debug, Default)]
pub struct RepoLocks(Mutex<HashSet<GitRepoId>>);

/// Held while an operation runs.
#[derive(Debug)]
pub struct RepoGuard {
    locks: Arc<RepoLocks>,
    id: GitRepoId,
}

impl RepoLocks {
    /// Takes the repository, or `None` when another operation holds it.
    pub fn try_lock(self: &Arc<Self>, id: GitRepoId) -> Option<RepoGuard> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        held.insert(id).then(|| RepoGuard {
            locks: self.clone(),
            id,
        })
    }

    #[must_use]
    pub fn is_locked(&self, id: GitRepoId) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&id)
    }
}

impl Drop for RepoGuard {
    fn drop(&mut self) {
        self.locks
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
    }
}
