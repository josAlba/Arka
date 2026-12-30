//! [`DailyReader`] in SQL over `runs`, `versions`, `rm_alerts`, `rm_space`, `rm_servers` and
//! `activity` (the report and the calendar, SDD §10.14, §14.16).

use std::collections::HashMap;
use std::time::Duration;

use arka_application::daily::ports::{
    DailyReader, OpenAlert, RunSpan, SpaceSample, SpanOutcome, VerificationSummary,
};
use arka_application::ports::RepoError;
use arka_domain::ops::{AlertKind, Severity};
use arka_domain::shared::PlanId;
use arka_time::Timestamp;
use async_trait::async_trait;

use crate::persistence::Database;
use crate::persistence::codec::{db_err, parse_opt_ts, parse_ts, ts};
use crate::persistence::tx::read;

/// SQLite [`DailyReader`].
#[derive(Debug, Clone)]
pub struct SqliteDailyReader {
    db: Database,
}

impl SqliteDailyReader {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

#[derive(sqlx::FromRow)]
struct RunRow {
    id: String,
    plan_id: String,
    server_id: String,
    state: String,
    started_at: String,
    finished_at: Option<String>,
    stored_size: Option<i64>,
    warnings: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct DurationRow {
    plan_id: String,
    started_at: String,
    finished_at: String,
}

#[derive(sqlx::FromRow)]
struct AlertRow {
    kind: String,
    severity: String,
    params_json: String,
    count: i64,
    first_at: String,
}

#[derive(sqlx::FromRow)]
struct SpaceRow {
    subject_kind: String,
    subject_id: String,
    path: String,
    free: Option<i64>,
    total: Option<i64>,
    level: String,
    server_name: Option<String>,
}

fn parse<T: std::str::FromStr>(raw: &str, what: &str) -> Result<T, RepoError> {
    raw.parse()
        .map_err(|_| RepoError::Backend(format!("{what} '{raw}'")))
}

fn bytes(n: Option<i64>) -> Option<u64> {
    n.and_then(|n| u64::try_from(n).ok())
}

fn alert_kind(raw: &str) -> Option<AlertKind> {
    AlertKind::ALL.into_iter().find(|k| k.as_str() == raw)
}

fn severity(raw: &str) -> Severity {
    Severity::ALL
        .into_iter()
        .find(|s| s.as_str() == raw)
        .unwrap_or(Severity::Warning)
}

#[async_trait]
impl DailyReader for SqliteDailyReader {
    async fn runs_between(
        &self,
        from: Timestamp,
        to: Timestamp,
    ) -> Result<Vec<RunSpan>, RepoError> {
        let (from, to) = (ts(from), ts(to));
        let rows: Vec<RunRow> = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as::<_, RunRow>(
                    "SELECT r.id, r.plan_id, r.server_id, r.state, r.started_at, r.finished_at,
                            v.stored_size, v.warnings
                       FROM runs r LEFT JOIN versions v ON v.id = r.version_id
                      WHERE r.started_at IS NOT NULL AND r.state <> 'skipped'
                        AND r.started_at < ?
                        AND (r.finished_at IS NULL OR r.finished_at >= ?)
                      ORDER BY r.started_at",
                )
                .bind(to)
                .bind(from)
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        rows.into_iter()
            .map(|r| {
                let outcome = match r.state.as_str() {
                    "succeeded" if r.warnings.unwrap_or(0) > 0 => SpanOutcome::Warning,
                    "succeeded" => SpanOutcome::Succeeded,
                    "failed" => SpanOutcome::Failed,
                    "cancelled" => SpanOutcome::Cancelled,
                    _ => SpanOutcome::Running,
                };
                Ok(RunSpan {
                    run_id: parse(&r.id, "run id")?,
                    plan_id: parse(&r.plan_id, "plan id")?,
                    server_id: parse(&r.server_id, "server id")?,
                    started_at: parse_ts(&r.started_at)?,
                    finished_at: parse_opt_ts(r.finished_at.as_deref())?,
                    outcome,
                    stored_bytes: bytes(r.stored_size),
                })
            })
            .collect()
    }

    async fn average_durations(&self, last: u32) -> Result<HashMap<PlanId, Duration>, RepoError> {
        let rows: Vec<DurationRow> = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as::<_, DurationRow>(
                    "SELECT plan_id, started_at, finished_at FROM (
                        SELECT plan_id, started_at, finished_at,
                               ROW_NUMBER() OVER (PARTITION BY plan_id ORDER BY finished_at DESC) AS n
                          FROM runs
                         WHERE state = 'succeeded' AND started_at IS NOT NULL
                           AND finished_at IS NOT NULL)
                      WHERE n <= ?",
                )
                .bind(i64::from(last))
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        let mut sums: HashMap<PlanId, (Duration, u32)> = HashMap::new();
        for r in rows {
            let plan: PlanId = parse(&r.plan_id, "plan id")?;
            let span =
                arka_time::std_from_signed(parse_ts(&r.finished_at)? - parse_ts(&r.started_at)?)
                    .unwrap_or_default();
            let entry = sums.entry(plan).or_default();
            entry.0 += span;
            entry.1 += 1;
        }
        Ok(sums
            .into_iter()
            .map(|(plan, (total, n))| (plan, total / n.max(1)))
            .collect())
    }

    async fn stored_bytes_at(&self, at: Timestamp) -> Result<u64, RepoError> {
        let at = ts(at);
        let sum: i64 = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_scalar(
                    "SELECT COALESCE(SUM(stored_size), 0) FROM versions
                      WHERE created_at <= ?1 AND (deleted_at IS NULL OR deleted_at > ?1)",
                )
                .bind(at)
                .fetch_one(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        Ok(u64::try_from(sum).unwrap_or(0))
    }

    async fn open_alerts(&self) -> Result<Vec<OpenAlert>, RepoError> {
        let rows: Vec<AlertRow> = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as::<_, AlertRow>(
                    "SELECT kind, severity, params_json, count, first_at FROM rm_alerts
                      WHERE state = 'open' ORDER BY last_at DESC LIMIT 50",
                )
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let Some(kind) = alert_kind(&r.kind) else {
                continue;
            };
            let params: HashMap<String, String> =
                serde_json::from_str(&r.params_json).unwrap_or_default();
            let subject = ["planName", "serverName", "containerName", "path"]
                .iter()
                .find_map(|k| params.get(*k).filter(|v| !v.is_empty()).cloned())
                .unwrap_or_default();
            out.push(OpenAlert {
                kind,
                severity: severity(&r.severity),
                subject,
                count: u32::try_from(r.count).unwrap_or(1),
                first_at: parse_ts(&r.first_at)?,
            });
        }
        Ok(out)
    }

    async fn space(&self) -> Result<Vec<SpaceSample>, RepoError> {
        let rows: Vec<SpaceRow> = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as::<_, SpaceRow>(
                    "SELECT s.subject_kind, s.subject_id, s.path, s.free, s.total, s.level,
                            r.name AS server_name
                       FROM rm_space s
                       LEFT JOIN rm_servers r
                         ON s.subject_kind = 'server' AND r.id = s.subject_id
                      ORDER BY s.subject_kind, s.subject_id, s.position",
                )
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let storage = r.subject_kind != "server";
                let subject = match r.subject_kind.as_str() {
                    "thisMac" => arka_application::format::THIS_COMPUTER.to_owned(),
                    "server" => r.server_name.unwrap_or(r.subject_id),
                    _ => r.subject_id,
                };
                SpaceSample {
                    subject,
                    path: r.path,
                    free_bytes: bytes(r.free),
                    total_bytes: bytes(r.total),
                    level: r.level,
                    storage,
                }
            })
            .collect())
    }

    async fn verification_between(
        &self,
        from: Timestamp,
        to: Timestamp,
    ) -> Result<VerificationSummary, RepoError> {
        let (from, to) = (ts(from), ts(to));
        let (passes, damaged, now): (i64, i64, i64) = read(&self.db, move |c| {
            Box::pin(async move {
                let passes: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM activity
                      WHERE message_key = 'verification.pass' AND ts >= ? AND ts < ?",
                )
                .bind(&from)
                .bind(&to)
                .fetch_one(&mut *c)
                .await
                .map_err(db_err)?;
                let damaged: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM activity
                      WHERE message_key IN ('version.corrupt', 'version.missing')
                        AND ts >= ? AND ts < ?",
                )
                .bind(&from)
                .bind(&to)
                .fetch_one(&mut *c)
                .await
                .map_err(db_err)?;
                let now: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM versions WHERE status IN ('corrupt', 'missing')",
                )
                .fetch_one(&mut *c)
                .await
                .map_err(db_err)?;
                Ok((passes, damaged, now))
            })
        })
        .await?;
        let n = |v: i64| u32::try_from(v).unwrap_or(0);
        Ok(VerificationSummary {
            passes: n(passes),
            damaged: n(damaged),
            damaged_now: n(now),
        })
    }

    /// the restore drills of the period (`rm_drills`).
    async fn drills_between(
        &self,
        from: Timestamp,
        to: Timestamp,
    ) -> Result<arka_application::daily::ports::DrillReportSummary, RepoError> {
        crate::drill::drills_between(&self.db, from, to).await
    }
}
