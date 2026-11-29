//! `GetDrillStatus`: the drills queued and running ("Probando restauración…").

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::drill::DrillContext;
use crate::drill::dto::DrillStatusDto;
use crate::drill::progress::DrillProgress;
use crate::error::AppError;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetDrillStatus {}

impl Query for GetDrillStatus {
    type Output = DrillStatusDto;
    const NAME: &'static str = "GetDrillStatus";
}

pub struct GetDrillStatusHandler {
    progress: Arc<DrillProgress>,
}

impl GetDrillStatusHandler {
    #[must_use]
    pub fn new(drill: &DrillContext) -> Self {
        Self {
            progress: drill.progress.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetDrillStatus> for GetDrillStatusHandler {
    async fn handle(&self, _q: GetDrillStatus) -> Result<DrillStatusDto, AppError> {
        Ok(self.progress.status())
    }
}
