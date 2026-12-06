//! `GetWeeklyReport` and `ExportReportHtml`: the report of a period (the last one of the
//! schedule by default), to view in Registro or to export as a page.

use std::sync::Arc;

use arka_time::Timestamp;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::daily::DailyContext;
use crate::daily::dto::{
    ReportAlertDto, ReportDrillFailureDto, ReportDrillsDto, ReportFailureDto, ReportHtmlDto,
    ReportRunsDto, ReportSpaceDto, ReportStaleDto, ReportStorageDto, ReportVerificationDto,
    WeeklyReportDto,
};
use crate::daily::ports::DailyStore;
use crate::daily::report::{WeeklyReport, render_html, report_period};
use crate::daily::report_service::ReportService;
use crate::dto::timestamp;
use crate::error::AppError;
use crate::ports::Clock;
use crate::support::parse_time;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetWeeklyReport {
    /// RFC 3339; absent: the last period of the schedule, ending now.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub from: Option<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub to: Option<String>,
}

impl Query for GetWeeklyReport {
    type Output = WeeklyReportDto;
    const NAME: &'static str = "GetWeeklyReport";
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ExportReportHtml {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub from: Option<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub to: Option<String>,
}

impl Query for ExportReportHtml {
    type Output = ReportHtmlDto;
    const NAME: &'static str = "ExportReportHtml";
}

#[must_use]
pub fn report_dto(r: &WeeklyReport) -> WeeklyReportDto {
    WeeklyReportDto {
        from: timestamp(r.from),
        to: timestamp(r.to),
        host: r.host.clone(),
        plans: r.plans,
        all_good: r.all_good(),
        runs: ReportRunsDto {
            succeeded: r.runs.succeeded,
            warnings: r.runs.warnings,
            failed: r.runs.failed,
            cancelled: r.runs.cancelled,
            stored_bytes: r.runs.stored_bytes,
        },
        failures: r
            .failures
            .iter()
            .map(|f| ReportFailureDto {
                plan_id: f.plan_id.to_string(),
                plan_name: f.plan_name.clone(),
                server_name: f.server_name.clone(),
                failures: f.failures,
                last_at: timestamp(f.last_at),
            })
            .collect(),
        stale: r
            .stale
            .iter()
            .map(|s| ReportStaleDto {
                plan_id: s.plan_id.to_string(),
                plan_name: s.plan_name.clone(),
                server_name: s.server_name.clone(),
                last_success_at: s.last_success.map(timestamp),
                every_secs: u64::try_from(s.every.as_secs()).unwrap_or(0),
            })
            .collect(),
        storage: r
            .storage
            .iter()
            .map(|s| ReportStorageDto {
                name: s.name.clone(),
                used_bytes: s.used_bytes,
                growth_bytes: s.growth_bytes,
                free_bytes: s.free_bytes,
                total_bytes: s.total_bytes,
                level: s.level.clone(),
            })
            .collect(),
        low_space: r
            .low_space
            .iter()
            .map(|s| ReportSpaceDto {
                subject: s.subject.clone(),
                path: s.path.clone(),
                free_bytes: s.free_bytes,
                total_bytes: s.total_bytes,
                level: s.level.clone(),
            })
            .collect(),
        alerts: r
            .alerts
            .iter()
            .map(|a| ReportAlertDto {
                title: a.title.clone(),
                severity: a.severity.as_str().to_owned(),
                count: a.count,
            })
            .collect(),
        verification: ReportVerificationDto {
            passes: r.verification.passes,
            damaged: r.verification.damaged,
            damaged_now: r.verification.damaged_now,
        },
        drills: ReportDrillsDto {
            passed: r.drills.passed,
            failed: r.drills.failed,
            skipped: r.drills.skipped,
            reduced: r.drills.reduced,
            failures: r
                .drills
                .failures
                .iter()
                .map(|f| ReportDrillFailureDto {
                    plan_id: f.plan_id.to_string(),
                    plan_name: f.plan_name.clone(),
                    server_name: f.server_name.clone(),
                    version_created_at: timestamp(f.version_created_at),
                    reason: f.reason.clone(),
                    at: timestamp(f.at),
                })
                .collect(),
        },
    }
}

/// The period asked for, or the last one of the schedule.
async fn period(
    store: &dyn DailyStore,
    clock: &dyn Clock,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<(Timestamp, Timestamp), AppError> {
    let to = parse_time("to", to)?.unwrap_or_else(|| clock.now());
    let from = match parse_time("from", from)? {
        Some(from) => from,
        None => report_period(store.settings().await?.report.frequency, to).0,
    };
    if from >= to {
        return Err(AppError::Validation(
            arka_domain::DomainError::InvalidValue {
                field: "from",
                reason: "must be before 'to'".into(),
            },
        ));
    }
    Ok((from, to))
}

pub struct GetWeeklyReportHandler {
    service: ReportService,
    store: Arc<dyn DailyStore>,
    clock: Arc<dyn Clock>,
}

impl GetWeeklyReportHandler {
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
impl QueryHandler<GetWeeklyReport> for GetWeeklyReportHandler {
    async fn handle(&self, q: GetWeeklyReport) -> Result<WeeklyReportDto, AppError> {
        let (from, to) = period(
            &*self.store,
            &*self.clock,
            q.from.as_deref(),
            q.to.as_deref(),
        )
        .await?;
        Ok(report_dto(&self.service.build(from, to).await?))
    }
}

pub struct ExportReportHtmlHandler {
    inner: GetWeeklyReportHandler,
}

impl ExportReportHtmlHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, daily: &DailyContext) -> Self {
        Self {
            inner: GetWeeklyReportHandler::new(ctx, daily),
        }
    }
}

#[async_trait]
impl QueryHandler<ExportReportHtml> for ExportReportHtmlHandler {
    async fn handle(&self, q: ExportReportHtml) -> Result<ReportHtmlDto, AppError> {
        let i = &self.inner;
        let (from, to) = period(&*i.store, &*i.clock, q.from.as_deref(), q.to.as_deref()).await?;
        let report = i.service.build(from, to).await?;
        Ok(ReportHtmlDto {
            html: render_html(&report),
            file_name: format!(
                "arka-informe-{}.html",
                to.to_zoned_datetime(arka_time::TimeZone::system())
                    .strftime("%Y-%m-%d")
            ),
        })
    }
}
