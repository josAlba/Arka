//! `TransferRepository` (`destination_transfers`, SDD §6.11.2): the transfers between
//! destinations and their events, in one transaction.

use arka_application::ports::RepoError;
use arka_application::storage::ports::TransferRepository;
use arka_domain::shared::{ByteSize, PlanId, TransferId};
use arka_domain::storage::{
    DestinationName, DestinationTransfer, TransferMode, TransferParts, TransferProgress,
    TransferScope, TransferState,
};
use arka_time::Timestamp;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::persistence::Database;
use crate::persistence::codec::{
    conflict_or_backend, db_err, from_json, int, parse, parse_opt_ts, parse_ts, to_json, ts, uint,
    valid,
};
use crate::persistence::repos::outbox::{encode_all, insert_events};
use crate::persistence::tx::{read, write};

const COLUMNS: &str = "id, from_id, to_id, from_name, to_name, mode, scope_json, retarget_plans, \
                       remove_source, state, resumable, reason, progress_json, created_at, \
                       finished_at, version";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProgressJson {
    versions_total: u32,
    copied: u32,
    already_present: u32,
    too_large: u32,
    failed: u32,
    released: u32,
    bytes_total: u64,
    bytes_done: u64,
}

impl From<TransferProgress> for ProgressJson {
    fn from(p: TransferProgress) -> Self {
        Self {
            versions_total: p.versions_total,
            copied: p.copied,
            already_present: p.already_present,
            too_large: p.too_large,
            failed: p.failed,
            released: p.released,
            bytes_total: p.bytes_total.bytes(),
            bytes_done: p.bytes_done.bytes(),
        }
    }
}

impl From<ProgressJson> for TransferProgress {
    fn from(p: ProgressJson) -> Self {
        Self {
            versions_total: p.versions_total,
            copied: p.copied,
            already_present: p.already_present,
            too_large: p.too_large,
            failed: p.failed,
            released: p.released,
            bytes_total: ByteSize::new(p.bytes_total),
            bytes_done: ByteSize::new(p.bytes_done),
        }
    }
}

#[derive(sqlx::FromRow)]
struct TransferRecord {
    id: String,
    from_id: String,
    to_id: String,
    from_name: String,
    to_name: String,
    mode: String,
    scope_json: String,
    retarget_plans: bool,
    remove_source: bool,
    state: String,
    resumable: bool,
    reason: Option<String>,
    progress_json: String,
    created_at: String,
    finished_at: Option<String>,
    version: i64,
}

fn state_of(
    raw: &str,
    resumable: bool,
    reason: Option<String>,
) -> Result<TransferState, RepoError> {
    Ok(match raw {
        "queued" => TransferState::Queued,
        "copying" => TransferState::Copying,
        "retargeting" => TransferState::Retargeting,
        "cleaning" => TransferState::Cleaning,
        "succeeded" => TransferState::Succeeded,
        "failed" => TransferState::Failed {
            resumable,
            reason: reason.unwrap_or_default(),
        },
        "cancelled" => TransferState::Cancelled,
        other => {
            return Err(crate::persistence::codec::corrupt(format!(
                "unknown transfer state '{other}'"
            )));
        }
    })
}

impl TransferRecord {
    fn into_domain(self) -> Result<DestinationTransfer, RepoError> {
        let plans: Option<Vec<String>> = from_json(&self.scope_json)?;
        let scope = match plans {
            None => TransferScope::All,
            Some(ids) => valid(TransferScope::plans(
                ids.iter()
                    .map(|id| parse::<PlanId>(id))
                    .collect::<Result<Vec<_>, _>>()?,
            ))?,
        };
        Ok(DestinationTransfer::restore(TransferParts {
            id: parse(&self.id)?,
            from: parse(&self.from_id)?,
            to: parse(&self.to_id)?,
            from_name: valid(DestinationName::new(self.from_name))?,
            to_name: valid(DestinationName::new(self.to_name))?,
            mode: valid(TransferMode::parse(&self.mode))?,
            scope,
            retarget_plans: self.retarget_plans,
            remove_source: self.remove_source,
            state: state_of(&self.state, self.resumable, self.reason)?,
            progress: from_json::<ProgressJson>(&self.progress_json)?.into(),
            created_at: parse_ts(&self.created_at)?,
            finished_at: parse_opt_ts(self.finished_at.as_deref())?,
            version: uint(self.version)?,
        }))
    }
}

/// SQLite implementation of [`TransferRepository`].
#[derive(Debug, Clone)]
pub struct SqliteTransferRepository {
    db: Database,
}

impl SqliteTransferRepository {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    async fn query(
        &self,
        sql: String,
        binds: Vec<String>,
    ) -> Result<Vec<DestinationTransfer>, RepoError> {
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                let mut q =
                    sqlx::query_as::<_, TransferRecord>(sqlx::AssertSqlSafe((sql).as_str()));
                for b in binds {
                    q = q.bind(b);
                }
                q.fetch_all(&mut *c).await.map_err(db_err)
            })
        })
        .await?;
        rows.into_iter().map(TransferRecord::into_domain).collect()
    }
}

#[async_trait]
impl TransferRepository for SqliteTransferRepository {
    async fn get(&self, id: TransferId) -> Result<Option<DestinationTransfer>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM destination_transfers WHERE id = ?");
        Ok(self.query(sql, vec![id.to_string()]).await?.pop())
    }

    async fn active(&self) -> Result<Vec<DestinationTransfer>, RepoError> {
        let sql = format!(
            "SELECT {COLUMNS} FROM destination_transfers
             WHERE state IN ('queued', 'copying', 'retargeting', 'cleaning')
             ORDER BY created_at, id"
        );
        self.query(sql, vec![]).await
    }

    async fn recent(&self, limit: u32) -> Result<Vec<DestinationTransfer>, RepoError> {
        let sql = format!(
            "SELECT {COLUMNS} FROM destination_transfers ORDER BY created_at DESC, id DESC LIMIT {limit}"
        );
        self.query(sql, vec![]).await
    }

    async fn save(&self, t: &mut DestinationTransfer) -> Result<(), RepoError> {
        let events = encode_all(&t.pull_events())?;
        let expected = t.version();
        let (current, next) = (int(expected)?, int(expected + 1)?);
        let id = t.id().to_string();
        let scope = to_json(&match t.scope() {
            TransferScope::All => None,
            TransferScope::Plans(p) => Some(p.iter().map(ToString::to_string).collect::<Vec<_>>()),
        })?;
        let (resumable, reason) = match t.state() {
            TransferState::Failed { resumable, reason } => (*resumable, Some(reason.clone())),
            _ => (false, None),
        };
        let state = t.state().as_str();
        let progress = to_json(&ProgressJson::from(t.progress()))?;
        let finished = t.finished_at().map(ts);
        let now = ts(Timestamp::now());
        let created = ts(t.created_at());
        let (from, to) = (t.from().to_string(), t.to().to_string());
        let (from_name, to_name) = (
            t.from_name().as_str().to_owned(),
            t.to_name().as_str().to_owned(),
        );
        let mode = t.mode().as_str();
        let (retarget, remove) = (t.retarget_plans(), t.remove_source());
        write(&self.db, move |c| {
            Box::pin(async move {
                if current == 0 {
                    sqlx::query(
                        "INSERT INTO destination_transfers (id, from_id, to_id, from_name, to_name,
                                mode, scope_json, retarget_plans, remove_source, state, resumable,
                                reason, progress_json, created_at, updated_at, finished_at, version)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&id)
                    .bind(&from)
                    .bind(&to)
                    .bind(&from_name)
                    .bind(&to_name)
                    .bind(mode)
                    .bind(&scope)
                    .bind(retarget)
                    .bind(remove)
                    .bind(state)
                    .bind(resumable)
                    .bind(&reason)
                    .bind(&progress)
                    .bind(&created)
                    .bind(&now)
                    .bind(&finished)
                    .bind(next)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "transfer", &id))?;
                } else {
                    let done = sqlx::query(
                        "UPDATE destination_transfers SET state = ?, resumable = ?, reason = ?,
                                progress_json = ?, updated_at = ?, finished_at = ?, version = ?
                         WHERE id = ? AND version = ?",
                    )
                    .bind(state)
                    .bind(resumable)
                    .bind(&reason)
                    .bind(&progress)
                    .bind(&now)
                    .bind(&finished)
                    .bind(next)
                    .bind(&id)
                    .bind(current)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "transfer", &id))?;
                    if done.rows_affected() == 0 {
                        return Err(RepoError::Conflict {
                            entity: "transfer",
                            id,
                        });
                    }
                }
                insert_events(c, &events).await
            })
        })
        .await?;
        *t = DestinationTransfer::restore(TransferParts {
            id: t.id(),
            from: t.from(),
            to: t.to(),
            from_name: t.from_name().clone(),
            to_name: t.to_name().clone(),
            mode: t.mode(),
            scope: t.scope().clone(),
            retarget_plans: t.retarget_plans(),
            remove_source: t.remove_source(),
            state: t.state().clone(),
            progress: t.progress(),
            created_at: t.created_at(),
            finished_at: t.finished_at(),
            version: expected + 1,
        });
        Ok(())
    }
}
