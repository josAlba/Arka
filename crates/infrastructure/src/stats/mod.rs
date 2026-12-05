//! The read models of the charts (SDD §9.3, §13): `rm_plan_stats` and `rm_storage_history`
//! ([`StatsProjector`]) and their reader ([`SqliteStatsReader`]).
//!
//! The projector refreshes rows **from the write tables** when an event names a run or a
//! version (`runs`, `run_phases`, `versions`, `version_copies` are never hard-deleted), so
//! applying an event twice, or replaying the whole outbox, gives the same rows.

use std::collections::BTreeMap;

use arka_application::ports::RepoError;
use arka_application::projections::Projector;
use arka_application::stats::ports::{PlanRunRow, RunEnd, StatsReader, StoredCopyRow};
use arka_domain::DomainEvent;
use arka_domain::execution::RunPhase;
use arka_domain::shared::{DestinationId, PlanId, RunId, VersionId};
use arka_domain::storage::StorageEvent;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::SqliteConnection;

use crate::persistence::codec::{db_err, from_json, parse, parse_opt_ts, parse_ts, to_json, ts};
use crate::persistence::tx::{read, write};
use crate::persistence::{Database, RebuildableProjector};

const NAME: &str = "stats";

/// See the module docs.
#[derive(Debug, Clone)]
pub struct StatsProjector {
    db: Database,
}

impl StatsProjector {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

/// What an event names.
enum Target {
    Run(RunId),
    Version(VersionId),
}

fn target(event: &DomainEvent) -> Option<Target> {
    use DomainEvent as E;
    Some(match event {
        E::RunSucceeded { run_id, .. }
        | E::RunFailed { run_id, .. }
        | E::RunCancelled { run_id, .. } => Target::Run(*run_id),
        E::VersionRecorded { version_id, .. } | E::VersionDeleted { version_id, .. } => {
            Target::Version(*version_id)
        }
        E::Storage(
            StorageEvent::VersionCopyStored { version_id, .. }
            | StorageEvent::VersionCopyDeleted { version_id, .. },
        ) => Target::Version(*version_id),
        _ => return None,
    })
}

#[derive(sqlx::FromRow)]
struct RunRow {
    plan_id: String,
    server_id: String,
    state: String,
    trigger: String,
    version_id: Option<String>,
    started_at: Option<String>,
    queued_at: String,
    finished_at: Option<String>,
}

#[derive(sqlx::FromRow)]
struct PhaseRow {
    phase: String,
    started_at: String,
    finished_at: Option<String>,
}

fn millis(from: DateTime<Utc>, to: DateTime<Utc>) -> u64 {
    u64::try_from((to - from).num_milliseconds()).unwrap_or(0)
}

/// Time per phase (every attempt), in pipeline order.
fn phase_totals(rows: &[PhaseRow]) -> Result<Vec<(String, u64)>, RepoError> {
    let mut totals: BTreeMap<usize, (String, u64)> = BTreeMap::new();
    for row in rows {
        let Some(end) = parse_opt_ts(row.finished_at.as_deref())? else {
            continue;
        };
        let ms = millis(parse_ts(&row.started_at)?, end);
        let order = RunPhase::ALL
            .iter()
            .position(|p| p.as_str() == row.phase)
            .unwrap_or(usize::MAX);
        let entry = totals
            .entry(order)
            .or_insert_with(|| (row.phase.clone(), 0));
        entry.1 = entry.1.saturating_add(ms);
    }
    Ok(totals.into_values().collect())
}

async fn refresh_run(c: &mut SqliteConnection, run: &str) -> Result<(), RepoError> {
    let row: Option<RunRow> = sqlx::query_as(
        "SELECT plan_id, server_id, state, trigger, version_id, started_at, queued_at, finished_at
         FROM runs WHERE id = ?",
    )
    .bind(run)
    .fetch_optional(&mut *c)
    .await
    .map_err(db_err)?;
    let Some(row) = row else {
        return Ok(());
    };
    let outcome = match row.state.as_str() {
        "succeeded" => RunEnd::Succeeded,
        "failed" => RunEnd::Failed,
        "cancelled" => RunEnd::Cancelled,
        // Not finished (or skipped): nothing to chart.
        _ => return Ok(()),
    };
    let Some(finished) = row.finished_at else {
        return Ok(());
    };
    let start = parse_ts(row.started_at.as_deref().unwrap_or(&row.queued_at))?;
    let duration = millis(start, parse_ts(&finished)?);
    let phases: Vec<PhaseRow> = sqlx::query_as(
        "SELECT phase, started_at, finished_at FROM run_phases WHERE run_id = ? ORDER BY idx",
    )
    .bind(run)
    .fetch_all(&mut *c)
    .await
    .map_err(db_err)?;
    let phases = phase_totals(&phases)?;
    let version: Option<(i64, i64, i64)> = match &row.version_id {
        Some(id) => {
            sqlx::query_as("SELECT original_size, stored_size, warnings FROM versions WHERE id = ?")
                .bind(id)
                .fetch_optional(&mut *c)
                .await
                .map_err(db_err)?
        }
        None => None,
    };
    sqlx::query(
        "INSERT INTO rm_plan_stats
            (run_id, plan_id, server_id, finished_at, outcome, trigger, duration_ms, phases_json,
             version_id, original_bytes, stored_bytes, warnings)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(run_id) DO UPDATE SET
            finished_at = excluded.finished_at, outcome = excluded.outcome,
            duration_ms = excluded.duration_ms, phases_json = excluded.phases_json,
            version_id = excluded.version_id, original_bytes = excluded.original_bytes,
            stored_bytes = excluded.stored_bytes, warnings = excluded.warnings",
    )
    .bind(run)
    .bind(&row.plan_id)
    .bind(&row.server_id)
    .bind(&finished)
    .bind(outcome.as_str())
    .bind(&row.trigger)
    .bind(i64::try_from(duration).unwrap_or(i64::MAX))
    .bind(to_json(&phases)?)
    .bind(&row.version_id)
    .bind(version.map(|v| v.0))
    .bind(version.map(|v| v.1))
    .bind(version.map_or(0, |v| v.2))
    .execute(&mut *c)
    .await
    .map_err(db_err)?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct CopyRow {
    destination_id: String,
    stored_size: Option<i64>,
    stored_at: Option<String>,
    deleted_at: Option<String>,
    state: String,
}

async fn refresh_version(c: &mut SqliteConnection, version: &str) -> Result<(), RepoError> {
    let owner: Option<(String, String, i64, String, Option<String>, String)> = sqlx::query_as(
        "SELECT plan_id, server_id, stored_size, created_at, deleted_at, status
         FROM versions WHERE id = ?",
    )
    .bind(version)
    .fetch_optional(&mut *c)
    .await
    .map_err(db_err)?;
    let Some((plan_id, server_id, size, created_at, deleted_at, status)) = owner else {
        return Ok(());
    };
    let copies: Vec<CopyRow> = sqlx::query_as(
        "SELECT destination_id, stored_size, stored_at, deleted_at, state
         FROM version_copies WHERE version_id = ?",
    )
    .bind(version)
    .fetch_all(&mut *c)
    .await
    .map_err(db_err)?;
    // A version recorded without copies (older paths) lives in *Este Mac*.
    let copies = if copies.is_empty() {
        vec![CopyRow {
            destination_id: arka_domain::storage::THIS_MAC_DESTINATION.to_string(),
            stored_size: Some(size),
            stored_at: Some(created_at),
            deleted_at: deleted_at.clone(),
            state: status,
        }]
    } else {
        copies
    };
    for copy in copies {
        // Never stored there (pending or failed): not part of its history.
        let Some(stored_at) = copy.stored_at else {
            continue;
        };
        let deleted = copy.deleted_at.or_else(|| {
            (copy.state == "deleted")
                .then(|| deleted_at.clone())
                .flatten()
        });
        sqlx::query(
            "INSERT INTO rm_storage_history
                (destination_id, version_id, plan_id, server_id, bytes, stored_at, deleted_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(destination_id, version_id) DO UPDATE SET
                bytes = excluded.bytes, stored_at = excluded.stored_at,
                deleted_at = excluded.deleted_at",
        )
        .bind(&copy.destination_id)
        .bind(version)
        .bind(&plan_id)
        .bind(&server_id)
        .bind(copy.stored_size.unwrap_or(size))
        .bind(stored_at)
        .bind(deleted)
        .execute(&mut *c)
        .await
        .map_err(db_err)?;
    }
    Ok(())
}

#[async_trait]
impl Projector for StatsProjector {
    fn name(&self) -> &'static str {
        NAME
    }

    async fn handle(&self, event: &DomainEvent) -> Result<(), RepoError> {
        let Some(target) = target(event) else {
            return Ok(());
        };
        write(&self.db, move |c| {
            Box::pin(async move {
                match target {
                    Target::Run(run) => refresh_run(c, &run.to_string()).await,
                    Target::Version(version) => refresh_version(c, &version.to_string()).await,
                }
            })
        })
        .await
    }
}

#[async_trait]
impl RebuildableProjector for StatsProjector {
    async fn reset(&self) -> Result<(), RepoError> {
        write(&self.db, |c| {
            Box::pin(async move {
                for table in ["rm_plan_stats", "rm_storage_history"] {
                    sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table}")))
                        .execute(&mut *c)
                        .await
                        .map_err(db_err)?;
                }
                Ok(())
            })
        })
        .await
    }
}

/// [`StatsReader`] over `rm_plan_stats` and `rm_storage_history`.
#[derive(Debug, Clone)]
pub struct SqliteStatsReader {
    db: Database,
}

impl SqliteStatsReader {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

#[derive(sqlx::FromRow)]
struct StatsRow {
    run_id: String,
    plan_id: String,
    server_id: String,
    finished_at: String,
    outcome: String,
    trigger: String,
    duration_ms: i64,
    phases_json: String,
    original_bytes: Option<i64>,
    stored_bytes: Option<i64>,
    warnings: i64,
}

#[derive(sqlx::FromRow)]
struct HistoryRow {
    destination_id: String,
    version_id: String,
    plan_id: String,
    server_id: String,
    bytes: i64,
    stored_at: String,
    deleted_at: Option<String>,
}

fn unsigned(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

#[async_trait]
impl StatsReader for SqliteStatsReader {
    async fn plan_runs(
        &self,
        plan: PlanId,
        since: DateTime<Utc>,
    ) -> Result<Vec<PlanRunRow>, RepoError> {
        let (plan, since) = (plan.to_string(), ts(since));
        let rows: Vec<StatsRow> = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as(
                    "SELECT run_id, plan_id, server_id, finished_at, outcome, trigger, duration_ms,
                            phases_json, original_bytes, stored_bytes, warnings
                     FROM rm_plan_stats WHERE plan_id = ? AND finished_at >= ?
                     ORDER BY finished_at, run_id",
                )
                .bind(plan)
                .bind(since)
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        rows.into_iter()
            .map(|r| {
                Ok(PlanRunRow {
                    run_id: parse(&r.run_id)?,
                    plan_id: parse(&r.plan_id)?,
                    server_id: parse(&r.server_id)?,
                    finished_at: parse_ts(&r.finished_at)?,
                    outcome: match r.outcome.as_str() {
                        "succeeded" => RunEnd::Succeeded,
                        "failed" => RunEnd::Failed,
                        _ => RunEnd::Cancelled,
                    },
                    trigger: r.trigger,
                    duration_ms: unsigned(r.duration_ms),
                    phases: from_json(&r.phases_json)?,
                    original_bytes: r.original_bytes.map(unsigned),
                    stored_bytes: r.stored_bytes.map(unsigned),
                    warnings: u32::try_from(r.warnings).unwrap_or(0),
                })
            })
            .collect()
    }

    async fn stored_copies(
        &self,
        destination: DestinationId,
        since: DateTime<Utc>,
    ) -> Result<Vec<StoredCopyRow>, RepoError> {
        let (destination, since) = (destination.to_string(), ts(since));
        let rows: Vec<HistoryRow> = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as(
                    "SELECT destination_id, version_id, plan_id, server_id, bytes, stored_at,
                            deleted_at
                     FROM rm_storage_history
                     WHERE destination_id = ? AND (deleted_at IS NULL OR deleted_at > ?)
                     ORDER BY stored_at, version_id",
                )
                .bind(destination)
                .bind(since)
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        rows.into_iter()
            .map(|r| {
                Ok(StoredCopyRow {
                    destination_id: parse(&r.destination_id)?,
                    version_id: parse(&r.version_id)?,
                    plan_id: parse(&r.plan_id)?,
                    server_id: parse(&r.server_id)?,
                    bytes: unsigned(r.bytes),
                    stored_at: parse_ts(&r.stored_at)?,
                    deleted_at: parse_opt_ts(r.deleted_at.as_deref())?,
                })
            })
            .collect()
    }
}
