//! `SendReportNow`: builds the report of the last period and sends it through the channels
//! of Ajustes now ("Enviar ahora"); the scheduled sends do not move.

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::daily::DailyContext;
use crate::daily::ports::DailyStore;
use crate::daily::report::report_period;
use crate::daily::report_service::ReportService;
use crate::error::AppError;
use crate::ports::Clock;
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SendReportNow {}

impl Command for SendReportNow {
    /// The channels that failed (empty: all went out).
    type Output = Vec<String>;
    const NAME: &'static str = "SendReportNow";
    const TRANSACTIONAL: bool = false;
}

pub struct SendReportNowHandler {
    service: ReportService,
    store: Arc<dyn DailyStore>,
    clock: Arc<dyn Clock>,
}

impl SendReportNowHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, daily: &DailyContext) -> Self {
        Self {
            service: ReportService::new(ctx, daily),
            store: daily.store.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<SendReportNow> for SendReportNowHandler {
    async fn handle(&self, _cmd: SendReportNow) -> Result<Vec<String>, AppError> {
        let schedule = self.store.settings().await?.report;
        let (from, to) = report_period(schedule.frequency, self.clock.now());
        let report = self.service.build(from, to).await?;
        Ok(self.service.send(&report, &schedule).await.errors)
    }
}
