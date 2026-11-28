//! `GitRepository`: what Arka knows of a repository of a server (SDD §6.14). The state of the
//! repository (branch, changes, commits) is a live read and never enters the domain: the
//! aggregate only remembers where it is, how it is reached and who added it.

use chrono::{DateTime, Utc};

use super::{CommitId, GitMode, GitOperation, OperationOutcome, SafetyCopy, SourceControlEvent};
use crate::DomainEvent;
use crate::inventory::AccessKind;
use crate::shared::{DomainError, GitRepoId, ServerId};
use crate::tasks::RemotePath;

/// A repository of a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRepository {
    id: GitRepoId,
    server: ServerId,
    access: AccessKind,
    path: RemotePath,
    mode: GitMode,
    detected_at: DateTime<Utc>,
    /// Added by hand or fixed by the user: a detection never forgets it.
    pinned: bool,
    version: u64,
    events: Vec<DomainEvent>,
}

/// The stored fields of a [`GitRepository`] (rehydration).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRepositoryParts {
    pub id: GitRepoId,
    pub server: ServerId,
    pub access: AccessKind,
    pub path: RemotePath,
    pub mode: GitMode,
    pub detected_at: DateTime<Utc>,
    pub pinned: bool,
    pub version: u64,
}

/// Only file accesses reach a working tree, and FTP only reads files.
fn check(access: AccessKind, mode: GitMode) -> Result<(), DomainError> {
    match GitMode::for_access(access, true) {
        None => Err(DomainError::IncompatibleAccess {
            source_kind: "git",
            access: access.as_str(),
        }),
        Some(GitMode::ReadOnly) if mode == GitMode::Commands => Err(DomainError::GitReadOnly),
        Some(_) => Ok(()),
    }
}

impl GitRepository {
    /// Found by a detection (`GitRepositoryDetected`).
    pub fn detect(
        server: ServerId,
        access: AccessKind,
        path: RemotePath,
        mode: GitMode,
        now: DateTime<Utc>,
    ) -> Result<Self, DomainError> {
        let mut repo = Self::new(server, access, path, mode, false, now)?;
        repo.events.push(DomainEvent::SourceControl(
            SourceControlEvent::GitRepositoryDetected {
                repo_id: repo.id,
                server_id: server,
                access,
                path: repo.path.clone(),
                mode,
                occurred_at: now,
            },
        ));
        Ok(repo)
    }

    /// Added by hand (`GitRepositoryAdded`): pinned, so a detection never forgets it.
    pub fn add(
        server: ServerId,
        access: AccessKind,
        path: RemotePath,
        mode: GitMode,
        now: DateTime<Utc>,
    ) -> Result<Self, DomainError> {
        let mut repo = Self::new(server, access, path, mode, true, now)?;
        repo.events.push(DomainEvent::SourceControl(
            SourceControlEvent::GitRepositoryAdded {
                repo_id: repo.id,
                server_id: server,
                access,
                path: repo.path.clone(),
                mode,
                occurred_at: now,
            },
        ));
        Ok(repo)
    }

    fn new(
        server: ServerId,
        access: AccessKind,
        path: RemotePath,
        mode: GitMode,
        pinned: bool,
        now: DateTime<Utc>,
    ) -> Result<Self, DomainError> {
        check(access, mode)?;
        Ok(Self {
            id: GitRepoId::new(),
            server,
            access,
            path,
            mode,
            detected_at: now,
            pinned,
            version: 0,
            events: Vec::new(),
        })
    }

    /// Rehydrates a stored repository (no events).
    #[must_use]
    pub fn restore(parts: GitRepositoryParts) -> Self {
        Self {
            id: parts.id,
            server: parts.server,
            access: parts.access,
            path: parts.path,
            mode: parts.mode,
            detected_at: parts.detected_at,
            pinned: parts.pinned,
            version: parts.version,
            events: Vec::new(),
        }
    }

    #[must_use]
    pub const fn id(&self) -> GitRepoId {
        self.id
    }

    #[must_use]
    pub const fn server(&self) -> ServerId {
        self.server
    }

    #[must_use]
    pub const fn access(&self) -> AccessKind {
        self.access
    }

    #[must_use]
    pub const fn path(&self) -> &RemotePath {
        &self.path
    }

    #[must_use]
    pub const fn mode(&self) -> GitMode {
        self.mode
    }

    #[must_use]
    pub const fn detected_at(&self) -> DateTime<Utc> {
        self.detected_at
    }

    #[must_use]
    pub const fn is_pinned(&self) -> bool {
        self.pinned
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// The access changed what it can do (the capability probe found or lost `git`, or the
    /// repository is reached through another access). No event: it is not a decision of the
    /// user.
    pub fn reach_through(
        &mut self,
        access: AccessKind,
        mode: GitMode,
    ) -> Result<bool, DomainError> {
        check(access, mode)?;
        let changed = self.access != access || self.mode != mode;
        self.access = access;
        self.mode = mode;
        Ok(changed)
    }

    /// The user added by hand a repository a detection had found.
    pub fn pin(&mut self) -> bool {
        let changed = !self.pinned;
        self.pinned = true;
        changed
    }

    /// Forgets the repository (`GitRepositoryRemoved`). The files on the server stay.
    pub fn remove(&mut self, now: DateTime<Utc>) {
        self.events.push(DomainEvent::SourceControl(
            SourceControlEvent::GitRepositoryRemoved {
                repo_id: self.id,
                server_id: self.server,
                path: self.path.clone(),
                occurred_at: now,
            },
        ));
    }

    /// Audits an operation (`GitOperationPerformed`). Only a repository in Commands mode
    /// accepts operations.
    pub fn record_operation(
        &mut self,
        operation: GitOperation,
        from_commit: Option<CommitId>,
        to_commit: Option<CommitId>,
        outcome: OperationOutcome,
        safety: SafetyCopy,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        self.ensure_operable()?;
        self.events.push(DomainEvent::SourceControl(
            SourceControlEvent::GitOperationPerformed {
                repo_id: self.id,
                server_id: self.server,
                path: self.path.clone(),
                operation,
                from_commit,
                to_commit,
                outcome,
                safety,
                occurred_at: now,
            },
        ));
        Ok(())
    }

    /// Operations need `git` on the server.
    pub const fn ensure_operable(&self) -> Result<(), DomainError> {
        match self.mode {
            GitMode::Commands => Ok(()),
            GitMode::ReadOnly => Err(DomainError::GitReadOnly),
        }
    }

    /// Whether `path` is this repository or lies inside its working tree.
    #[must_use]
    pub fn contains(&self, path: &RemotePath) -> bool {
        is_within(path, &self.path)
    }

    #[must_use]
    pub fn has_pending_events(&self) -> bool {
        !self.events.is_empty()
    }

    pub fn pull_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut self.events)
    }
}

/// `path` is `root` or below it (segment-wise: `/var/www2` is not below `/var/www`).
#[must_use]
pub fn is_within(path: &RemotePath, root: &RemotePath) -> bool {
    let (p, r) = (path.as_str(), root.as_str());
    root.is_root() || p == r || p.strip_prefix(r).is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;
    use crate::source_control::{BranchName, PullStrategy};

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 27, 10, 0, 0).unwrap()
    }

    fn path(p: &str) -> RemotePath {
        RemotePath::new(p).unwrap()
    }

    #[test]
    fn detection_and_manual_add_emit_their_events() {
        let server = ServerId::new();
        let mut found = GitRepository::detect(
            server,
            AccessKind::Sftp,
            path("/var/www/shop"),
            GitMode::Commands,
            now(),
        )
        .unwrap();
        assert!(!found.is_pinned());
        let events = found.pull_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].name(), "GitRepositoryDetected");
        let mut added = GitRepository::add(
            server,
            AccessKind::Ftp,
            path("/www"),
            GitMode::ReadOnly,
            now(),
        )
        .unwrap();
        assert!(added.is_pinned());
        assert_eq!(added.pull_events()[0].name(), "GitRepositoryAdded");
        assert!(!added.has_pending_events());
    }

    #[test]
    fn ftp_is_read_only_and_databases_have_no_repositories() {
        let server = ServerId::new();
        assert_eq!(
            GitRepository::add(
                server,
                AccessKind::Ftp,
                path("/www"),
                GitMode::Commands,
                now()
            )
            .unwrap_err(),
            DomainError::GitReadOnly
        );
        assert!(matches!(
            GitRepository::add(
                server,
                AccessKind::MySql,
                path("/x"),
                GitMode::ReadOnly,
                now()
            ),
            Err(DomainError::IncompatibleAccess { .. })
        ));
    }

    #[test]
    fn operations_are_audited_only_in_commands_mode() {
        let server = ServerId::new();
        let mut repo = GitRepository::detect(
            server,
            AccessKind::Sftp,
            path("/srv/app"),
            GitMode::ReadOnly,
            now(),
        )
        .unwrap();
        repo.pull_events();
        let pull = GitOperation::Pull {
            strategy: PullStrategy::FastForwardOnly,
        };
        assert_eq!(
            repo.record_operation(
                pull.clone(),
                None,
                None,
                OperationOutcome::Succeeded,
                SafetyCopy::None,
                now()
            ),
            Err(DomainError::GitReadOnly)
        );
        assert!(
            repo.reach_through(AccessKind::Sftp, GitMode::Commands)
                .unwrap()
        );
        assert!(
            !repo
                .reach_through(AccessKind::Sftp, GitMode::Commands)
                .unwrap()
        );
        repo.record_operation(
            GitOperation::Checkout {
                branch: BranchName::new("dev").unwrap(),
            },
            Some(CommitId::new("aaaaaaa").unwrap()),
            Some(CommitId::new("bbbbbbb").unwrap()),
            OperationOutcome::Succeeded,
            SafetyCopy::Stash { stashed: true },
            now(),
        )
        .unwrap();
        let events = repo.pull_events();
        assert_eq!(events[0].name(), "GitOperationPerformed");
        repo.remove(now());
        assert_eq!(repo.pull_events()[0].name(), "GitRepositoryRemoved");
    }

    #[test]
    fn containment_is_segment_wise() {
        let repo = GitRepository::restore(GitRepositoryParts {
            id: GitRepoId::new(),
            server: ServerId::new(),
            access: AccessKind::Local,
            path: path("/var/www"),
            mode: GitMode::Commands,
            detected_at: now(),
            pinned: false,
            version: 3,
        });
        assert!(repo.contains(&path("/var/www")));
        assert!(repo.contains(&path("/var/www/a/b")));
        assert!(!repo.contains(&path("/var/www2")));
        assert!(is_within(&path("/var/www"), &path("/")));
        assert!(is_within(&path("/var/www/shop"), &path("/var")));
        assert_eq!(repo.version(), 3);
    }
}
