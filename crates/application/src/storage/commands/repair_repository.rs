//! `RepairRepository` ("Reparar", SDD §10.8): writes again to the deduplicated repository
//! of a destination the chunks its trees name and that no pack holds any more (a damaged
//! or absent pack), copied from the other connected destinations that have them (the same
//! deduplication key: the same ids). Then the copies that were corrupt are verified again:
//! the ones whose trees can be read whole are `Available` again.

use std::sync::Arc;

use arka_domain::catalog::CopyState;
use arka_domain::shared::DestinationId;
use arka_domain::storage::Destination;
use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::ops::commands::{VerifyVersion, VerifyVersionHandler};
use crate::ports::TransferContext;
use crate::storage::StorageContext;
use crate::storage::dedup::{DedupOpenError, ReplicateError};
use crate::storage::support::{ensure_connected, is_connected, load_destination};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RepairRepository {
    pub destination_id: String,
}

/// What the repair did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RepairOutcomeDto {
    /// Chunks the trees name that the repository could not read.
    pub lost_chunks: u64,
    /// Of those, copied from other destinations.
    pub repaired_chunks: u64,
    /// Still lost: no connected destination has them (the next copy of each plan stores
    /// again the ones its source still has).
    pub still_lost: u64,
    pub bytes_written: u64,
    /// The names of the destinations the chunks came from.
    pub sources: Vec<String>,
    /// The names of the destinations that may have them but are encrypted and locked.
    pub locked_sources: Vec<String>,
    /// Copies in this destination that are available again.
    pub restored_copies: u32,
}

impl Command for RepairRepository {
    type Output = RepairOutcomeDto;
    const NAME: &'static str = "RepairRepository";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id).map(drop)
    }
}

pub struct RepairRepositoryHandler {
    ctx: StorageContext,
    verify: Arc<VerifyVersionHandler>,
}

impl RepairRepositoryHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext, verify: Arc<VerifyVersionHandler>) -> Self {
        Self {
            ctx: ctx.clone(),
            verify,
        }
    }

    /// The other destinations that can be read now.
    async fn sources(&self, target: DestinationId) -> Result<Vec<Destination>, AppError> {
        let mut out = Vec::new();
        for d in self.ctx.destinations.list().await? {
            if d.id() == target || d.is_removed() || !d.is_enabled() {
                continue;
            }
            if is_connected(&self.ctx, &d).await {
                out.push(d);
            }
        }
        Ok(out)
    }

    /// Verifies again the deduplicated copies of `destination` that are not available.
    async fn verify_again(&self, destination: DestinationId) -> Result<u32, AppError> {
        let mut restored = 0;
        for plan in self.ctx.plans.list().await? {
            for version in self.ctx.versions.list_by_plan(plan.id()).await? {
                let damaged = version.format().is_dedup()
                    && !version.status().is_deleted()
                    && version
                        .copy(destination)
                        .is_some_and(|c| matches!(c.state(), CopyState::Corrupt));
                if !damaged {
                    continue;
                }
                if let Err(e) = self
                    .verify
                    .handle(VerifyVersion {
                        version_id: version.id().to_string(),
                    })
                    .await
                {
                    tracing::warn!(version_id = %version.id(), error = %e, "version not verified after the repair");
                    continue;
                }
                let available = self
                    .ctx
                    .versions
                    .get(version.id())
                    .await?
                    .and_then(|v| v.copy(destination).map(|c| c.state().is_available()))
                    .unwrap_or(false);
                if available {
                    restored += 1;
                }
            }
        }
        Ok(restored)
    }
}

#[async_trait]
impl CommandHandler<RepairRepository> for RepairRepositoryHandler {
    async fn handle(&self, cmd: RepairRepository) -> Result<RepairOutcomeDto, AppError> {
        let id: DestinationId = parse_id(&cmd.destination_id)?;
        let target = load_destination(&*self.ctx.destinations, id).await?;
        ensure_connected(&self.ctx, &target).await?;
        let sources = self.sources(id).await?;
        let ctx = TransferContext::detached(CancellationToken::new());
        let outcome = match self.ctx.repositories.repair(&target, &sources, &ctx).await {
            Ok(outcome) => outcome,
            Err(ReplicateError::Target(DedupOpenError::Store(e))) => return Err(e.into()),
            Err(e) => {
                return Err(AppError::Unavailable(format!(
                    "No se puede reparar {}: {e}",
                    target.name()
                )));
            }
        };
        let name = |id: &DestinationId| {
            sources
                .iter()
                .find(|d| d.id() == *id)
                .map(|d| d.name().to_string())
                .unwrap_or_else(|| id.to_string())
        };
        let restored = self.verify_again(id).await?;
        Ok(RepairOutcomeDto {
            lost_chunks: outcome.lost_chunks,
            repaired_chunks: outcome.repaired_chunks,
            still_lost: outcome.still_lost(),
            bytes_written: outcome.bytes_written,
            sources: outcome.sources.iter().map(name).collect(),
            locked_sources: outcome.locked_sources.iter().map(name).collect(),
            restored_copies: restored,
        })
    }
}
