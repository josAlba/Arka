//! `GetFileVersions`: "Versiones en las copias" of a file of the server (SDD §14.12): the
//! files tasks whose root covers it and, for each one, the versions whose index lists it, with
//! its size, date and fingerprint, newest first. Only the sidecar indexes are read (SDD §12.3).

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::dto::{VersionStatusDto, timestamp};
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::{FsFileVersionDto, FsFileVersionsDto};
use crate::files::queries::preview_delete::covers;
use crate::files::support::{covering_plans, parse_path, relative_to};
use crate::ports::{FilePattern, PageRequest, VersionFilter};
use crate::support::parse_id;
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::ServerId;

/// Versions of each task searched (newest first).
const VERSIONS_PER_PLAN: u32 = 200;
/// Matches read from each index (the path is matched exactly afterwards).
const MATCHES_PER_VERSION: u32 = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetFileVersions {
    pub server_id: String,
    pub path: String,
}

impl Query for GetFileVersions {
    type Output = FsFileVersionsDto;
    const NAME: &'static str = "GetFileVersions";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        parse_path(&self.path).map(drop)
    }
}

pub struct GetFileVersionsHandler {
    ctx: FilesContext,
}

impl GetFileVersionsHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<GetFileVersions> for GetFileVersionsHandler {
    async fn handle(&self, q: GetFileVersions) -> Result<FsFileVersionsDto, AppError> {
        let server: ServerId = parse_id(&q.server_id)?;
        let path = parse_path(&q.path)?;
        let plans = self.ctx.plans.list_by_server(server).await?;
        let mut out = FsFileVersionsDto {
            path: path.to_string(),
            plans: covers(&self.ctx, &plans, std::slice::from_ref(&path)).await?,
            versions: Vec::new(),
            without_index: 0,
        };
        for (plan, root) in covering_plans(&plans, &path) {
            let Some(relative) = relative_to(&path, &root).filter(|r| !r.is_empty()) else {
                continue;
            };
            let page = self
                .ctx
                .catalog
                .list_versions(
                    &VersionFilter {
                        plan_id: Some(plan.id()),
                        statuses: vec![VersionStatusDto::Available],
                        ..VersionFilter::default()
                    },
                    PageRequest::first(VERSIONS_PER_PLAN),
                )
                .await?;
            let pattern = FilePattern::Contains(relative.clone());
            for v in page.items {
                let Ok(file) = RepositoryPath::new(&v.file) else {
                    continue;
                };
                let found = match self
                    .ctx
                    .index
                    .search(&file, &pattern, MATCHES_PER_VERSION)
                    .await
                {
                    Ok(found) => found,
                    Err(e) => {
                        tracing::warn!(version_id = %v.id, error = %e, "index not searched");
                        None
                    }
                };
                let Some(found) = found else {
                    out.without_index += 1;
                    continue;
                };
                if let Some(f) = found.into_iter().find(|f| f.path == relative) {
                    out.versions.push(FsFileVersionDto {
                        version_id: v.id,
                        plan_id: v.plan_id,
                        plan_name: v.plan_name,
                        created_at: v.created_at,
                        size: f.size,
                        sha256: f.sha256,
                        modified_at: f.mtime.map(timestamp),
                        changed: false,
                    });
                }
            }
        }
        out.versions.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        // `changed`: differs from the next older version (the oldest always is).
        for i in 0..out.versions.len() {
            let changed = out.versions.get(i + 1).is_none_or(|older| {
                let v = &out.versions[i];
                older.sha256 != v.sha256 || older.size != v.size
            });
            out.versions[i].changed = changed;
        }
        Ok(out)
    }
}
