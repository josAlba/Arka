//! `DetectGitRepositories`: looks for working trees in the roots of the file tasks of a
//! server and in the usual places (`/var/www`, `/srv`, `/home/*`, `~`), at most four levels
//! down (SDD §6.14). New ones are `GitRepositoryDetected`; known ones follow the mode of
//! the access. A detection never forgets a repository.

use arka_domain::DomainError;
use arka_domain::shared::ServerId;
use arka_domain::source_control::{DETECTION_DEPTH, GitRepository, detection_roots};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::source_control::SourceControlContext;
use crate::source_control::dto::{GitDetectionDto, GitRepositoryDto};
use crate::source_control::support::{
    capability, connect, detached, load, mode_of, preferred_access, task_roots,
};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DetectGitRepositories {
    pub server_id: String,
}

impl Command for DetectGitRepositories {
    type Output = GitDetectionDto;
    const NAME: &'static str = "DetectGitRepositories";
    /// It walks the server: never inside the single writer.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id).map(drop)
    }
}

pub struct DetectGitRepositoriesHandler {
    ctx: SourceControlContext,
}

impl DetectGitRepositoriesHandler {
    #[must_use]
    pub fn new(ctx: &SourceControlContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<DetectGitRepositories> for DetectGitRepositoriesHandler {
    async fn handle(&self, cmd: DetectGitRepositories) -> Result<GitDetectionDto, AppError> {
        let id: ServerId = parse_id(&cmd.server_id)?;
        let server = load(&self.ctx, id).await?;
        let access = preferred_access(&server).ok_or(DomainError::IncompatibleAccess {
            source_kind: "git",
            access: "none",
        })?;
        let conn = connect(&*self.ctx.secrets, &server, access).await?;
        let found_capability = capability(&self.ctx, &conn, true).await?;
        let mode = mode_of(access, &found_capability)?;
        let roots = detection_roots(&task_roots(&*self.ctx.plans, id).await?);
        let trees = self
            .ctx
            .engines
            .reader(mode)
            .detect(&conn, &roots, DETECTION_DEPTH, &detached())
            .await?;
        let now = self.ctx.clock.now();
        // Every repository reached through this access follows its mode.
        for mut known in self.ctx.repositories.list(Some(id)).await? {
            if known.access() == access && known.reach_through(access, mode)? {
                self.ctx.repositories.save(&mut known).await?;
            }
        }
        let mut added = 0u32;
        for tree in trees {
            match self.ctx.repositories.find(id, &tree).await? {
                Some(mut known) => {
                    if known.reach_through(access, mode)? {
                        self.ctx.repositories.save(&mut known).await?;
                    }
                }
                None => {
                    let mut repo = GitRepository::detect(id, access, tree, mode, now)?;
                    self.ctx.repositories.save(&mut repo).await?;
                    added += 1;
                }
            }
        }
        let repositories = self
            .ctx
            .repositories
            .list(Some(id))
            .await?
            .iter()
            .map(GitRepositoryDto::from)
            .collect();
        Ok(GitDetectionDto {
            repositories,
            added,
            roots: roots.iter().map(ToString::to_string).collect(),
            mode: mode.into(),
            access: access.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::source_control::GitMode;
    use futures::executor::block_on;

    use super::*;
    use crate::dto::AccessKindDto;
    use crate::source_control::dto::GitModeDto;
    use crate::source_control::testing::GitEnv;

    #[test]
    fn finds_new_repositories_once() {
        let env = GitEnv::new();
        let server = env.sftp_server("web-01");
        env.base.seed_files_plan(&server, "/opt/shop");
        env.exec.answer_version(Some("2.43.0"));
        env.reader.set_trees(&["/opt/shop", "/var/www/blog"]);
        let detect = || {
            block_on(env.commands().dispatch(DetectGitRepositories {
                server_id: server.id().to_string(),
            }))
            .unwrap()
        };
        let first = detect();
        assert_eq!(first.added, 2);
        assert_eq!(first.mode, GitModeDto::Commands);
        assert_eq!(first.access, AccessKindDto::Sftp);
        assert_eq!(first.roots[0], "/opt/shop", "task roots first");
        assert_eq!(env.reader.detect_calls()[0], first.roots);
        let second = detect();
        assert_eq!(second.added, 0);
        assert_eq!(second.repositories.len(), 2);
        assert_eq!(env.base.events_named("GitRepositoryDetected"), 2);
        // git is gone: the known repositories turn read-only, none is forgotten.
        env.exec.answer_version(None);
        env.reader.set_trees(&["/opt/shop"]);
        let third = detect();
        assert_eq!(third.repositories.len(), 2);
        assert!(
            env.repos
                .all()
                .iter()
                .all(|r| r.mode() == GitMode::ReadOnly)
        );
    }

    #[test]
    fn a_server_without_file_accesses_has_no_repositories() {
        let env = GitEnv::new();
        let server = env
            .base
            .seed_server("db-01", vec![crate::testing::mysql_access()]);
        let err = block_on(env.commands().dispatch(DetectGitRepositories {
            server_id: server.id().to_string(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "validation");
    }
}
