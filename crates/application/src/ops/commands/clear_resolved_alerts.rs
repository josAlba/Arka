//! `ClearResolvedAlerts`: "Limpiar resueltas" (every resolved alert) and the daily purge of
//! the engine (those resolved more than 90 days ago). Open alerts are never deleted.

use std::sync::Arc;

use arka_domain::DomainEvent;
use arka_domain::ops::AlertEvent;
use arka_time::SignedDuration;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::alerts::ports::AlertRepository;
use crate::ports::{Clock, OutboxWriter};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ClearResolvedAlerts {
    /// `None`: every resolved alert; otherwise those resolved more than these days ago.
    pub older_than_days: Option<u32>,
}

impl Command for ClearResolvedAlerts {
    /// How many alerts were deleted.
    type Output = u32;
    const NAME: &'static str = "ClearResolvedAlerts";
}

pub struct ClearResolvedAlertsHandler {
    alerts: Arc<dyn AlertRepository>,
    outbox: Arc<dyn OutboxWriter>,
    clock: Arc<dyn Clock>,
}

impl ClearResolvedAlertsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, ops: &OpsContext) -> Self {
        Self {
            alerts: ops.alerts.clone(),
            outbox: ctx.outbox.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<ClearResolvedAlerts> for ClearResolvedAlertsHandler {
    async fn handle(&self, cmd: ClearResolvedAlerts) -> Result<u32, AppError> {
        let now = self.clock.now();
        let before = cmd
            .older_than_days
            .map(|d| now - SignedDuration::from_hours(24 * (i64::from(d))));
        let ids = self.alerts.resolved(before).await?;
        if ids.is_empty() {
            return Ok(0);
        }
        self.alerts.remove(&ids).await?;
        let count = u32::try_from(ids.len()).unwrap_or(u32::MAX);
        self.outbox
            .append(vec![DomainEvent::Alert(AlertEvent::AlertsCleared {
                alert_ids: ids,
                occurred_at: now,
            })])
            .await?;
        Ok(count)
    }
}
