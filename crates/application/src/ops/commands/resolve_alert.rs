//! `ResolveAlert`: the user resolves an open alert by hand ("Resolver").

use std::sync::Arc;

use arka_domain::ops::ResolvedBy;
use arka_domain::shared::AlertId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::alerts::ports::AlertRepository;
use crate::ports::Clock;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ResolveAlert {
    pub alert_id: String,
}

impl Command for ResolveAlert {
    type Output = ();
    const NAME: &'static str = "ResolveAlert";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<AlertId>(&self.alert_id).map(|_| ())
    }
}

pub struct ResolveAlertHandler {
    alerts: Arc<dyn AlertRepository>,
    clock: Arc<dyn Clock>,
}

impl ResolveAlertHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, ops: &OpsContext) -> Self {
        Self {
            alerts: ops.alerts.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<ResolveAlert> for ResolveAlertHandler {
    async fn handle(&self, cmd: ResolveAlert) -> Result<(), AppError> {
        let id: AlertId = parse_id(&cmd.alert_id)?;
        let mut alert = self
            .alerts
            .get(id)
            .await?
            .ok_or_else(|| AppError::not_found("alert", id))?;
        let now = self.clock.now();
        alert.resolve(ResolvedBy::Manual, now)?;
        alert.mark_read(now);
        self.alerts.save(&mut alert).await?;
        Ok(())
    }
}
