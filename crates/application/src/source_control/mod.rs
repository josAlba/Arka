//! SourceControl context (SDD §6.14, §9.2, §9.3, §11.6, §14.10): the Git repositories of the
//! servers. Detection, live state and graph in both modes; operations (fetch, pull,
//! checkout, force) only where `git` runs on the server, with an impact preview, a typed
//! confirmation and a safety copy.

pub mod commands;
mod context;
pub mod dto;
pub mod ports;
pub mod queries;
mod support;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

use std::sync::Arc;

use arka_domain::source_control::SourceControlEvent;

pub use context::SourceControlContext;
pub use support::{RepoGuard, RepoLocks};

use self::commands::{
    AddGitRepository, AddGitRepositoryHandler, DetectGitRepositories, DetectGitRepositoriesHandler,
    ProbeExecCapability, ProbeExecCapabilityHandler, RemoveGitRepository,
    RemoveGitRepositoryHandler, RunGitOperation, RunGitOperationHandler,
};
use self::queries::{
    GetGitCommit, GetGitCommitHandler, GetGitGraph, GetGitGraphHandler, GetGitStatus,
    GetGitStatusHandler, ListGitRepositories, ListGitRepositoriesHandler, PreviewGitOperation,
    PreviewGitOperationHandler,
};
use crate::bus::{CommandBusBuilder, QueryBusBuilder};

/// Registers the commands of the SourceControl context.
#[must_use]
pub fn register_commands(
    builder: CommandBusBuilder,
    ctx: &SourceControlContext,
) -> CommandBusBuilder {
    builder
        .handler::<DetectGitRepositories>(Arc::new(DetectGitRepositoriesHandler::new(ctx)))
        .handler::<AddGitRepository>(Arc::new(AddGitRepositoryHandler::new(ctx)))
        .handler::<RemoveGitRepository>(Arc::new(RemoveGitRepositoryHandler::new(ctx)))
        .handler::<ProbeExecCapability>(Arc::new(ProbeExecCapabilityHandler::new(ctx)))
        .handler::<RunGitOperation>(Arc::new(RunGitOperationHandler::new(ctx)))
}

/// Registers the queries of the SourceControl context.
#[must_use]
pub fn register_queries(builder: QueryBusBuilder, ctx: &SourceControlContext) -> QueryBusBuilder {
    builder
        .handler::<ListGitRepositories>(Arc::new(ListGitRepositoriesHandler::new(ctx)))
        .handler::<GetGitStatus>(Arc::new(GetGitStatusHandler::new(ctx)))
        .handler::<GetGitGraph>(Arc::new(GetGitGraphHandler::new(ctx)))
        .handler::<GetGitCommit>(Arc::new(GetGitCommitHandler::new(ctx)))
        .handler::<PreviewGitOperation>(Arc::new(PreviewGitOperationHandler::new(ctx)))
}

/// React-query keys to refetch after a Git event (`['git', …]` is the view and the
/// section of the server panel).
#[must_use]
pub fn invalidated_keys(_event: &SourceControlEvent) -> Vec<Vec<String>> {
    vec![vec!["git".to_owned()], vec!["activity".to_owned()]]
}
