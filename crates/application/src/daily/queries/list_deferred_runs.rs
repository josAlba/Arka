//! `ListDeferredRuns`: the scheduled copies waiting for their conditions ("Esperando
//! corriente" on their line).

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::daily::DailyContext;
use crate::daily::dto::DeferredRunDto;
use crate::daily::ports::DeferredRuns;
use crate::dto::timestamp;
use crate::error::AppError;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListDeferredRuns {}

impl Query for ListDeferredRuns {
    type Output = Vec<DeferredRunDto>;
    const NAME: &'static str = "ListDeferredRuns";
}

pub struct ListDeferredRunsHandler {
    deferred: Arc<DeferredRuns>,
}

impl ListDeferredRunsHandler {
    #[must_use]
    pub fn new(daily: &DailyContext) -> Self {
        Self {
            deferred: daily.deferred.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ListDeferredRuns> for ListDeferredRunsHandler {
    async fn handle(&self, _q: ListDeferredRuns) -> Result<Vec<DeferredRunDto>, AppError> {
        Ok(self
            .deferred
            .list()
            .into_iter()
            .map(|d| DeferredRunDto {
                plan_id: d.plan_id.to_string(),
                fire_time: timestamp(d.fire_time),
                reason: d.reason.into(),
                since: timestamp(d.since),
                next_check_at: timestamp(d.next_check),
                until: d.until.map(timestamp),
            })
            .collect())
    }
}
