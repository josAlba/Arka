//! `PreviewUpload`: the dropped files and folders with their sizes, and which names are
//! already taken in the target folder (the dialog "sobrescribir, saltar o conservar ambos").

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::{FsAccessDto, FsUploadItemDto, FsUploadPreviewDto};
use crate::files::support::{connect, join, local_path, parse_path};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewUpload {
    pub server_id: String,
    pub access: Option<FsAccessDto>,
    pub remote_dir: String,
    pub local_paths: Vec<String>,
}

impl Query for PreviewUpload {
    type Output = FsUploadPreviewDto;
    const NAME: &'static str = "PreviewUpload";

    fn validate(&self) -> Result<(), AppError> {
        parse_path(&self.remote_dir).map(drop)
    }
}

pub struct PreviewUploadHandler {
    ctx: FilesContext,
}

impl PreviewUploadHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<PreviewUpload> for PreviewUploadHandler {
    async fn handle(&self, q: PreviewUpload) -> Result<FsUploadPreviewDto, AppError> {
        let dir = parse_path(&q.remote_dir)?;
        let (_, access, conn) = connect(
            &*self.ctx.servers,
            &*self.ctx.secrets,
            &q.server_id,
            q.access,
        )
        .await?;
        let fs = self.ctx.fs.get(access.kind())?;
        let mut items = Vec::with_capacity(q.local_paths.len());
        for raw in &q.local_paths {
            let local = local_path(raw)?;
            let item = self.ctx.local.inspect(&local).await?;
            let target = join(&dir, &item.name)?;
            let exists = fs.stat(&conn, &target).await?.is_some();
            items.push(FsUploadItemDto {
                local_path: raw.clone(),
                name: item.name,
                is_dir: item.is_dir,
                size: item.size,
                files: item.files,
                exists,
            });
        }
        Ok(FsUploadPreviewDto {
            remote_dir: dir.to_string(),
            items,
        })
    }
}
