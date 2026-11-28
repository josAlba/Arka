//! Everything the Git handlers need, assembled by the composition root.

use std::sync::Arc;

use super::ports::{ExecCapabilityStore, GitEngines, GitRepositoryRepository, RemoteCommands};
use super::support::RepoLocks;
use crate::ports::{
    BackupLauncher, Clock, PlanRepository, RunRepository, SecretStore, ServerRepository,
    ServerSlots, Sleeper, VersionRepository,
};

/// The ports of the SourceControl context. Each handler keeps only the ones it uses.
#[derive(Clone)]
pub struct SourceControlContext {
    pub servers: Arc<dyn ServerRepository>,
    /// The file tasks: roots of a detection and the safety backup of an operation.
    pub plans: Arc<dyn PlanRepository>,
    pub runs: Arc<dyn RunRepository>,
    pub versions: Arc<dyn VersionRepository>,
    pub repositories: Arc<dyn GitRepositoryRepository>,
    pub capabilities: Arc<dyn ExecCapabilityStore>,
    /// Readers of both modes and the operator.
    pub engines: GitEngines,
    /// `git --version` through exec (the capability probe).
    pub commands: RemoteCommands,
    pub secrets: Arc<dyn SecretStore>,
    /// The per-server slots of the executor: an operation never overlaps a backup or a
    /// restore of the same server.
    pub slots: Arc<dyn ServerSlots>,
    /// `RunPlanNow` (the safety backup).
    pub launcher: Arc<dyn BackupLauncher>,
    pub sleeper: Arc<dyn Sleeper>,
    pub clock: Arc<dyn Clock>,
    /// One operation at a time per repository.
    pub locks: Arc<RepoLocks>,
}
