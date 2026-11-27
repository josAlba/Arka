//! `AddGitRepository`: a path typed by the user. The working tree that contains it is added
//! (pinned: a detection never forgets it); an already known one is just pinned.

use arka_domain::DomainError;
use arka_domain::inventory::AccessKind;
use arka_domain::shared::{GitRepoId, ServerId};
use arka_domain::source_control::GitRepository;
use arka_domain::tasks::RemotePath;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::dto::AccessKindDto;
use crate::error::AppError;
use crate::source_control::SourceControlContext;
use crate::source_control::support::{
    GIT_ACCESSES, capability, connect, detached, load, mode_of, preferred_access,
};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct AddGitRepository {
    pub server_id: String,
    pub path: String,
    /// `None`: the preferred access of the server (SFTP, this computer, then FTP).
    pub access: Option<AccessKindDto>,
}

impl Command for AddGitRepository {
    type Output = GitRepoId;
    const NAME: &'static str = "AddGitRepository";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        RemotePath::new(&self.path)?;
        if let Some(access) = self.access
            && !GIT_ACCESSES.contains(&AccessKind::from(access))
        {
            return Err(DomainError::IncompatibleAccess {
                source_kind: "git",
                access: AccessKind::from(access).as_str(),
            }
            .into());
        }
        Ok(())
    }
}

pub struct AddGitRepositoryHandler {
    ctx: SourceControlContext,
}

impl AddGitRepositoryHandler {
    #[must_use]
    pub fn new(ctx: &SourceControlContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<AddGitRepository> for AddGitRepositoryHandler {
    async fn handle(&self, cmd: AddGitRepository) -> Result<GitRepoId, AppError> {
        let id: ServerId = parse_id(&cmd.server_id)?;
        let path = RemotePath::new(&cmd.path)?;
        let server = load(&self.ctx, id).await?;
        let access = cmd
            .access
            .map(AccessKind::from)
            .or_else(|| preferred_access(&server))
            .ok_or(DomainError::IncompatibleAccess {
                source_kind: "git",
                access: "none",
            })?;
        let conn = connect(&*self.ctx.secrets, &server, access).await?;
        let found_capability = capability(&self.ctx, &conn, false).await?;
        let mode = mode_of(access, &found_capability)?;
        let top = self
            .ctx
            .engines
            .reader(mode)
            .locate(&conn, &path, &detached())
            .await?
            .ok_or_else(|| AppError::not_found("git_work_tree", &path))?;
        if let Some(mut known) = self.ctx.repositories.find(id, &top).await? {
            let moved = known.reach_through(access, mode)?;
            if known.pin() || moved {
                self.ctx.repositories.save(&mut known).await?;
            }
            return Ok(known.id());
        }
        let mut repo = GitRepository::add(id, access, top, mode, self.ctx.clock.now())?;
        self.ctx.repositories.save(&mut repo).await?;
        Ok(repo.id())
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::source_control::GitMode;
    use futures::executor::block_on;

    use super::*;
    use crate::source_control::testing::GitEnv;

    #[test]
    fn adds_the_top_of_the_work_tree_and_pins_known_ones() {
        let env = GitEnv::new();
        let server = env.sftp_server("web-01");
        env.exec.answer_version(Some("2.43.0"));
        env.reader.set_trees(&["/srv/app"]);
        let add = |path: &str| {
            block_on(env.commands().dispatch(AddGitRepository {
                server_id: server.id().to_string(),
                path: path.into(),
                access: None,
            }))
        };
        let id = add("/srv/app/src/lib").unwrap();
        let repo = env.repo(id);
        assert_eq!(repo.path().as_str(), "/srv/app");
        assert!(repo.is_pinned());
        assert_eq!(repo.mode(), GitMode::Commands);
        assert_eq!(env.base.events_named("GitRepositoryAdded"), 1);
        assert_eq!(add("/srv/app").unwrap(), id, "the same repository");
        assert_eq!(add("/tmp/nothing").unwrap_err().code(), "not_found");
        let detected = env.seed_repo(&server, "/srv/other", GitMode::Commands);
        env.reader.set_trees(&["/srv/other"]);
        assert_eq!(add("/srv/other").unwrap(), detected);
        assert!(env.repo(detected).is_pinned());
        let bad = block_on(env.commands().dispatch(AddGitRepository {
            server_id: server.id().to_string(),
            path: "/srv/../etc".into(),
            access: None,
        }));
        assert_eq!(bad.unwrap_err().code(), "validation");
    }
}
