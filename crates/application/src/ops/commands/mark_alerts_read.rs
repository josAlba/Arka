//! `MarkAlertsRead`: these alerts (or every unread one, "Marcar todo como leído") are read.
//! One `AlertsRead` for all of them.

use std::sync::Arc;

use arka_domain::DomainEvent;
use arka_domain::ops::AlertEvent;
use arka_domain::shared::AlertId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::alerts::ports::AlertRepository;
use crate::ports::{Clock, OutboxWriter};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct MarkAlertsRead {
    /// `None`: every unread alert.
    pub alert_ids: Option<Vec<String>>,
}

impl Command for MarkAlertsRead {
    /// How many alerts were marked.
    type Output = u32;
    const NAME: &'static str = "MarkAlertsRead";

    fn validate(&self) -> Result<(), AppError> {
        for id in self.alert_ids.iter().flatten() {
            parse_id::<AlertId>(id)?;
        }
        Ok(())
    }
}

pub struct MarkAlertsReadHandler {
    alerts: Arc<dyn AlertRepository>,
    outbox: Arc<dyn OutboxWriter>,
    clock: Arc<dyn Clock>,
}

impl MarkAlertsReadHandler {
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
impl CommandHandler<MarkAlertsRead> for MarkAlertsReadHandler {
    async fn handle(&self, cmd: MarkAlertsRead) -> Result<u32, AppError> {
        let now = self.clock.now();
        let alerts = match &cmd.alert_ids {
            None => self.alerts.list_unread().await?,
            Some(ids) => {
                let mut out = Vec::with_capacity(ids.len());
                for id in ids {
                    let id: AlertId = parse_id(id)?;
                    out.push(
                        self.alerts
                            .get(id)
                            .await?
                            .ok_or_else(|| AppError::not_found("alert", id))?,
                    );
                }
                out
            }
        };
        let mut marked = Vec::new();
        for mut alert in alerts {
            if alert.mark_read(now) {
                self.alerts.save(&mut alert).await?;
                marked.push(alert.id());
            }
        }
        if marked.is_empty() {
            return Ok(0);
        }
        let count = u32::try_from(marked.len()).unwrap_or(u32::MAX);
        self.outbox
            .append(vec![DomainEvent::Alert(AlertEvent::AlertsRead {
                alert_ids: marked,
                occurred_at: now,
            })])
            .await?;
        Ok(count)
    }
}
