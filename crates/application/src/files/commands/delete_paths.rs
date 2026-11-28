//! `DeleteRemotePaths`: deletes files and folders (recursively) as a job of the transfer
//! queue, so it shows its progress and can be cancelled. The UI always confirms first with
//! `PreviewDelete` (counts, size and the backups that include them). Returns the job id; the
//! queue records the deletion in the activity log when it ends.

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::FsAccessDto;
use crate::files::ports::TransferJob;
use crate::files::support::{connect, parent, parse_path};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DeleteRemotePaths {
    pub server_id: String,
    pub access: Option<FsAccessDto>,
    pub paths: Vec<String>,
}

impl Command for DeleteRemotePaths {
    type Output = String;
    const NAME: &'static str = "DeleteRemotePaths";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        if self.paths.is_empty() {
            return Err(invalid("nothing to delete"));
        }
        for raw in &self.paths {
            // Never a root (`/`, `/C:`): too much to lose with one click.
            if parent(&parse_path(raw)?).is_none() {
                return Err(invalid("the root of the server cannot be deleted"));
            }
        }
        Ok(())
    }
}

fn invalid(reason: &str) -> AppError {
    arka_domain::DomainError::InvalidValue {
        field: "paths",
        reason: reason.into(),
    }
    .into()
}

pub struct DeleteRemotePathsHandler {
    ctx: FilesContext,
}

impl DeleteRemotePathsHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<DeleteRemotePaths> for DeleteRemotePathsHandler {
    async fn handle(&self, cmd: DeleteRemotePaths) -> Result<String, AppError> {
        let mut paths = cmd
            .paths
            .iter()
            .map(|p| parse_path(p))
            .collect::<Result<Vec<_>, _>>()?;
        paths.sort();
        paths.dedup();
        let (server, _, conn) = connect(
            &*self.ctx.servers,
            &*self.ctx.secrets,
            &cmd.server_id,
            cmd.access,
        )
        .await?;
        Ok(self
            .ctx
            .transfers
            .enqueue(server.name().as_str(), TransferJob::Delete { conn, paths }))
    }
}
