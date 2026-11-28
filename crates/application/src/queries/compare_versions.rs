//! `CompareVersions`: files added, removed and modified (by SHA-256) between two versions and
//! the tables whose rows or content (`dump_sha256`) differ (SDD §12.3). The older version is
//! always side `a`. The files are paged.

use std::sync::Arc;

use arka_domain::catalog::BackupVersion;
use arka_domain::shared::VersionId;
use async_trait::async_trait;

use super::index_support::{change_dto, change_port, or_unavailable, time};
use super::list_versions::clamp;
use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::{
    CompareSideDto, FileChangeDto, FileDiffDto, Page, TableDiffDto, VersionComparisonDto, timestamp,
};
use crate::error::AppError;
use crate::execution::RestoreContext;
use crate::ports::{PageRequest, RunRepository, VersionIndexReader, VersionRepository};
use crate::support::{load_version, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CompareVersions {
    pub a: String,
    pub b: String,
    /// Only this kind of change in `files` (the counters always cover everything).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub change: Option<FileChangeDto>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub page: PageRequest,
}

impl Query for CompareVersions {
    type Output = VersionComparisonDto;
    const NAME: &'static str = "CompareVersions";

    fn validate(&self) -> Result<(), AppError> {
        let a: VersionId = parse_id(&self.a)?;
        let b: VersionId = parse_id(&self.b)?;
        if a == b {
            return Err(arka_domain::DomainError::InvalidValue {
                field: "b",
                reason: "compare two different versions".into(),
            }
            .into());
        }
        Ok(())
    }
}

pub struct CompareVersionsHandler {
    versions: Arc<dyn VersionRepository>,
    runs: Arc<dyn RunRepository>,
    index: Arc<dyn VersionIndexReader>,
}

impl CompareVersionsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, restore: &RestoreContext) -> Self {
        Self {
            versions: ctx.versions.clone(),
            runs: ctx.runs.clone(),
            index: restore.index.clone(),
        }
    }

    async fn side(&self, v: &BackupVersion) -> Result<CompareSideDto, AppError> {
        let plan_name = self
            .runs
            .get(v.run_id())
            .await?
            .map(|r| r.plan().plan_name().as_str().to_owned())
            .unwrap_or_default();
        let has_index = !v.status().is_deleted()
            && or_unavailable(self.index.has_index(v.file()).await.map(Some))?.unwrap_or(false);
        Ok(CompareSideDto {
            version_id: v.id().to_string(),
            created_at: timestamp(v.created_at()),
            plan_name,
            has_index,
        })
    }
}

#[async_trait]
impl QueryHandler<CompareVersions> for CompareVersionsHandler {
    async fn handle(&self, q: CompareVersions) -> Result<VersionComparisonDto, AppError> {
        let page = clamp(q.page);
        let mut a = load_version(&*self.versions, parse_id(&q.a)?).await?;
        let mut b = load_version(&*self.versions, parse_id(&q.b)?).await?;
        if (b.created_at(), b.id()) < (a.created_at(), a.id()) {
            std::mem::swap(&mut a, &mut b);
        }
        let (side_a, side_b) = (self.side(&a).await?, self.side(&b).await?);
        let compared = if side_a.has_index && side_b.has_index {
            or_unavailable(
                self.index
                    .compare(a.file(), b.file(), q.change.map(change_port), page)
                    .await,
            )?
        } else {
            None
        };
        let comparable = compared.is_some();
        let c = compared.unwrap_or_default();
        Ok(VersionComparisonDto {
            a: side_a,
            b: side_b,
            comparable,
            added: c.added,
            removed: c.removed,
            modified: c.modified,
            unchanged: c.unchanged,
            added_bytes: c.added_bytes,
            removed_bytes: c.removed_bytes,
            files: Page {
                items: c
                    .files
                    .iter()
                    .map(|f| FileDiffDto {
                        path: f.path.clone(),
                        change: change_dto(f.change),
                        size_a: f.size_a,
                        size_b: f.size_b,
                        sha256_a: f.sha256_a.clone(),
                        sha256_b: f.sha256_b.clone(),
                        mtime_a: time(f.mtime_a),
                        mtime_b: time(f.mtime_b),
                    })
                    .collect(),
                total: c.total,
                page: page.page,
                page_size: page.page_size,
            },
            tables: c
                .tables
                .iter()
                .map(|t| TableDiffDto {
                    name: t.name.clone(),
                    change: t.change.map(change_dto),
                    rows_a: t.rows_a,
                    rows_b: t.rows_b,
                    content_changed: t.dump_sha256_a != t.dump_sha256_b,
                })
                .collect(),
        })
    }
}
