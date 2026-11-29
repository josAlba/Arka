//! Builds the report from the read models and sends it through the chosen channels
//! (SDD §10.14). Used by `GetWeeklyReport`, `SendReportNow` and the runtime that sends it
//! on schedule.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use secrecy::SecretString;

use super::DailyContext;
use super::email::{helo_name, smtp_config};
use super::ports::{EmailMessage, ReportSchedule};
use super::report::{
    ReportInputs, WeeklyReport, build_report, render_html, render_text, report_subject,
    report_summary,
};
use crate::context::{AppContext, FireCalendar};
use crate::error::AppError;
use crate::ops::ports::{
    Notification, NotificationKind, NotificationLevel, NotificationTarget, WebhookMessage,
};
use crate::ports::{SchematicReader, SecretStore, SettingsRepository, SystemInfo};

/// Builds and sends reports.
#[derive(Clone)]
pub struct ReportService {
    daily: DailyContext,
    schematic: Arc<dyn SchematicReader>,
    settings: Arc<dyn SettingsRepository>,
    secrets: Arc<dyn SecretStore>,
    system: Arc<dyn SystemInfo>,
    calendar: Arc<dyn FireCalendar>,
}

/// Where a report went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReportDelivery {
    pub notified: bool,
    pub emailed: bool,
    pub webhook: bool,
    /// Channels that failed, with the reason.
    pub errors: Vec<String>,
}

impl ReportService {
    #[must_use]
    pub fn new(ctx: &AppContext, daily: &DailyContext) -> Self {
        Self {
            daily: daily.clone(),
            schematic: ctx.schematic.clone(),
            settings: ctx.settings.clone(),
            secrets: ctx.secrets.clone(),
            system: ctx.system.clone(),
            calendar: ctx.calendar.clone(),
        }
    }

    /// The report of `[from, to)`.
    pub async fn build(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<WeeklyReport, AppError> {
        let resources = self.schematic.resources().await?;
        let servers = self.schematic.servers().await?;
        let runs = self.daily.reader.runs_between(from, to).await?;
        let mut periods = BTreeMap::new();
        for r in &resources {
            let next = self.calendar.upcoming(&r.schedule, to, 2);
            if let [a, b] = next.as_slice() {
                periods.insert(r.plan_id, *b - *a);
            }
        }
        let stored_now = self.daily.reader.stored_bytes_at(to).await?;
        let stored_before = self.daily.reader.stored_bytes_at(from).await?;
        let space = self.daily.reader.space().await?;
        let alerts = self.daily.reader.open_alerts().await?;
        let verification = self.daily.reader.verification_between(from, to).await?;
        let drills = self.daily.reader.drills_between(from, to).await?;
        Ok(build_report(&ReportInputs {
            from,
            to,
            host: self.system.host_name(),
            resources: &resources,
            servers: &servers,
            runs: &runs,
            periods: &periods,
            stored_now,
            stored_before,
            space: &space,
            alerts: &alerts,
            verification,
            drills,
        }))
    }

    /// Sends `report` through the channels of `schedule` (a test send can force them).
    pub async fn send(&self, report: &WeeklyReport, schedule: &ReportSchedule) -> ReportDelivery {
        let mut delivery = ReportDelivery::default();
        let notification = Notification {
            kind: NotificationKind::Report,
            level: if report.all_good() {
                NotificationLevel::Info
            } else {
                NotificationLevel::Warn
            },
            title: report_subject(report),
            body: report_summary(report),
            target: Some(NotificationTarget::Settings),
            count: 1,
            occurred_at: report.to,
        };
        if schedule.notify {
            match self.daily.notifier.notify(&notification).await {
                Ok(()) => delivery.notified = true,
                Err(e) => delivery.errors.push(format!("notification: {e}")),
            }
        }
        if schedule.email {
            match self.email(report).await {
                Ok(()) => delivery.emailed = true,
                Err(e) => delivery.errors.push(format!("email: {e}")),
            }
        }
        if schedule.webhook {
            match self.webhook(&notification).await {
                Ok(()) => delivery.webhook = true,
                Err(e) => delivery.errors.push(format!("webhook: {e}")),
            }
        }
        for error in &delivery.errors {
            tracing::warn!(error = %error, "report channel failed");
        }
        delivery
    }

    async fn email(&self, report: &WeeklyReport) -> Result<(), String> {
        let settings = self
            .daily
            .store
            .settings()
            .await
            .map_err(|e| e.to_string())?;
        let server = settings.email.ok_or("not configured")?;
        let host = self.system.host_name();
        let config = smtp_config(&server, &*self.secrets, helo_name(&host))
            .await
            .map_err(|e| e.to_string())?;
        let message = EmailMessage {
            to: server.to.clone(),
            subject: report_subject(report),
            text: render_text(report),
            html: Some(render_html(report)),
        };
        self.daily
            .email
            .send(&config, &message)
            .await
            .map_err(|e| e.to_string())
    }

    async fn webhook(&self, notification: &Notification) -> Result<(), String> {
        let settings = self.settings.get().await.map_err(|e| e.to_string())?;
        let reference = settings.webhook.ok_or("not configured")?;
        let url: SecretString = self
            .secrets
            .get(&reference)
            .await
            .map_err(|e| e.to_string())?;
        let message = WebhookMessage {
            host: self.system.host_name(),
            notification: notification.clone(),
            test: false,
        };
        self.daily
            .webhook
            .post(&url, &message)
            .await
            .map(drop)
            .map_err(|e| e.to_string())
    }
}
