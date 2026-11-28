//! `GetVersionReport`: everything about a version (SDD §12.3): the summary of the registry
//! completed with its index (host, server, task, phases, tables, objects, warnings, log and
//! statistics of the tree). Versions without index get only the summary.

use std::sync::Arc;

use arka_domain::shared::VersionId;
use async_trait::async_trait;

use super::index_support::build_report;
use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::VersionReportDto;
use crate::error::AppError;
use crate::execution::RestoreContext;
use crate::ports::{RunRepository, VersionIndexReader, VersionRepository};
use crate::support::{load_version, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetVersionReport {
    pub version_id: String,
}

impl Query for GetVersionReport {
    type Output = VersionReportDto;
    const NAME: &'static str = "GetVersionReport";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<VersionId>(&self.version_id).map(drop)
    }
}

pub struct GetVersionReportHandler {
    versions: Arc<dyn VersionRepository>,
    runs: Arc<dyn RunRepository>,
    index: Arc<dyn VersionIndexReader>,
}

impl GetVersionReportHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, restore: &RestoreContext) -> Self {
        Self {
            versions: ctx.versions.clone(),
            runs: ctx.runs.clone(),
            index: restore.index.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetVersionReport> for GetVersionReportHandler {
    async fn handle(&self, q: GetVersionReport) -> Result<VersionReportDto, AppError> {
        let id: VersionId = parse_id(&q.version_id)?;
        let version = load_version(&*self.versions, id).await?;
        build_report(&version, &*self.runs, &*self.index).await
    }
}
