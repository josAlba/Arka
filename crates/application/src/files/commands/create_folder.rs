//! `CreateRemoteFolder`: a new folder in the current one. Returns its path.

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::dto::ActivityLevel;
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::FsAccessDto;
use crate::files::support::{connect, join, parse_path, validate_name};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CreateRemoteFolder {
    pub server_id: String,
    pub access: Option<FsAccessDto>,
    /// The folder it is created in.
    pub path: String,
    pub name: String,
}

impl Command for CreateRemoteFolder {
    type Output = String;
    const NAME: &'static str = "CreateRemoteFolder";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_path(&self.path)?;
        validate_name(&self.name).map(drop)
    }
}

pub struct CreateRemoteFolderHandler {
    ctx: FilesContext,
}

impl CreateRemoteFolderHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<CreateRemoteFolder> for CreateRemoteFolderHandler {
    async fn handle(&self, cmd: CreateRemoteFolder) -> Result<String, AppError> {
        let target = join(&parse_path(&cmd.path)?, &cmd.name)?;
        let (server, access, conn) = connect(
            &*self.ctx.servers,
            &*self.ctx.secrets,
            &cmd.server_id,
            cmd.access,
        )
        .await?;
        let fs = self.ctx.fs.get(access.kind())?;
        fs.create_dir(&conn, &target).await?;
        crate::files::audit(
            &*self.ctx.activity,
            self.ctx.clock.now(),
            ActivityLevel::Info,
            "files.folderCreated",
            format!("Carpeta creada en {}: {target}", server.name()),
        )
        .await;
        Ok(target.to_string())
    }
}
