//! `ReadVersionFile`: a file as it is inside a version of the backups, for the diff against
//! the current one ("Versiones en las copias", SDD §14.12). Up to 5 MB, like the editor.

use async_trait::async_trait;
use futures::io::AsyncReadExt;

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::FsTextFileDto;
use crate::files::queries::text_file_dto;
use crate::files::support::{MAX_TEXT_BYTES, file_name, parse_path, relative_to};
use crate::ports::{ArchiveEntryKind, ConnectorError, ConnectorErrorKind};
use crate::queries::open_version;
use crate::support::{load_plan, load_version, parse_id};
use arka_domain::shared::VersionId;
use arka_domain::tasks::Source;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ReadVersionFile {
    pub version_id: String,
    /// Absolute path on the server (as the explorer shows it).
    pub path: String,
}

impl Query for ReadVersionFile {
    type Output = FsTextFileDto;
    const NAME: &'static str = "ReadVersionFile";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<VersionId>(&self.version_id)?;
        parse_path(&self.path).map(drop)
    }
}

pub struct ReadVersionFileHandler {
    ctx: FilesContext,
}

impl ReadVersionFileHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

fn not_found(what: String) -> AppError {
    ConnectorError::new(ConnectorErrorKind::NotFound, what).into()
}

#[async_trait]
impl QueryHandler<ReadVersionFile> for ReadVersionFileHandler {
    async fn handle(&self, q: ReadVersionFile) -> Result<FsTextFileDto, AppError> {
        let path = parse_path(&q.path)?;
        let version = load_version(&*self.ctx.versions, parse_id(&q.version_id)?).await?;
        let plan = load_plan(&*self.ctx.plans, version.plan_id()).await?;
        let Source::Files { root, .. } = plan.source() else {
            return Err(not_found(format!(
                "{} is not a files version",
                q.version_id
            )));
        };
        let relative = relative_to(&path, root)
            .filter(|r| !r.is_empty())
            .ok_or_else(|| not_found(format!("{path} is not inside {root}")))?;
        let archive = open_version(&*self.ctx.destination, &*self.ctx.archives, &version).await?;
        let wanted = format!("files/{relative}");
        let (index, entry) = archive
            .entries()
            .iter()
            .enumerate()
            .find(|(_, e)| e.path == wanted && e.kind == ArchiveEntryKind::File)
            .ok_or_else(|| not_found(format!("{relative} is not in the version")))?;
        let name = file_name(&path).to_owned();
        if entry.size > MAX_TEXT_BYTES {
            return Ok(text_file_dto(
                &*self.ctx.hasher,
                path.as_str(),
                &name,
                &[],
                entry.size,
                entry.modified,
            ));
        }
        let (size, modified) = (entry.size, entry.modified);
        let mut reader = archive.read(index).await?;
        let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
        reader
            .read_to_end(&mut bytes)
            .await
            .map_err(|e| AppError::Internal(format!("version entry unreadable: {e}")))?;
        Ok(text_file_dto(
            &*self.ctx.hasher,
            path.as_str(),
            &name,
            &bytes,
            size,
            modified,
        ))
    }
}
