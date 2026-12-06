//! `GetAlertSummary`: the badge of the bell (unread, and open by severity).

use std::sync::Arc;

use arka_time::SignedDuration;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::alerts::dto::AlertSummaryDto;
use crate::ops::alerts::engine::RESOLVED_RETENTION_DAYS;
use crate::ops::alerts::ports::AlertReader;
use crate::ports::Clock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type)
)]
pub struct GetAlertSummary;

impl Query for GetAlertSummary {
    type Output = AlertSummaryDto;
    const NAME: &'static str = "GetAlertSummary";
}

pub struct GetAlertSummaryHandler {
    reader: Arc<dyn AlertReader>,
    clock: Arc<dyn Clock>,
}

impl GetAlertSummaryHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, ops: &OpsContext) -> Self {
        Self {
            reader: ops.alert_reader.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetAlertSummary> for GetAlertSummaryHandler {
    async fn handle(&self, _: GetAlertSummary) -> Result<AlertSummaryDto, AppError> {
        let after = self.clock.now()
            - SignedDuration::from_hours(24 * (i64::from(RESOLVED_RETENTION_DAYS)));
        Ok(self.reader.counts(after).await?.into())
    }
}
