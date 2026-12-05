//! `RestoreRepository` over `restores` (last write wins; events to the outbox in the same
//! transaction).

use arka_application::ports::{RepoError, RestoreRepository};
use arka_domain::restore::{RestoreItem, RestoreJob, RestoreJobParts};
use arka_domain::shared::RestoreId;
use async_trait::async_trait;
use sqlx::SqliteConnection;

use super::outbox::{encode_all, insert_events};
use crate::persistence::Database;
use crate::persistence::codec::{
    db_err, from_json, opt_ts, parse, parse_opt_ts, parse_ts, to_json, ts,
};
use crate::persistence::model::restore::{ItemJson, SafetyJson, restore_state};
use crate::persistence::tx::{read, write};

const COLUMNS: &str = "id, state, cancel_requested, point_in_time, safety_json, items_json,
                       created_at, started_at, finished_at";

#[derive(sqlx::FromRow)]
pub(crate) struct RestoreRow {
    id: String,
    state: String,
    cancel_requested: bool,
    point_in_time: Option<String>,
    safety_json: String,
    items_json: String,
    created_at: String,
    started_at: Option<String>,
    finished_at: Option<String>,
}

impl RestoreRow {
    pub(crate) fn into_domain(self) -> Result<RestoreJob, RepoError> {
        let items: Vec<ItemJson> = from_json(&self.items_json)?;
        Ok(RestoreJob::restore(RestoreJobParts {
            id: parse(&self.id)?,
            items: items
                .into_iter()
                .map(ItemJson::into_domain)
                .collect::<Result<Vec<RestoreItem>, _>>()?,
            point_in_time: parse_opt_ts(self.point_in_time.as_deref())?,
            safety_backup: from_json::<SafetyJson>(&self.safety_json)?.into_domain()?,
            state: restore_state(&self.state)?,
            cancel_requested: self.cancel_requested,
            created_at: parse_ts(&self.created_at)?,
            started_at: parse_opt_ts(self.started_at.as_deref())?,
            finished_at: parse_opt_ts(self.finished_at.as_deref())?,
        }))
    }
}

/// The job of a restore, read on `c` (the projector uses it inside its transaction).
pub(crate) async fn load(
    c: &mut SqliteConnection,
    id: &str,
) -> Result<Option<RestoreJob>, RepoError> {
    sqlx::query_as::<_, RestoreRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM restores WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(&mut *c)
    .await
    .map_err(db_err)?
    .map(RestoreRow::into_domain)
    .transpose()
}

/// SQLite implementation of [`RestoreRepository`].
#[derive(Debug, Clone)]
pub struct SqliteRestoreRepository {
    db: Database,
}

impl SqliteRestoreRepository {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

#[async_trait]
impl RestoreRepository for SqliteRestoreRepository {
    async fn get(&self, id: RestoreId) -> Result<Option<RestoreJob>, RepoError> {
        let id = id.to_string();
        read(&self.db, move |c| {
            Box::pin(async move { load(c, &id).await })
        })
        .await
    }

    async fn list_active(&self) -> Result<Vec<RestoreJob>, RepoError> {
        let rows = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_as::<_, RestoreRow>(sqlx::AssertSqlSafe(format!(
                    "SELECT {COLUMNS} FROM restores WHERE active = 1 ORDER BY created_at, id"
                )))
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        rows.into_iter().map(RestoreRow::into_domain).collect()
    }

    async fn save(&self, job: &mut RestoreJob) -> Result<(), RepoError> {
        let events = encode_all(&job.pull_events())?;
        let items: Vec<ItemJson> = job.items().iter().map(ItemJson::from).collect();
        let row = (
            job.id().to_string(),
            job.state().as_str(),
            !job.state().is_terminal(),
            job.is_cancel_requested(),
            opt_ts(job.point_in_time()),
            to_json(&SafetyJson::from(job.safety_backup()))?,
            to_json(&items)?,
            ts(job.created_at()),
            opt_ts(job.started_at()),
            opt_ts(job.finished_at()),
        );
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query(
                    "INSERT INTO restores (id, state, active, cancel_requested, point_in_time,
                                           safety_json, items_json, created_at, started_at,
                                           finished_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                     ON CONFLICT (id) DO UPDATE SET
                        state = excluded.state, active = excluded.active,
                        cancel_requested = excluded.cancel_requested,
                        point_in_time = excluded.point_in_time,
                        safety_json = excluded.safety_json, items_json = excluded.items_json,
                        started_at = excluded.started_at, finished_at = excluded.finished_at",
                )
                .bind(&row.0)
                .bind(row.1)
                .bind(row.2)
                .bind(row.3)
                .bind(&row.4)
                .bind(&row.5)
                .bind(&row.6)
                .bind(&row.7)
                .bind(&row.8)
                .bind(&row.9)
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                insert_events(c, &events).await
            })
        })
        .await
    }
}
