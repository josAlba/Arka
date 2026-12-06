//! `GetDailySettings`: Ajustes → Condiciones, Informe y Email, with what this system can do
//! and the power and network now.

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::daily::DailyContext;
use crate::daily::dto::{DailySettingsDto, EmailServerDto};
use crate::daily::ports::{DailyStore, PowerConditions};
use crate::daily::report::next_report;
use crate::dto::timestamp;
use crate::error::AppError;
use crate::ports::Clock;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetDailySettings {}

impl Query for GetDailySettings {
    type Output = DailySettingsDto;
    const NAME: &'static str = "GetDailySettings";
}

pub struct GetDailySettingsHandler {
    store: Arc<dyn DailyStore>,
    power: Arc<dyn PowerConditions>,
    clock: Arc<dyn Clock>,
}

impl GetDailySettingsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, daily: &DailyContext) -> Self {
        Self {
            store: daily.store.clone(),
            power: daily.power.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetDailySettings> for GetDailySettingsHandler {
    async fn handle(&self, _q: GetDailySettings) -> Result<DailySettingsDto, AppError> {
        let settings = self.store.settings().await?;
        let last = self.store.report_sent_at().await?;
        let now = self.clock.now();
        let next = settings
            .report
            .enabled
            .then(|| {
                next_report(
                    &settings.report,
                    last.unwrap_or(now).max(now),
                    &arka_time::TimeZone::system(),
                )
            })
            .flatten();
        let power = self.power.state().await;
        Ok(DailySettingsDto {
            conditions: (&settings.conditions).into(),
            wake_for_copies: settings.wake_for_copies,
            report: (&settings.report).into(),
            email: settings.email.as_ref().map(|e| EmailServerDto {
                host: e.host.clone(),
                port: e.port,
                security: e.security.into(),
                user: e.user.clone(),
                from: e.from.clone(),
                to: e.to.clone(),
                password_set: e.password.is_some(),
            }),
            email_alerts: (&settings.email_alerts).into(),
            capabilities: (&self.power.capabilities()).into(),
            power: (&power).into(),
            next_report_at: next.map(timestamp),
            last_report_at: last.map(timestamp),
        })
    }
}
