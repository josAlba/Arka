//! `ListVersionFiles`: one folder of the index of a version with every entry (also the
//! vanished, unreadable and skipped ones), its dates, permissions and fingerprint: the Files
//! tab of the report.

use std::sync::Arc;

use arka_domain::shared::VersionId;
use async_trait::async_trait;

use super::index_support::{entry_dto, or_unavailable};
use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::VersionFilesDto;
use crate::error::AppError;
use crate::execution::RestoreContext;
use crate::ports::{DirScope, VersionIndexReader, VersionRepository};
use crate::support::{load_version, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListVersionFiles {
    pub version_id: String,
    /// Folder relative to the root of the version (`""` or absent = root).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub dir: Option<String>,
}

impl Query for ListVersionFiles {
    type Output = VersionFilesDto;
    const NAME: &'static str = "ListVersionFiles";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<VersionId>(&self.version_id).map(drop)
    }
}

pub struct ListVersionFilesHandler {
    versions: Arc<dyn VersionRepository>,
    index: Arc<dyn VersionIndexReader>,
}

impl ListVersionFilesHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, restore: &RestoreContext) -> Self {
        Self {
            versions: ctx.versions.clone(),
            index: restore.index.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ListVersionFiles> for ListVersionFilesHandler {
    async fn handle(&self, q: ListVersionFiles) -> Result<VersionFilesDto, AppError> {
        let id: VersionId = parse_id(&q.version_id)?;
        let version = load_version(&*self.versions, id).await?;
        let dir = q.dir.unwrap_or_default().trim_matches('/').to_owned();
        let listed = if version.status().is_deleted() {
            None
        } else {
            or_unavailable(
                self.index
                    .list_dir(version.file(), &dir, DirScope::All)
                    .await,
            )?
        };
        Ok(VersionFilesDto {
            version_id: id.to_string(),
            has_index: listed.is_some(),
            dir,
            entries: listed.unwrap_or_default().iter().map(entry_dto).collect(),
        })
    }
}
