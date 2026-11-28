//! `GetGitGraph`: a page of the commit graph of every branch and tag (children before
//! parents), with its refs and `HEAD`.

use arka_domain::shared::GitRepoId;
use async_trait::async_trait;

use super::open;
use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::source_control::SourceControlContext;
use crate::source_control::dto::GitGraphDto;
use crate::source_control::ports::GraphPage;
use crate::source_control::support::detached;
use crate::support::parse_id;

/// Commits per page by default, and at most.
pub const DEFAULT_PAGE: u32 = 200;
pub const MAX_PAGE: u32 = 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetGitGraph {
    pub repo_id: String,
    pub skip: Option<u32>,
    pub limit: Option<u32>,
}

impl Query for GetGitGraph {
    type Output = GitGraphDto;
    const NAME: &'static str = "GetGitGraph";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<GitRepoId>(&self.repo_id).map(drop)
    }
}

pub struct GetGitGraphHandler {
    ctx: SourceControlContext,
}

impl GetGitGraphHandler {
    #[must_use]
    pub fn new(ctx: &SourceControlContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<GetGitGraph> for GetGitGraphHandler {
    async fn handle(&self, q: GetGitGraph) -> Result<GitGraphDto, AppError> {
        let (repo, conn) = open(&self.ctx, &q.repo_id).await?;
        let page = GraphPage {
            skip: q.skip.unwrap_or(0),
            limit: q.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE),
        };
        let mut graph = self
            .ctx
            .engines
            .reader(repo.mode())
            .graph(&conn, repo.path(), page, &detached())
            .await?;
        graph.skip = page.skip;
        Ok(graph)
    }
}
