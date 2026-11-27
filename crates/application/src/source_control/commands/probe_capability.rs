//! `ProbeExecCapability`: `git --version` through exec on an SSH access (or this computer),
//! stored as the capability of the access. The IPC runs it after `TestAccess`; the repositories
//! reached through that access follow the new mode.

use arka_domain::DomainError;
use arka_domain::inventory::AccessKind;
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::dto::AccessKindDto;
use crate::error::AppError;
use crate::source_control::SourceControlContext;
use crate::source_control::dto::ExecCapabilityDto;
use crate::source_control::support::{capability, capability_dto, connect, load, mode_of};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ProbeExecCapability {
    pub server_id: String,
    pub access: AccessKindDto,
}

impl Command for ProbeExecCapability {
    type Output = ExecCapabilityDto;
    const NAME: &'static str = "ProbeExecCapability";
    /// It connects to the server: never inside the single writer.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        match AccessKind::from(self.access) {
            AccessKind::Sftp | AccessKind::Local => Ok(()),
            other => Err(DomainError::IncompatibleAccess {
                source_kind: "exec",
                access: other.as_str(),
            }
            .into()),
        }
    }
}

pub struct ProbeExecCapabilityHandler {
    ctx: SourceControlContext,
}

impl ProbeExecCapabilityHandler {
    #[must_use]
    pub fn new(ctx: &SourceControlContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<ProbeExecCapability> for ProbeExecCapabilityHandler {
    async fn handle(&self, cmd: ProbeExecCapability) -> Result<ExecCapabilityDto, AppError> {
        let id: ServerId = parse_id(&cmd.server_id)?;
        let access = AccessKind::from(cmd.access);
        let server = load(&self.ctx, id).await?;
        let conn = connect(&*self.ctx.secrets, &server, access).await?;
        let found = capability(&self.ctx, &conn, true).await?;
        let mode = mode_of(access, &found)?;
        for mut repo in self.ctx.repositories.list(Some(id)).await? {
            if repo.access() == access && repo.reach_through(access, mode)? {
                self.ctx.repositories.save(&mut repo).await?;
            }
        }
        Ok(capability_dto(&found))
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::source_control::testing::GitEnv;

    #[test]
    fn stores_the_capability_and_moves_the_repositories() {
        let env = GitEnv::new();
        let server = env.sftp_server("web-01");
        let repo = env.seed_repo(
            &server,
            "/var/www/shop",
            arka_domain::source_control::GitMode::ReadOnly,
        );
        env.exec.answer_version(Some("2.43.0"));
        let out = block_on(env.commands().dispatch(ProbeExecCapability {
            server_id: server.id().to_string(),
            access: AccessKindDto::Sftp,
        }))
        .unwrap();
        assert!(out.can_exec);
        assert_eq!(out.git_version.as_deref(), Some("2.43.0"));
        assert_eq!(
            env.repo(repo).mode(),
            arka_domain::source_control::GitMode::Commands
        );
        // Without git: commands run but the repository is read-only again.
        env.exec.answer_version(None);
        let out = block_on(env.commands().dispatch(ProbeExecCapability {
            server_id: server.id().to_string(),
            access: AccessKindDto::Sftp,
        }))
        .unwrap();
        assert!(out.can_exec);
        assert_eq!(out.git_version, None);
        assert_eq!(
            env.repo(repo).mode(),
            arka_domain::source_control::GitMode::ReadOnly
        );
        // An SFTP-only login refuses exec.
        env.exec.refuse_exec();
        let out = block_on(env.commands().dispatch(ProbeExecCapability {
            server_id: server.id().to_string(),
            access: AccessKindDto::Sftp,
        }))
        .unwrap();
        assert!(!out.can_exec);
        let err = block_on(env.commands().dispatch(ProbeExecCapability {
            server_id: server.id().to_string(),
            access: AccessKindDto::Mysql,
        }))
        .unwrap_err();
        assert_eq!(err.code(), "validation");
    }
}
