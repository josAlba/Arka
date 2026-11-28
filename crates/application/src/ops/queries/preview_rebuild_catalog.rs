//! `PreviewRebuildCatalog`: what `RebuildCatalog` would add, mark missing and recover. Reads
//! only.

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::dto::RebuildPreviewDto;
use crate::ops::ports::{RepositoryScanner, VersionCatalog};
use crate::ops::rebuild::plan_rebuild;
use crate::ports::PlanRepository;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewRebuildCatalog;

impl Query for PreviewRebuildCatalog {
    type Output = RebuildPreviewDto;
    const NAME: &'static str = "PreviewRebuildCatalog";
}

pub struct PreviewRebuildCatalogHandler {
    scanner: Arc<dyn RepositoryScanner>,
    catalog: Arc<dyn VersionCatalog>,
    plans: Arc<dyn PlanRepository>,
}

impl PreviewRebuildCatalogHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, ops: &OpsContext) -> Self {
        Self {
            scanner: ops.scanner.clone(),
            catalog: ops.catalog.clone(),
            plans: ctx.plans.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<PreviewRebuildCatalog> for PreviewRebuildCatalogHandler {
    async fn handle(&self, _: PreviewRebuildCatalog) -> Result<RebuildPreviewDto, AppError> {
        Ok(plan_rebuild(&*self.scanner, &*self.catalog, &*self.plans)
            .await?
            .preview())
    }
}
