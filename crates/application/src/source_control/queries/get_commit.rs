//! `GetGitCommit`: the side panel of a commit (files changed only in Commands mode).

use arka_domain::shared::GitRepoId;
use arka_domain::source_control::CommitId;
use async_trait::async_trait;

use super::open;
use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::source_control::SourceControlContext;
use crate::source_control::dto::GitCommitDetailDto;
use crate::source_control::support::detached;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetGitCommit {
    pub repo_id: String,
    pub commit: String,
}

impl Query for GetGitCommit {
    type Output = GitCommitDetailDto;
    const NAME: &'static str = "GetGitCommit";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<GitRepoId>(&self.repo_id)?;
        CommitId::new(&self.commit).map(drop).map_err(Into::into)
    }
}

pub struct GetGitCommitHandler {
    ctx: SourceControlContext,
}

impl GetGitCommitHandler {
    #[must_use]
    pub fn new(ctx: &SourceControlContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<GetGitCommit> for GetGitCommitHandler {
    async fn handle(&self, q: GetGitCommit) -> Result<GitCommitDetailDto, AppError> {
        let (repo, conn) = open(&self.ctx, &q.repo_id).await?;
        let id = CommitId::new(&q.commit)?;
        Ok(self
            .ctx
            .engines
            .reader(repo.mode())
            .commit(&conn, repo.path(), &id, &detached())
            .await?)
    }
}
