//! The outbox: events stored in the same transaction as the aggregates (SDD §9.4).

use arka_application::ports::{OutboxWriter, RepoError};
use arka_domain::DomainEvent;
use async_trait::async_trait;
use chrono::Utc;
use sqlx::SqliteConnection;

use crate::persistence::Database;
use crate::persistence::codec::{db_err, ts};
use crate::persistence::model::events::{decode, encode};
use crate::persistence::tx::{read, write};

/// An event ready to be inserted (encoded before entering the transaction).
pub(crate) struct EncodedEvent {
    event_type: &'static str,
    payload: String,
    occurred_at: String,
}

pub(crate) fn encode_all(events: &[DomainEvent]) -> Result<Vec<EncodedEvent>, RepoError> {
    events
        .iter()
        .map(|e| {
            Ok(EncodedEvent {
                event_type: e.name(),
                payload: encode(e)?,
                occurred_at: ts(e.occurred_at()),
            })
        })
        .collect()
}

/// Appends the events, in order, inside the caller's transaction.
pub(crate) async fn insert_events(
    conn: &mut SqliteConnection,
    events: &[EncodedEvent],
) -> Result<(), RepoError> {
    let created_at = ts(Utc::now());
    for e in events {
        sqlx::query(
            "INSERT INTO outbox (event_type, payload_json, occurred_at, created_at)
             VALUES (?, ?, ?, ?)",
        )
        .bind(e.event_type)
        .bind(&e.payload)
        .bind(&e.occurred_at)
        .bind(&created_at)
        .execute(&mut *conn)
        .await
        .map_err(db_err)?;
    }
    Ok(())
}

/// A stored event with its outbox id (monotonic, in commit order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredEvent {
    pub id: u64,
    pub event: DomainEvent,
}

/// A batch of outbox events.
#[derive(Debug, Clone, Default)]
pub struct PendingBatch {
    pub events: Vec<StoredEvent>,
    /// Id of the last row of the batch (`None`: nothing pending).
    pub last_id: Option<u64>,
}

#[derive(sqlx::FromRow)]
struct OutboxRow {
    id: i64,
    payload_json: String,
}

fn decode_rows(rows: Vec<OutboxRow>) -> Vec<StoredEvent> {
    rows.into_iter()
        .filter_map(|row| {
            let id = u64::try_from(row.id).ok()?;
            match decode(&row.payload_json) {
                Ok(event) => Some(StoredEvent { id, event }),
                Err(e) => {
                    // A payload that does not decode can never be applied: skip it loudly
                    // rather than blocking every projector behind it.
                    tracing::error!(outbox_id = id, error = %e, "undecodable outbox event skipped");
                    None
                }
            }
        })
        .collect()
}

/// `OutboxWriter` over the `outbox` table, plus the reading side used by the relay and the
/// projections.
#[derive(Debug, Clone)]
pub struct SqliteOutbox {
    db: Database,
}

impl SqliteOutbox {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    /// Events with `id > after`, in order (dispatched or not), and the id of the last row
    /// read.
    pub async fn events_after(&self, after: u64, limit: u32) -> Result<PendingBatch, RepoError> {
        let after = i64::try_from(after).unwrap_or(i64::MAX);
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as::<_, OutboxRow>(
                    "SELECT id, payload_json FROM outbox WHERE id > ? ORDER BY id LIMIT ?",
                )
                .bind(after)
                .bind(i64::from(limit))
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        let last_id = rows.last().and_then(|r| u64::try_from(r.id).ok());
        Ok(PendingBatch {
            events: decode_rows(rows),
            last_id,
        })
    }

    /// Undispatched events, in order, and the id of the last row read (undecodable rows are
    /// skipped but still count, so marking up to `last_id` never re-reads them).
    pub async fn pending(&self, limit: u32) -> Result<PendingBatch, RepoError> {
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as::<_, OutboxRow>(
                    "SELECT id, payload_json FROM outbox WHERE dispatched_at IS NULL
                     ORDER BY id LIMIT ?",
                )
                .bind(i64::from(limit))
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        let last_id = rows.last().and_then(|r| u64::try_from(r.id).ok());
        Ok(PendingBatch {
            events: decode_rows(rows),
            last_id,
        })
    }

    /// Marks every event with `id <= up_to` as dispatched.
    pub async fn mark_dispatched(&self, up_to: u64) -> Result<(), RepoError> {
        let up_to = i64::try_from(up_to).unwrap_or(i64::MAX);
        let now = ts(Utc::now());
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query(
                    "UPDATE outbox SET dispatched_at = ? WHERE id <= ? AND dispatched_at IS NULL",
                )
                .bind(now)
                .bind(up_to)
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }

    /// Id of the newest event (0 when empty).
    pub async fn last_id(&self) -> Result<u64, RepoError> {
        let id = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_scalar::<_, i64>("SELECT COALESCE(MAX(id), 0) FROM outbox")
                    .fetch_one(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await?;
        Ok(u64::try_from(id).unwrap_or(0))
    }
}

#[async_trait]
impl OutboxWriter for SqliteOutbox {
    async fn append(&self, events: Vec<DomainEvent>) -> Result<(), RepoError> {
        if events.is_empty() {
            return Ok(());
        }
        let encoded = encode_all(&events)?;
        write(&self.db, move |c| {
            Box::pin(async move { insert_events(c, &encoded).await })
        })
        .await
    }
}
