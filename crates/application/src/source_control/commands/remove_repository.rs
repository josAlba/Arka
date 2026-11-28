//! `RemoveGitRepository`: Arka forgets the repository (the files on the server stay).

use std::sync::Arc;

use arka_domain::shared::GitRepoId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::ports::Clock;
use crate::source_control::SourceControlContext;
use crate::source_control::ports::GitRepositoryRepository;
use crate::source_control::support::load_repo;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RemoveGitRepository {
    pub repo_id: String,
}

impl Command for RemoveGitRepository {
    type Output = ();
    const NAME: &'static str = "RemoveGitRepository";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<GitRepoId>(&self.repo_id).map(drop)
    }
}

pub struct RemoveGitRepositoryHandler {
    repositories: Arc<dyn GitRepositoryRepository>,
    clock: Arc<dyn Clock>,
}

impl RemoveGitRepositoryHandler {
    #[must_use]
    pub fn new(ctx: &SourceControlContext) -> Self {
        Self {
            repositories: ctx.repositories.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<RemoveGitRepository> for RemoveGitRepositoryHandler {
    async fn handle(&self, cmd: RemoveGitRepository) -> Result<(), AppError> {
        let id: GitRepoId = parse_id(&cmd.repo_id)?;
        let mut repo = load_repo(&*self.repositories, id).await?;
        repo.remove(self.clock.now());
        self.repositories.delete(&mut repo).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::source_control::GitMode;
    use futures::executor::block_on;

    use super::*;
    use crate::source_control::testing::GitEnv;

    #[test]
    fn forgets_the_repository() {
        let env = GitEnv::new();
        let server = env.sftp_server("web-01");
        let repo = env.seed_repo(&server, "/srv/app", GitMode::Commands);
        block_on(env.commands().dispatch(RemoveGitRepository {
            repo_id: repo.to_string(),
        }))
        .unwrap();
        assert!(env.repos.all().is_empty());
        assert_eq!(env.base.events_named("GitRepositoryRemoved"), 1);
        let again = block_on(env.commands().dispatch(RemoveGitRepository {
            repo_id: repo.to_string(),
        }));
        assert_eq!(again.unwrap_err().code(), "not_found");
    }
}
