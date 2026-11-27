//! `EnqueueUpload`: one job per dropped file or folder (Finder / Explorer), each with what to
//! do if its name is taken ("Sobrescribir", "Saltar" o "Conservar ambos", decided by the user
//! after `PreviewUpload`). Returns the job ids.

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::{FsAccessDto, FsUploadChoiceDto};
use crate::files::ports::{TransferJob, UploadItem};
use crate::files::support::{connect, join, local_path, parse_path};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct EnqueueUpload {
    pub server_id: String,
    pub access: Option<FsAccessDto>,
    pub remote_dir: String,
    pub items: Vec<FsUploadChoiceDto>,
}

impl Command for EnqueueUpload {
    type Output = Vec<String>;
    const NAME: &'static str = "EnqueueUpload";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_path(&self.remote_dir)?;
        for item in &self.items {
            local_path(&item.local_path)?;
        }
        Ok(())
    }
}

pub struct EnqueueUploadHandler {
    ctx: FilesContext,
}

impl EnqueueUploadHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<EnqueueUpload> for EnqueueUploadHandler {
    async fn handle(&self, cmd: EnqueueUpload) -> Result<Vec<String>, AppError> {
        let dir = parse_path(&cmd.remote_dir)?;
        let (server, _, conn) = connect(
            &*self.ctx.servers,
            &*self.ctx.secrets,
            &cmd.server_id,
            cmd.access,
        )
        .await?;
        let mut ids = Vec::with_capacity(cmd.items.len());
        for choice in &cmd.items {
            let local = local_path(&choice.local_path)?;
            let item = self.ctx.local.inspect(&local).await?;
            let target = join(&dir, &item.name)?;
            ids.push(self.ctx.transfers.enqueue(
                server.name().as_str(),
                TransferJob::Upload {
                    conn: conn.clone(),
                    item: UploadItem {
                        local,
                        target,
                        conflict: choice.conflict,
                    },
                },
            ));
        }
        Ok(ids)
    }
}
