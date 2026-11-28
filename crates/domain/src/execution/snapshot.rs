//! Immutable copy of what a run needs from its plan and server.

use crate::inventory::{Access, Host, Server, ServerName};
use crate::shared::{DomainError, PlanId, ServerId};
use crate::tasks::{
    BackupOptions, BackupPlan, PlanName, PlanTargets, RepoSubdir, RetentionPolicy, Source,
    check_source_on_server,
};

/// Taken when a run is queued: editing the plan or the server afterwards does not affect
/// the run (SDD §6.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanSnapshot {
    plan_id: PlanId,
    plan_name: PlanName,
    server_id: ServerId,
    server_name: ServerName,
    host: Host,
    access: Access,
    source: Source,
    options: BackupOptions,
    retention: RetentionPolicy,
    repo_subdir: RepoSubdir,
    /// Where the version is delivered (SDD §6.3).
    targets: PlanTargets,
}

/// Raw state of a [`PlanSnapshot`], used only by repositories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanSnapshotParts {
    pub plan_id: PlanId,
    pub plan_name: PlanName,
    pub server_id: ServerId,
    pub server_name: ServerName,
    pub host: Host,
    pub access: Access,
    pub source: Source,
    pub options: BackupOptions,
    pub retention: RetentionPolicy,
    pub repo_subdir: RepoSubdir,
    pub targets: PlanTargets,
}

impl PlanSnapshot {
    /// Captures the plan and the access its source uses. Fails if the plan belongs to another
    /// server, was deleted, or the access no longer exists.
    pub fn capture(plan: &BackupPlan, server: &Server) -> Result<Self, DomainError> {
        if plan.server_id() != server.id() {
            return Err(DomainError::ServerMismatch);
        }
        if plan.is_deleted() {
            return Err(DomainError::PlanDeleted);
        }
        check_source_on_server(plan.source(), server)?;
        let kind = plan.source().access();
        // The effective access: a Docker access over the SFTP login is resolved here (RF-33).
        let access = server
            .effective_access(kind)
            .ok_or(DomainError::AccessNotFound(kind.as_str()))?;
        Ok(Self {
            plan_id: plan.id(),
            plan_name: plan.name().clone(),
            server_id: server.id(),
            server_name: server.name().clone(),
            host: server.host().clone(),
            access,
            source: plan.source().clone(),
            options: plan.options().clone(),
            retention: *plan.retention(),
            repo_subdir: plan.repo_subdir().clone(),
            targets: plan.targets().clone(),
        })
    }

    /// Rehydrates a snapshot. **Only for repositories.**
    #[must_use]
    pub fn from_parts(parts: PlanSnapshotParts) -> Self {
        let PlanSnapshotParts {
            plan_id,
            plan_name,
            server_id,
            server_name,
            host,
            access,
            source,
            options,
            retention,
            repo_subdir,
            targets,
        } = parts;
        Self {
            plan_id,
            plan_name,
            server_id,
            server_name,
            host,
            access,
            source,
            options,
            retention,
            repo_subdir,
            targets,
        }
    }

    #[must_use]
    pub const fn plan_id(&self) -> PlanId {
        self.plan_id
    }

    #[must_use]
    pub const fn plan_name(&self) -> &PlanName {
        &self.plan_name
    }

    #[must_use]
    pub const fn server_id(&self) -> ServerId {
        self.server_id
    }

    #[must_use]
    pub const fn server_name(&self) -> &ServerName {
        &self.server_name
    }

    #[must_use]
    pub const fn host(&self) -> &Host {
        &self.host
    }

    /// The access used by the source (with its `SecretRef`s, never the secrets).
    #[must_use]
    pub const fn access(&self) -> &Access {
        &self.access
    }

    #[must_use]
    pub const fn source(&self) -> &Source {
        &self.source
    }

    #[must_use]
    pub const fn options(&self) -> &BackupOptions {
        &self.options
    }

    #[must_use]
    pub const fn retention(&self) -> &RetentionPolicy {
        &self.retention
    }

    #[must_use]
    pub const fn repo_subdir(&self) -> &RepoSubdir {
        &self.repo_subdir
    }

    #[must_use]
    pub const fn targets(&self) -> &PlanTargets {
        &self.targets
    }
}
