//! `ListDrills`: the history of the drills of a task or a version (newest first).

use std::sync::Arc;

use arka_domain::shared::{PlanId, VersionId};
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::drill::DrillContext;
use crate::drill::dto::DrillDto;
use crate::drill::ports::{DrillFilter, DrillReader};
use crate::dto::Page;
use crate::error::AppError;
use crate::ports::PageRequest;
use crate::support::parse_id;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListDrills {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub plan_id: Option<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub version_id: Option<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub page: u32,
    /// 50 by default.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub page_size: Option<u32>,
}

impl Query for ListDrills {
    type Output = Page<DrillDto>;
    const NAME: &'static str = "ListDrills";

    fn validate(&self) -> Result<(), AppError> {
        if let Some(p) = &self.plan_id {
            parse_id::<PlanId>(p)?;
        }
        if let Some(v) = &self.version_id {
            parse_id::<VersionId>(v)?;
        }
        Ok(())
    }
}

pub struct ListDrillsHandler {
    reader: Arc<dyn DrillReader>,
}

impl ListDrillsHandler {
    #[must_use]
    pub fn new(drill: &DrillContext) -> Self {
        Self {
            reader: drill.reader.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ListDrills> for ListDrillsHandler {
    async fn handle(&self, q: ListDrills) -> Result<Page<DrillDto>, AppError> {
        let filter = DrillFilter {
            plan: q.plan_id.as_deref().map(parse_id).transpose()?,
            version: q.version_id.as_deref().map(parse_id).transpose()?,
        };
        let page = PageRequest {
            page: q.page,
            page_size: q
                .page_size
                .unwrap_or(50)
                .clamp(1, PageRequest::MAX_PAGE_SIZE),
        };
        Ok(self.reader.list(&filter, page).await?)
    }
}
