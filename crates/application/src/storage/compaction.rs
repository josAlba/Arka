//! [`RepositoryCompactor`]: one compaction of the deduplicated repository of a destination
//! (SDD §10.16), as the runtime runs it in the background. The work on the repository is
//! done by [`super::dedup::DedupRepositories::compact`]; this records what it did on the
//! destination (`DedupRepositoryPruned`, `DedupRepositoryDamaged`: the activity and the
//! alerts) and refreshes its maximum space and its measure.

use arka_domain::shared::DestinationId;
use tokio_util::sync::CancellationToken;

use super::StorageContext;
use super::dedup::{CompactionOutcome, DedupOpenError};
use super::support::{observe_quota, retention_paused};
use crate::error::AppError;

/// See the module docs.
#[derive(Clone)]
pub struct RepositoryCompactor {
    ctx: StorageContext,
}

impl RepositoryCompactor {
    #[must_use]
    pub fn new(ctx: StorageContext) -> Self {
        Self { ctx }
    }

    /// Whether the compaction of `destination` is due after a retention (its garbage and
    /// its last compaction, from the local cache: no I/O).
    pub async fn due(&self, destination: DestinationId) -> bool {
        let Ok(Some(d)) = self.ctx.destinations.get(destination).await else {
            return false;
        };
        if d.is_removed() || !self.mounted(&d).await {
            return false;
        }
        match self.ctx.repositories.compaction_due(&d).await {
            Ok(due) => due,
            Err(e) => {
                tracing::debug!(%destination, error = %e, "compaction not evaluated");
                false
            }
        }
    }

    /// Compacts `destination` now. `None`: nothing to compact here (removed, away, or a
    /// transfer uses it: its retention waits, SDD §6.11.2).
    pub async fn compact(
        &self,
        destination: DestinationId,
        cancel: &CancellationToken,
    ) -> Result<Option<CompactionOutcome>, AppError> {
        let Some(d) = self.ctx.destinations.get(destination).await? else {
            return Ok(None);
        };
        if d.is_removed() || !self.mounted(&d).await {
            return Ok(None);
        }
        if retention_paused(&self.ctx, destination).await {
            tracing::info!(%destination, "compaction waits for the transfer of the destination");
            return Ok(None);
        }
        let outcome = match self.ctx.repositories.compact(&d, cancel).await {
            Ok(outcome) => outcome,
            Err(DedupOpenError::Cancelled) => return Ok(None),
            Err(DedupOpenError::Store(e)) => return Err(e.into()),
            Err(e) => {
                return Err(AppError::Unavailable(format!(
                    "No se puede compactar {}: {e}",
                    d.name()
                )));
            }
        };
        self.record(destination, &outcome).await;
        // What the copies use now: also when nothing could go (a locked destination), because
        // the maximum space had counted on it.
        observe_quota(&self.ctx, destination, None, false).await;
        if outcome.packs_deleted > 0 {
            self.ctx.observer.delivered(destination);
        }
        tracing::info!(
            %destination,
            deleted = outcome.packs_deleted,
            repacked = outcome.packs_repacked,
            freed = %outcome.bytes_freed,
            rewritten = %outcome.bytes_rewritten,
            interrupted = outcome.interrupted,
            locked = outcome.locked,
            "compaction ended"
        );
        if outcome.locked && outcome.deferred_bytes.bytes() > 0 {
            tracing::info!(
                %destination,
                deferred = %outcome.deferred_bytes,
                "the destination is locked: unlocking it lets the compaction rewrite packs and free more"
            );
        }
        Ok(Some(outcome))
    }

    /// Whether the destination can be reached now (its store says so, like the retention).
    async fn mounted(&self, d: &arka_domain::storage::Destination) -> bool {
        match self.ctx.stores.store(d).await {
            Ok(store) => store.status().await.is_ok_and(|s| s.mounted),
            Err(_) => false,
        }
    }

    /// `DedupRepositoryPruned` and `DedupRepositoryDamaged` on the destination.
    async fn record(&self, destination: DestinationId, outcome: &CompactionOutcome) {
        for attempt in 0..2 {
            let Ok(Some(mut d)) = self.ctx.destinations.get(destination).await else {
                return;
            };
            let now = self.ctx.clock.now();
            let recorded = d
                .dedup_repository_pruned(
                    outcome.packs_deleted,
                    outcome.packs_repacked,
                    outcome.bytes_freed,
                    outcome.bytes_rewritten,
                    now,
                )
                .and_then(|()| d.dedup_repository_damaged(outcome.damaged.clone(), now));
            if let Err(e) = recorded {
                tracing::warn!(%destination, error = %e, "compaction not recorded");
                return;
            }
            match self.ctx.destinations.save(&mut d).await {
                Ok(()) => return,
                Err(e) if attempt == 0 => {
                    tracing::debug!(error = %e, "compaction record: retrying")
                }
                Err(e) => tracing::warn!(%destination, error = %e, "compaction not recorded"),
            }
        }
    }
}
