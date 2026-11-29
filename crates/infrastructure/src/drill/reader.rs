//! `rm_drills`: the projector of `VersionDrilled` and its readers (the history, the last
//! drill of each version for the Registro, and the drills of a period for the report).

use std::collections::HashMap;

use arka_application::daily::ports::{DrillFailureLine, DrillReportSummary};
use arka_application::drill::dto::{DrillDto, VersionDrillDto};
use arka_application::drill::ports::{DrillFilter, DrillReader};
use arka_application::dto::{Page, timestamp};
use arka_application::ports::{PageRequest, RepoError};
use arka_application::projections::Projector;
use arka_domain::DomainEvent;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{QueryBuilder, Sqlite, SqliteConnection};

use crate::persistence::codec::{db_err, from_json, int, parse, parse_ts, to_json, ts, uint};
use crate::persistence::tx::{read, write};
use crate::persistence::{Database, RebuildableProjector};

const NAME: &str = "drills";

/// Projects `VersionDrilled` into `rm_drills` (idempotent: one row per drill).
#[derive(Debug, Clone)]
pub struct DrillProjector {
    db: Database,
}

impl DrillProjector {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

#[async_trait]
impl Projector for DrillProjector {
    fn name(&self) -> &'static str {
        NAME
    }

    async fn handle(&self, event: &DomainEvent) -> Result<(), RepoError> {
        let DomainEvent::VersionDrilled {
            drill_id,
            version_id,
            version_created_at,
            plan_id,
            server_id,
            trigger,
            method,
            outcome,
            checked,
            total,
            reduced,
            duration_ms,
            occurred_at,
        } = event
        else {
            return Ok(());
        };
        let started = *occurred_at
            - chrono::TimeDelta::milliseconds(i64::try_from(*duration_ms).unwrap_or(0));
        let findings = match outcome {
            arka_domain::drill::DrillOutcome::Failed { reason } => vec![reason.clone()],
            _ => Vec::new(),
        };
        let row = (
            drill_id.to_string(),
            version_id.to_string(),
            plan_id.to_string(),
            server_id.to_string(),
            ts(*version_created_at),
            trigger.as_str(),
            method.as_str(),
            outcome.kind(),
            outcome.detail(),
            int(*checked)?,
            int(*total)?,
            *reduced,
            to_json(&findings)?,
            ts(started),
            ts(*occurred_at),
            int(*duration_ms)?,
        );
        write(&self.db, move |c| {
            Box::pin(async move {
                // The write table keeps every finding; the event only the reason.
                let stored: Option<String> =
                    sqlx::query_scalar("SELECT findings_json FROM drills WHERE id = ?")
                        .bind(&row.0)
                        .fetch_optional(&mut *c)
                        .await
                        .map_err(db_err)?;
                sqlx::query(
                    "INSERT INTO rm_drills (id, version_id, plan_id, server_id, plan_name,
                        server_name, version_created_at, trigger, method, outcome, reason,
                        checked, total, reduced, findings_json, started_at, finished_at,
                        duration_ms)
                     VALUES (?, ?, ?, ?,
                        COALESCE((SELECT name FROM plans WHERE id = ?),
                                 (SELECT plan_name FROM rm_versions WHERE id = ?), ''),
                        COALESCE((SELECT name FROM servers WHERE id = ?),
                                 (SELECT server_name FROM rm_versions WHERE id = ?), ''),
                        ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                     ON CONFLICT (id) DO NOTHING",
                )
                .bind(&row.0)
                .bind(&row.1)
                .bind(&row.2)
                .bind(&row.3)
                .bind(&row.2)
                .bind(&row.1)
                .bind(&row.3)
                .bind(&row.1)
                .bind(&row.4)
                .bind(row.5)
                .bind(row.6)
                .bind(row.7)
                .bind(&row.8)
                .bind(row.9)
                .bind(row.10)
                .bind(row.11)
                .bind(stored.unwrap_or(row.12))
                .bind(&row.13)
                .bind(&row.14)
                .bind(row.15)
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }
}

#[async_trait]
impl RebuildableProjector for DrillProjector {
    async fn reset(&self) -> Result<(), RepoError> {
        write(&self.db, |c| {
            Box::pin(async move {
                sqlx::query("DELETE FROM rm_drills")
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }
}

const COLUMNS: &str = "id, version_id, plan_id, plan_name, server_name, trigger, method, outcome,
                       reason, checked, total, reduced, findings_json, started_at, finished_at,
                       duration_ms";

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    version_id: String,
    plan_id: String,
    plan_name: String,
    server_name: String,
    trigger: String,
    method: String,
    outcome: String,
    reason: Option<String>,
    checked: i64,
    total: i64,
    reduced: bool,
    findings_json: String,
    started_at: String,
    finished_at: String,
    duration_ms: i64,
}

impl Row {
    fn into_dto(self) -> Result<DrillDto, RepoError> {
        Ok(DrillDto {
            id: self.id,
            version_id: self.version_id,
            plan_id: self.plan_id,
            plan_name: self.plan_name,
            server_name: self.server_name,
            trigger: self.trigger,
            method: self.method,
            outcome: self.outcome,
            reason: self.reason,
            checked: uint(self.checked)?,
            total: uint(self.total)?,
            reduced: self.reduced,
            findings: from_json(&self.findings_json)?,
            started_at: timestamp(parse_ts(&self.started_at)?),
            finished_at: timestamp(parse_ts(&self.finished_at)?),
            duration_ms: uint(self.duration_ms)?,
        })
    }
}

/// Reads `rm_drills`.
#[derive(Debug, Clone)]
pub struct SqliteDrillReader {
    db: Database,
}

impl SqliteDrillReader {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

fn push_filter(qb: &mut QueryBuilder<'_, Sqlite>, filter: &DrillFilter) {
    qb.push(" WHERE 1 = 1");
    if let Some(plan) = filter.plan {
        qb.push(" AND plan_id = ").push_bind(plan.to_string());
    }
    if let Some(version) = filter.version {
        qb.push(" AND version_id = ").push_bind(version.to_string());
    }
}

#[async_trait]
impl DrillReader for SqliteDrillReader {
    async fn list(
        &self,
        filter: &DrillFilter,
        page: PageRequest,
    ) -> Result<Page<DrillDto>, RepoError> {
        let filter = filter.clone();
        let (total, rows) = read(&self.db, move |c| {
            Box::pin(async move {
                let mut count = QueryBuilder::<Sqlite>::new("SELECT COUNT(*) FROM rm_drills");
                push_filter(&mut count, &filter);
                let total: i64 = count
                    .build_query_scalar()
                    .fetch_one(&mut *c)
                    .await
                    .map_err(db_err)?;
                let mut select =
                    QueryBuilder::<Sqlite>::new(format!("SELECT {COLUMNS} FROM rm_drills"));
                push_filter(&mut select, &filter);
                select
                    .push(" ORDER BY finished_at DESC, id DESC LIMIT ")
                    .push_bind(i64::from(page.page_size))
                    .push(" OFFSET ")
                    .push_bind(i64::try_from(page.offset()).unwrap_or(i64::MAX));
                let rows: Vec<Row> = select
                    .build_query_as()
                    .fetch_all(&mut *c)
                    .await
                    .map_err(db_err)?;
                Ok((total, rows))
            })
        })
        .await?;
        Ok(Page {
            items: rows
                .into_iter()
                .map(Row::into_dto)
                .collect::<Result<_, _>>()?,
            total: uint(total)?,
            page: page.page,
            page_size: page.page_size,
        })
    }
}

/// The last drill of each of `versions` (the Registro shows it on the row).
pub(crate) async fn latest_by_version(
    c: &mut SqliteConnection,
    versions: &[String],
) -> Result<HashMap<String, VersionDrillDto>, RepoError> {
    if versions.is_empty() {
        return Ok(HashMap::new());
    }
    let mut qb = QueryBuilder::<Sqlite>::new(
        "SELECT d.id, d.version_id, d.outcome, d.reason, d.method, d.reduced, d.checked,
                d.total, d.finished_at
         FROM rm_drills d
         WHERE d.id = (SELECT x.id FROM rm_drills x WHERE x.version_id = d.version_id
                       ORDER BY x.finished_at DESC, x.id DESC LIMIT 1)
           AND d.version_id IN (",
    );
    let mut list = qb.separated(", ");
    for v in versions {
        list.push_bind(v.clone());
    }
    qb.push(")");
    type Latest = (
        String,
        String,
        String,
        Option<String>,
        String,
        bool,
        i64,
        i64,
        String,
    );
    let rows: Vec<Latest> = qb
        .build_query_as()
        .fetch_all(&mut *c)
        .await
        .map_err(db_err)?;
    rows.into_iter()
        .map(
            |(id, version, outcome, reason, method, reduced, checked, total, finished_at)| {
                Ok((
                    version,
                    VersionDrillDto {
                        drill_id: id,
                        outcome,
                        reason,
                        method,
                        reduced,
                        checked: uint(checked)?,
                        total: uint(total)?,
                        finished_at: timestamp(parse_ts(&finished_at)?),
                    },
                ))
            },
        )
        .collect()
}

/// A row of `rm_drills` for the report: plan id, plan, server, outcome, reason,
/// reduced check, version date and end.
type ReportRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    bool,
    String,
    String,
);

/// The drills that ended in `[from, to)` (the periodic report, SDD §10.14).
pub(crate) async fn drills_between(
    db: &Database,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<DrillReportSummary, RepoError> {
    let (from, to) = (ts(from), ts(to));
    let rows: Vec<ReportRow> = read(db, move |c| {
        Box::pin(async move {
            sqlx::query_as(
                "SELECT plan_id, plan_name, server_name, outcome, reason, reduced,
                            version_created_at, finished_at
                     FROM rm_drills WHERE finished_at >= ? AND finished_at < ?
                     ORDER BY finished_at",
            )
            .bind(from)
            .bind(to)
            .fetch_all(&mut *c)
            .await
            .map_err(db_err)
        })
    })
    .await?;
    let mut out = DrillReportSummary::default();
    for (plan, plan_name, server_name, outcome, reason, reduced, created, finished) in rows {
        match outcome.as_str() {
            "passed" => {
                out.passed += 1;
                if reduced {
                    out.reduced += 1;
                }
            }
            "failed" => {
                out.failed += 1;
                out.failures.push(DrillFailureLine {
                    plan_id: parse(&plan)?,
                    plan_name,
                    server_name,
                    version_created_at: parse_ts(&created)?,
                    reason: reason.unwrap_or_default(),
                    at: parse_ts(&finished)?,
                });
            }
            _ => out.skipped += 1,
        }
    }
    Ok(out)
}
