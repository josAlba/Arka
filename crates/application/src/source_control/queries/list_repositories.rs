//! `ListGitRepositories`: the repositories Arka knows (of a server, or of all) and the
//! capabilities of their accesses. No connection.

use std::sync::Arc;

use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::source_control::SourceControlContext;
use crate::source_control::dto::{GitRepositoriesDto, GitRepositoryDto};
use crate::source_control::ports::{ExecCapabilityStore, GitRepositoryRepository};
use crate::source_control::support::capability_dto;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListGitRepositories {
    pub server_id: Option<String>,
}

impl Query for ListGitRepositories {
    type Output = GitRepositoriesDto;
    const NAME: &'static str = "ListGitRepositories";

    fn validate(&self) -> Result<(), AppError> {
        self.server_id
            .as_deref()
            .map(parse_id::<ServerId>)
            .transpose()
            .map(drop)
    }
}

pub struct ListGitRepositoriesHandler {
    repositories: Arc<dyn GitRepositoryRepository>,
    capabilities: Arc<dyn ExecCapabilityStore>,
}

impl ListGitRepositoriesHandler {
    #[must_use]
    pub fn new(ctx: &SourceControlContext) -> Self {
        Self {
            repositories: ctx.repositories.clone(),
            capabilities: ctx.capabilities.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ListGitRepositories> for ListGitRepositoriesHandler {
    async fn handle(&self, q: ListGitRepositories) -> Result<GitRepositoriesDto, AppError> {
        let server = q
            .server_id
            .as_deref()
            .map(parse_id::<ServerId>)
            .transpose()?;
        Ok(GitRepositoriesDto {
            repositories: self
                .repositories
                .list(server)
                .await?
                .iter()
                .map(GitRepositoryDto::from)
                .collect(),
            capabilities: self
                .capabilities
                .list(server)
                .await?
                .iter()
                .map(capability_dto)
                .collect(),
        })
    }
}
