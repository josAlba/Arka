//! `GetGitStatus`: branch, `HEAD`, ahead/behind and the changes of the working tree, read live
//! (read-only mode: the changes are probable).

use arka_domain::shared::GitRepoId;
use async_trait::async_trait;

use super::open;
use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::source_control::SourceControlContext;
use crate::source_control::dto::GitStatusDto;
use crate::source_control::support::detached;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetGitStatus {
    pub repo_id: String,
}

impl Query for GetGitStatus {
    type Output = GitStatusDto;
    const NAME: &'static str = "GetGitStatus";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<GitRepoId>(&self.repo_id).map(drop)
    }
}

pub struct GetGitStatusHandler {
    ctx: SourceControlContext,
}

impl GetGitStatusHandler {
    #[must_use]
    pub fn new(ctx: &SourceControlContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<GetGitStatus> for GetGitStatusHandler {
    async fn handle(&self, q: GetGitStatus) -> Result<GitStatusDto, AppError> {
        let (repo, conn) = open(&self.ctx, &q.repo_id).await?;
        let mut status = self
            .ctx
            .engines
            .reader(repo.mode())
            .status(&conn, repo.path(), &detached())
            .await?;
        status.repo_id = repo.id().to_string();
        status.mode = repo.mode().into();
        Ok(status)
    }
}
