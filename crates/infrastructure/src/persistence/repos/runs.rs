//! `RunRepository` over `runs` + `run_phases` (last write wins).

use arka_application::ports::{RepoError, RunRepository};
use arka_domain::execution::{BackupRun, PhaseRecord, RunParts};
use arka_domain::shared::{ByteSize, PlanId, RunId};
use async_trait::async_trait;

use super::outbox::{encode_all, insert_events};
use crate::persistence::Database;
use crate::persistence::codec::{
    db_err, from_json, int, opt_ts, parse, parse_opt_ts, parse_ts, to_json, ts, u8_of, uint,
};
use crate::persistence::model::enums;
use crate::persistence::model::execution::{RunErrorJson, SnapshotJson, TriggerJson};
use crate::persistence::tx::{read, write};

const COLUMNS: &str = "id, plan_snapshot_json, trigger_json, state, attempt, version_id,
                       error_json, skip_reason, queued_at, started_at, finished_at";

#[derive(sqlx::FromRow)]
struct RunRow {
    id: String,
    plan_snapshot_json: String,
    trigger_json: String,
    state: String,
    attempt: i64,
    version_id: Option<String>,
    error_json: Option<String>,
    skip_reason: Option<String>,
    queued_at: String,
    started_at: Option<String>,
    finished_at: Option<String>,
}

#[derive(sqlx::FromRow)]
struct PhaseRow {
    phase: String,
    attempt: i64,
    started_at: String,
    finished_at: Option<String>,
    bytes: i64,
    items: i64,
    outcome: Option<String>,
}

impl PhaseRow {
    fn into_domain(self) -> Result<PhaseRecord, RepoError> {
        Ok(PhaseRecord::restore(
            enums::run_phase(&self.phase)?,
            u8_of(self.attempt)?,
            parse_ts(&self.started_at)?,
            parse_opt_ts(self.finished_at.as_deref())?,
            ByteSize::new(uint(self.bytes)?),
            uint(self.items)?,
            self.outcome
                .as_deref()
                .map(enums::phase_outcome)
                .transpose()?,
        ))
    }
}

fn restore(row: RunRow, phases: Vec<PhaseRow>) -> Result<BackupRun, RepoError> {
    Ok(BackupRun::restore(RunParts {
        id: parse(&row.id)?,
        plan: from_json::<SnapshotJson>(&row.plan_snapshot_json)?.into_domain()?,
        trigger: from_json::<TriggerJson>(&row.trigger_json)?.into_domain()?,
        state: enums::run_state(&row.state)?,
        phases: phases
            .into_iter()
            .map(PhaseRow::into_domain)
            .collect::<Result<_, _>>()?,
        attempt: u8_of(row.attempt)?,
        produced: row.version_id.as_deref().map(parse).transpose()?,
        error: row
            .error_json
            .as_deref()
            .map(|raw| from_json::<RunErrorJson>(raw)?.into_domain())
            .transpose()?,
        skip_reason: row
            .skip_reason
            .as_deref()
            .map(enums::skip_reason)
            .transpose()?,
        queued_at: parse_ts(&row.queued_at)?,
        started_at: parse_opt_ts(row.started_at.as_deref())?,
        finished_at: parse_opt_ts(row.finished_at.as_deref())?,
    }))
}

struct PhaseRecordRow {
    phase: &'static str,
    attempt: i64,
    started_at: String,
    finished_at: Option<String>,
    bytes: i64,
    items: i64,
    outcome: Option<&'static str>,
}

struct RunRecord {
    id: String,
    plan_id: String,
    server_id: String,
    snapshot_json: String,
    trigger: &'static str,
    trigger_json: String,
    state: &'static str,
    active: bool,
    attempt: i64,
    version_id: Option<String>,
    error_json: Option<String>,
    skip_reason: Option<&'static str>,
    queued_at: String,
    started_at: Option<String>,
    finished_at: Option<String>,
    phases: Vec<PhaseRecordRow>,
}

impl RunRecord {
    fn of(run: &BackupRun) -> Result<Self, RepoError> {
        Ok(Self {
            id: run.id().to_string(),
            plan_id: run.plan().plan_id().to_string(),
            server_id: run.plan().server_id().to_string(),
            snapshot_json: to_json(&SnapshotJson::from(run.plan()))?,
            trigger: run.trigger().as_str(),
            trigger_json: to_json(&TriggerJson::from(&run.trigger()))?,
            state: run.state().as_str(),
            active: !run.state().is_terminal(),
            attempt: i64::from(run.attempt()),
            version_id: run.produced_version().map(|v| v.to_string()),
            error_json: run
                .error()
                .map(|e| to_json(&RunErrorJson::from(e)))
                .transpose()?,
            skip_reason: run.skip_reason().map(|r| r.as_str()),
            queued_at: ts(run.queued_at()),
            started_at: opt_ts(run.started_at()),
            finished_at: opt_ts(run.finished_at()),
            phases: run
                .phases()
                .iter()
                .map(|p| {
                    Ok(PhaseRecordRow {
                        phase: p.phase().as_str(),
                        attempt: i64::from(p.attempt()),
                        started_at: ts(p.started_at()),
                        finished_at: opt_ts(p.finished_at()),
                        bytes: int(p.bytes().bytes())?,
                        items: int(p.items())?,
                        outcome: p.outcome().map(|o| o.as_str()),
                    })
                })
                .collect::<Result<_, RepoError>>()?,
        })
    }
}

/// SQLite implementation of [`RunRepository`].
#[derive(Debug, Clone)]
pub struct SqliteRunRepository {
    db: Database,
}

impl SqliteRunRepository {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    async fn query(&self, sql: String, bind: Option<String>) -> Result<Vec<BackupRun>, RepoError> {
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                let mut q = sqlx::query_as::<_, RunRow>(sqlx::AssertSqlSafe((sql).as_str()));
                if let Some(value) = bind {
                    q = q.bind(value);
                }
                let runs = q.fetch_all(&mut *c).await.map_err(db_err)?;
                let mut out = Vec::with_capacity(runs.len());
                for run in runs {
                    let phases = sqlx::query_as::<_, PhaseRow>(
                        "SELECT phase, attempt, started_at, finished_at, bytes, items, outcome
                         FROM run_phases WHERE run_id = ? ORDER BY idx",
                    )
                    .bind(&run.id)
                    .fetch_all(&mut *c)
                    .await
                    .map_err(db_err)?;
                    out.push((run, phases));
                }
                Ok(out)
            })
        })
        .await?;
        rows.into_iter()
            .map(|(run, phases)| restore(run, phases))
            .collect()
    }
}

#[async_trait]
impl RunRepository for SqliteRunRepository {
    async fn get(&self, id: RunId) -> Result<Option<BackupRun>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM runs WHERE id = ?");
        Ok(self.query(sql, Some(id.to_string())).await?.pop())
    }

    async fn find_active_by_plan(&self, plan: PlanId) -> Result<Option<BackupRun>, RepoError> {
        let sql = format!(
            "SELECT {COLUMNS} FROM runs WHERE plan_id = ? AND active = 1
             ORDER BY queued_at DESC LIMIT 1"
        );
        Ok(self.query(sql, Some(plan.to_string())).await?.pop())
    }

    async fn list_active(&self) -> Result<Vec<BackupRun>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM runs WHERE active = 1 ORDER BY queued_at, id");
        self.query(sql, None).await
    }

    async fn save(&self, run: &mut BackupRun) -> Result<(), RepoError> {
        let events = encode_all(&run.pull_events())?;
        let rec = RunRecord::of(run)?;
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query(
                    "INSERT INTO runs (id, plan_id, server_id, plan_snapshot_json, trigger,
                                       trigger_json, state, active, attempt, version_id,
                                       error_json, skip_reason, queued_at, started_at,
                                       finished_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                     ON CONFLICT (id) DO UPDATE SET
                        plan_snapshot_json = excluded.plan_snapshot_json,
                        trigger = excluded.trigger, trigger_json = excluded.trigger_json,
                        state = excluded.state, active = excluded.active,
                        attempt = excluded.attempt, version_id = excluded.version_id,
                        error_json = excluded.error_json, skip_reason = excluded.skip_reason,
                        queued_at = excluded.queued_at, started_at = excluded.started_at,
                        finished_at = excluded.finished_at",
                )
                .bind(&rec.id)
                .bind(&rec.plan_id)
                .bind(&rec.server_id)
                .bind(&rec.snapshot_json)
                .bind(rec.trigger)
                .bind(&rec.trigger_json)
                .bind(rec.state)
                .bind(rec.active)
                .bind(rec.attempt)
                .bind(&rec.version_id)
                .bind(&rec.error_json)
                .bind(rec.skip_reason)
                .bind(&rec.queued_at)
                .bind(&rec.started_at)
                .bind(&rec.finished_at)
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                sqlx::query("DELETE FROM run_phases WHERE run_id = ?")
                    .bind(&rec.id)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                for (idx, p) in rec.phases.iter().enumerate() {
                    sqlx::query(
                        "INSERT INTO run_phases (run_id, idx, phase, attempt, started_at,
                                                 finished_at, bytes, items, outcome)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&rec.id)
                    .bind(i64::try_from(idx).unwrap_or(i64::MAX))
                    .bind(p.phase)
                    .bind(p.attempt)
                    .bind(&p.started_at)
                    .bind(&p.finished_at)
                    .bind(p.bytes)
                    .bind(p.items)
                    .bind(p.outcome)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                }
                insert_events(c, &events).await
            })
        })
        .await
    }
}
