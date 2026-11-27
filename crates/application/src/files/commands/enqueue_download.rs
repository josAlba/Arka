//! `EnqueueDownload`: copies files or folders of the server to a folder of this computer
//! ("Descargar a…", chosen with the system dialog). An existing name is never overwritten:
//! the copy gets " (1)", " (2)"… Returns the job ids.

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::FsAccessDto;
use crate::files::ports::TransferJob;
use crate::files::support::{connect, local_path, parse_path};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct EnqueueDownload {
    pub server_id: String,
    pub access: Option<FsAccessDto>,
    pub paths: Vec<String>,
    pub local_dir: String,
}

impl Command for EnqueueDownload {
    type Output = Vec<String>;
    const NAME: &'static str = "EnqueueDownload";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        local_path(&self.local_dir)?;
        for p in &self.paths {
            parse_path(p)?;
        }
        Ok(())
    }
}

pub struct EnqueueDownloadHandler {
    ctx: FilesContext,
}

impl EnqueueDownloadHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<EnqueueDownload> for EnqueueDownloadHandler {
    async fn handle(&self, cmd: EnqueueDownload) -> Result<Vec<String>, AppError> {
        let local_dir = local_path(&cmd.local_dir)?;
        let (server, _, conn) = connect(
            &*self.ctx.servers,
            &*self.ctx.secrets,
            &cmd.server_id,
            cmd.access,
        )
        .await?;
        cmd.paths
            .iter()
            .map(|p| {
                Ok(self.ctx.transfers.enqueue(
                    server.name().as_str(),
                    TransferJob::Download {
                        conn: conn.clone(),
                        source: parse_path(p)?,
                        local_dir: local_dir.clone(),
                    },
                ))
            })
            .collect()
    }
}
