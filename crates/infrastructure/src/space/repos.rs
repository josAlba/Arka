//! SQLite adapters of the space watch: `space_watch` (write side) and `rm_space` (reader).

use arka_application::ports::RepoError;
use arka_application::space::ports::{SpacePathRow, SpaceReader, SpaceWatchRepository};
use arka_domain::ops::{
    SpaceLevel, SpacePath, SpaceReading, SpaceSubject, SpaceUnavailable, SpaceWatch,
    SpaceWatchParts,
};
use arka_domain::shared::ByteSize;
use async_trait::async_trait;

use super::model::{PathJson, PolicyJson, ShortfallJson, subject_from};
use crate::persistence::Database;
use crate::persistence::codec::{
    conflict_or_backend, db_err, from_json, int, parse, parse_opt_ts, parse_ts, to_json, ts, uint,
    valid,
};
use crate::persistence::repos::outbox::{encode_all, insert_events};
use crate::persistence::tx::{read, write};

#[derive(sqlx::FromRow)]
struct WatchRow {
    subject_kind: String,
    subject_id: String,
    enabled: bool,
    policy_json: Option<String>,
    paths_json: String,
    observed_at: Option<String>,
    version: i64,
}

impl WatchRow {
    fn into_domain(self) -> Result<SpaceWatch, RepoError> {
        let paths: Vec<PathJson> = from_json(&self.paths_json)?;
        Ok(SpaceWatch::restore(SpaceWatchParts {
            subject: subject_from(&self.subject_kind, &self.subject_id)?,
            enabled: self.enabled,
            policy: self
                .policy_json
                .as_deref()
                .map(|raw| from_json::<PolicyJson>(raw).and_then(PolicyJson::into_domain))
                .transpose()?,
            paths: paths
                .into_iter()
                .map(PathJson::into_domain)
                .collect::<Result<_, _>>()?,
            observed_at: parse_opt_ts(self.observed_at.as_deref())?,
            version: uint(self.version)?,
        }))
    }
}

const COLUMNS: &str =
    "subject_kind, subject_id, enabled, policy_json, paths_json, observed_at, version";

/// SQLite implementation of [`SpaceWatchRepository`] and [`SpaceReader`].
#[derive(Debug, Clone)]
pub struct SqliteSpaceRepository {
    db: Database,
}

impl SqliteSpaceRepository {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

fn restored(w: &SpaceWatch, version: u64) -> SpaceWatch {
    SpaceWatch::restore(SpaceWatchParts {
        subject: w.subject(),
        enabled: w.enabled(),
        policy: w.policy(),
        paths: w.paths().to_vec(),
        observed_at: w.observed_at(),
        version,
    })
}

#[async_trait]
impl SpaceWatchRepository for SqliteSpaceRepository {
    async fn get(&self, subject: SpaceSubject) -> Result<Option<SpaceWatch>, RepoError> {
        let (kind, id) = (subject.kind().as_str(), subject.key());
        read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as::<_, WatchRow>(sqlx::AssertSqlSafe(format!(
                    "SELECT {COLUMNS} FROM space_watch WHERE subject_kind = ? AND subject_id = ?"
                )))
                .bind(kind)
                .bind(id)
                .fetch_optional(&mut *c)
                .await
                .map_err(db_err)?
                .map(WatchRow::into_domain)
                .transpose()
            })
        })
        .await
    }

    async fn list(&self) -> Result<Vec<SpaceWatch>, RepoError> {
        read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_as::<_, WatchRow>(sqlx::AssertSqlSafe(format!(
                    "SELECT {COLUMNS} FROM space_watch ORDER BY subject_kind, subject_id"
                )))
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)?
                .into_iter()
                .map(WatchRow::into_domain)
                .collect()
            })
        })
        .await
    }

    async fn save(&self, watch: &mut SpaceWatch) -> Result<(), RepoError> {
        let events = encode_all(&watch.pull_events())?;
        let expected = watch.version();
        let current = int(expected)?;
        let next = int(expected + 1)?;
        let subject = watch.subject();
        let (kind, id) = (subject.kind().as_str(), subject.key());
        let policy = watch
            .policy()
            .map(|p| to_json(&PolicyJson::from(p)))
            .transpose()?;
        let paths = to_json(&watch.paths().iter().map(PathJson::from).collect::<Vec<_>>())?;
        let observed_at = watch.observed_at().map(ts);
        let enabled = watch.enabled();
        write(&self.db, move |c| {
            Box::pin(async move {
                let done = if current == 0 {
                    sqlx::query(
                        "INSERT INTO space_watch (subject_kind, subject_id, enabled, policy_json,
                            paths_json, observed_at, version)
                         VALUES (?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(kind)
                    .bind(&id)
                    .bind(enabled)
                    .bind(&policy)
                    .bind(&paths)
                    .bind(&observed_at)
                    .bind(next)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "space_watch", &id))?
                } else {
                    sqlx::query(
                        "UPDATE space_watch SET enabled = ?, policy_json = ?, paths_json = ?,
                            observed_at = ?, version = ?
                         WHERE subject_kind = ? AND subject_id = ? AND version = ?",
                    )
                    .bind(enabled)
                    .bind(&policy)
                    .bind(&paths)
                    .bind(&observed_at)
                    .bind(next)
                    .bind(kind)
                    .bind(&id)
                    .bind(current)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?
                };
                if done.rows_affected() == 0 {
                    return Err(RepoError::Conflict {
                        entity: "space_watch",
                        id,
                    });
                }
                insert_events(c, &events).await
            })
        })
        .await?;
        *watch = restored(watch, expected + 1);
        Ok(())
    }
}

#[derive(sqlx::FromRow)]
struct PathRow {
    subject_kind: String,
    subject_id: String,
    path: String,
    total: Option<i64>,
    free: Option<i64>,
    level: String,
    shortfall_json: Option<String>,
    reason: Option<String>,
    reason_message: Option<String>,
    measured_at: Option<String>,
    observed_at: String,
}

impl PathRow {
    fn into_row(self) -> Result<SpacePathRow, RepoError> {
        let total = self.total.map(uint).transpose()?.map(ByteSize::new);
        let reading = match self.free {
            Some(free) => Some(valid(SpaceReading::new(total, ByteSize::new(uint(free)?)))?),
            None => None,
        };
        Ok(SpacePathRow {
            subject: subject_from(&self.subject_kind, &self.subject_id)?,
            path: valid(SpacePath::new(&self.path))?,
            level: parse::<SpaceLevel>(&self.level)?,
            reading,
            shortfall: self
                .shortfall_json
                .as_deref()
                .map(|raw| from_json::<ShortfallJson>(raw).and_then(ShortfallJson::into_domain))
                .transpose()?,
            unavailable: self
                .reason
                .map(|code| SpaceUnavailable::from_code(&code, self.reason_message)),
            measured_at: parse_opt_ts(self.measured_at.as_deref())?,
            observed_at: parse_ts(&self.observed_at)?,
        })
    }
}

#[async_trait]
impl SpaceReader for SqliteSpaceRepository {
    async fn paths(&self, subject: Option<SpaceSubject>) -> Result<Vec<SpacePathRow>, RepoError> {
        let filter = subject.map(|s| (s.kind().as_str(), s.key()));
        read(&self.db, move |c| {
            Box::pin(async move {
                let base = "SELECT subject_kind, subject_id, path, total, free, level,
                        shortfall_json, reason, reason_message, measured_at, observed_at
                     FROM rm_space";
                let rows = match filter {
                    Some((kind, id)) => {
                        sqlx::query_as::<_, PathRow>(sqlx::AssertSqlSafe(format!(
                            "{base} WHERE subject_kind = ? AND subject_id = ? ORDER BY position"
                        )))
                        .bind(kind)
                        .bind(id)
                        .fetch_all(&mut *c)
                        .await
                    }
                    None => {
                        sqlx::query_as::<_, PathRow>(sqlx::AssertSqlSafe(format!(
                            "{base} ORDER BY subject_kind, subject_id, position"
                        )))
                        .fetch_all(&mut *c)
                        .await
                    }
                }
                .map_err(db_err)?;
                rows.into_iter().map(PathRow::into_row).collect()
            })
        })
        .await
    }
}
