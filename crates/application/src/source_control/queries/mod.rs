//! Queries of the SourceControl context (SDD §9.3). They never change state: the readers
//! read the server live (or the local mirror of `.git` in read-only mode).

mod get_commit;
mod get_graph;
mod get_status;
mod list_repositories;
mod preview_operation;

pub use get_commit::{GetGitCommit, GetGitCommitHandler};
pub use get_graph::{DEFAULT_PAGE, GetGitGraph, GetGitGraphHandler, MAX_PAGE};
pub use get_status::{GetGitStatus, GetGitStatusHandler};
pub use list_repositories::{ListGitRepositories, ListGitRepositoriesHandler};
pub use preview_operation::{PreviewGitOperation, PreviewGitOperationHandler};

use arka_domain::shared::GitRepoId;
use arka_domain::source_control::GitRepository;

use super::SourceControlContext;
use super::support::{connect, load, load_repo};
use crate::error::AppError;
use crate::ports::ResolvedAccess;
use crate::support::parse_id;

/// The repository and its access, ready to read.
pub(crate) async fn open(
    ctx: &SourceControlContext,
    repo_id: &str,
) -> Result<(GitRepository, ResolvedAccess), AppError> {
    let id: GitRepoId = parse_id(repo_id)?;
    let repo = load_repo(&*ctx.repositories, id).await?;
    let server = load(ctx, repo.server()).await?;
    let conn = connect(&*ctx.secrets, &server, repo.access()).await?;
    Ok((repo, conn))
}

#[cfg(test)]
mod tests;
