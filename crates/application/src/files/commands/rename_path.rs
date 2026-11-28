//! `RenameRemotePath`: a new name in the same folder (never over an existing one). Returns
//! the new path.

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::dto::ActivityLevel;
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::FsAccessDto;
use crate::files::support::{connect, join, parent, parse_path, validate_name};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RenameRemotePath {
    pub server_id: String,
    pub access: Option<FsAccessDto>,
    pub path: String,
    pub new_name: String,
}

impl Command for RenameRemotePath {
    type Output = String;
    const NAME: &'static str = "RenameRemotePath";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        let path = parse_path(&self.path)?;
        if parent(&path).is_none() {
            return Err(arka_domain::DomainError::InvalidValue {
                field: "path",
                reason: "the root cannot be renamed".into(),
            }
            .into());
        }
        validate_name(&self.new_name).map(drop)
    }
}

pub struct RenameRemotePathHandler {
    ctx: FilesContext,
}

impl RenameRemotePathHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<RenameRemotePath> for RenameRemotePathHandler {
    async fn handle(&self, cmd: RenameRemotePath) -> Result<String, AppError> {
        let from = parse_path(&cmd.path)?;
        let dir = parent(&from).ok_or_else(|| AppError::Internal("no parent".into()))?;
        let to = join(&dir, &cmd.new_name)?;
        if to == from {
            return Ok(to.to_string());
        }
        let (server, access, conn) = connect(
            &*self.ctx.servers,
            &*self.ctx.secrets,
            &cmd.server_id,
            cmd.access,
        )
        .await?;
        let fs = self.ctx.fs.get(access.kind())?;
        fs.rename(&conn, &from, &to, false).await?;
        crate::files::audit(
            &*self.ctx.activity,
            self.ctx.clock.now(),
            ActivityLevel::Info,
            "files.renamed",
            format!("Renombrado en {}: {from} → {}", server.name(), cmd.new_name),
        )
        .await;
        Ok(to.to_string())
    }
}
