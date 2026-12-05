//! Projectors of the read models (SDD §9.4) and the runner that feeds them from the outbox.
//!
//! - Each projector implements the application's [`Projector`] and writes its `rm_*` tables.
//!   Most rows are **refreshed from the write tables** when an event names them (plans,
//!   runs and versions are never hard-deleted, so the source is always there); what only the
//!   events know (`offline_since`, `quota_exceeded`, the names of removed servers, the text
//!   of the activity) is taken from the event.
//! - [`ProjectionRunner`] applies the outbox in id order to every projector and remembers
//!   the last id of each one in `projection_offsets`. Applying an event and moving the
//!   offset happen in **one transaction**, so a crash never applies an event twice: the
//!   projectors are idempotent.
//! - [`ProjectionRunner::rebuild`] empties every read model and replays the whole outbox in a
//!   single transaction (readers keep seeing the old tables until it commits).

mod activity;
mod catalog;
pub(crate) mod messages;
mod names;
mod restores;
mod schematic;

use std::sync::Arc;

use arka_application::ports::RepoError;
use arka_application::projections::Projector;
use async_trait::async_trait;

pub use activity::{ActivityProjector, SqliteActivityLog};
pub use catalog::CatalogProjector;
pub use restores::RestoreProjector;
pub use schematic::SchematicProjector;

use super::Database;
use super::codec::db_err;
use super::repos::SqliteOutbox;
use super::tx::{read, run_in_transaction, write};

/// A projector whose read models can be emptied and rebuilt from the outbox.
#[async_trait]
pub trait RebuildableProjector: Projector {
    /// Deletes everything the projector wrote (runs inside the rebuild transaction).
    async fn reset(&self) -> Result<(), RepoError>;
}

const BATCH: u32 = 256;

/// Feeds the projectors from the outbox (see the module docs).
#[derive(Clone)]
pub struct ProjectionRunner {
    db: Database,
    outbox: SqliteOutbox,
    projectors: Vec<Arc<dyn RebuildableProjector>>,
}

impl std::fmt::Debug for ProjectionRunner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<_> = self.projectors.iter().map(|p| p.name()).collect();
        f.debug_struct("ProjectionRunner")
            .field("projectors", &names)
            .finish_non_exhaustive()
    }
}

impl ProjectionRunner {
    /// A runner without projectors.
    #[must_use]
    pub fn new(db: Database) -> Self {
        Self {
            outbox: SqliteOutbox::new(db.clone()),
            db,
            projectors: Vec::new(),
        }
    }

    /// The MVP projectors: [`SchematicProjector`], [`CatalogProjector`],
    /// [`ActivityProjector`] and [`RestoreProjector`].
    #[must_use]
    pub fn standard(db: Database) -> Self {
        Self::new(db.clone())
            .with(Arc::new(SchematicProjector::new(db.clone())))
            .with(Arc::new(CatalogProjector::new(db.clone())))
            .with(Arc::new(ActivityProjector::new(db.clone())))
            .with(Arc::new(RestoreProjector::new(db)))
    }

    /// Adds a projector (applied in registration order).
    #[must_use]
    pub fn with(mut self, projector: Arc<dyn RebuildableProjector>) -> Self {
        self.projectors.push(projector);
        self
    }

    /// Last outbox id applied by `projector` (0: none).
    pub async fn offset(&self, projector: &str) -> Result<u64, RepoError> {
        get_offset(&self.db, projector.to_owned()).await
    }

    /// Applies every event not yet applied, projector by projector. A projector that fails
    /// stops at that event (it is retried on the next call) without blocking the others;
    /// the first error is returned after all of them ran. Returns the number of
    /// (projector, event) pairs applied.
    pub async fn catch_up(&self) -> Result<u64, RepoError> {
        let mut applied = 0;
        let mut first_error = None;
        for projector in &self.projectors {
            match self.catch_up_one(&**projector).await {
                Ok(n) => applied += n,
                Err(e) => {
                    tracing::error!(projector = projector.name(), error = %e, "projection failed");
                    first_error.get_or_insert(e);
                }
            }
        }
        // Compact the telemetry of the outbox only once every projector has applied it (the
        // minimum offset). A compaction failure never fails the projections: it is retried on
        // the next pass.
        match self.compact_outbox().await {
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "outbox compaction failed"),
        }
        first_error.map_or(Ok(applied), Err)
    }

    /// Compacts the outbox up to the event every projector has applied (0: keep everything).
    async fn compact_outbox(&self) -> Result<(), RepoError> {
        if self.projectors.is_empty() {
            return Ok(());
        }
        let mut up_to = u64::MAX;
        for projector in &self.projectors {
            let offset = get_offset(&self.db, projector.name().to_owned()).await?;
            up_to = up_to.min(offset);
        }
        if up_to > 0 {
            self.outbox.compact(up_to).await?;
        }
        Ok(())
    }

    async fn catch_up_one(&self, projector: &dyn RebuildableProjector) -> Result<u64, RepoError> {
        let name = projector.name();
        let mut applied = 0;
        loop {
            let offset = get_offset(&self.db, name.to_owned()).await?;
            let batch = self.outbox.events_after(offset, BATCH).await?;
            let Some(last) = batch.last_id else {
                return Ok(applied);
            };
            for stored in &batch.events {
                // The offset is checked again inside the write transaction: another pass
                // (e.g. the last one of the shutdown while the relay task still runs) may
                // have applied this event since it was read.
                let done = run_in_transaction(&self.db, async {
                    if get_offset(&self.db, name.to_owned()).await? >= stored.id {
                        return Ok(false);
                    }
                    projector.handle(&stored.event).await?;
                    set_offset(&self.db, name, stored.id).await?;
                    Ok::<_, RepoError>(true)
                })
                .await?;
                applied += u64::from(done);
            }
            // Skipped (undecodable) rows at the end of the batch.
            if batch.events.last().map(|e| e.id) != Some(last) {
                set_offset(&self.db, name, last).await?;
            }
        }
    }

    /// Empties every read model and replays the whole outbox, atomically. Returns the
    /// number of events replayed.
    pub async fn rebuild(&self) -> Result<u64, RepoError> {
        run_in_transaction(&self.db, async {
            for projector in &self.projectors {
                projector.reset().await?;
                set_offset(&self.db, projector.name(), 0).await?;
            }
            let mut offset = 0;
            let mut replayed = 0;
            loop {
                let batch = self.outbox.events_after(offset, BATCH).await?;
                let Some(last) = batch.last_id else { break };
                for stored in &batch.events {
                    for projector in &self.projectors {
                        projector.handle(&stored.event).await?;
                    }
                    replayed += 1;
                }
                offset = last;
            }
            for projector in &self.projectors {
                set_offset(&self.db, projector.name(), offset).await?;
            }
            tracing::info!(events = replayed, "read models rebuilt");
            Ok(replayed)
        })
        .await
    }
}

async fn get_offset(db: &Database, projector: String) -> Result<u64, RepoError> {
    let id = read(db, move |c| {
        Box::pin(async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT last_event_id FROM projection_offsets WHERE projector = ?",
            )
            .bind(projector)
            .fetch_optional(&mut *c)
            .await
            .map_err(db_err)
        })
    })
    .await?;
    Ok(id.and_then(|i| u64::try_from(i).ok()).unwrap_or(0))
}

async fn set_offset(db: &Database, projector: &'static str, id: u64) -> Result<(), RepoError> {
    let id = i64::try_from(id).unwrap_or(i64::MAX);
    write(db, move |c| {
        Box::pin(async move {
            sqlx::query(
                "INSERT INTO projection_offsets (projector, last_event_id) VALUES (?, ?)
                 ON CONFLICT (projector) DO UPDATE SET last_event_id = excluded.last_event_id",
            )
            .bind(projector)
            .bind(id)
            .execute(&mut *c)
            .await
            .map_err(db_err)?;
            Ok(())
        })
    })
    .await
}
