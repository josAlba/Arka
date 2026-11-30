//! `CheckRepositories` (internal: the periodic verification, SDD §10.8): checks the packs
//! of the deduplicated repository of every connected destination (presence, size and a
//! rotating sample read back, ADR-013 §7). A damaged or absent pack is recorded on its
//! destination (`DedupRepositoryDamaged`) and the copies whose trees name chunks no pack
//! holds any more become `Corrupt` (`VersionCorruptDetected`, the alert); the others are
//! not touched. The next copy of each plan stores those chunks again (self-repair) and
//! "Reparar" copies them from another destination.

use std::collections::HashSet;

use arka_domain::shared::DestinationId;
use arka_domain::storage::Destination;
use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::ports::TransferContext;
use crate::storage::StorageContext;
use crate::storage::dedup::{PackCheck, PackSample};
use crate::storage::support::is_connected;
use crate::support::parse_id;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CheckRepositories {
    /// Only this destination (`None`: every connected one).
    pub destination_id: Option<String>,
}

/// What the check found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RepositoriesCheckDto {
    /// Destinations with a deduplicated repository that were checked.
    pub repositories: u32,
    /// Packs read back.
    pub packs_checked: u64,
    /// Packs found damaged or absent now.
    pub damaged_packs: u32,
    /// Chunks the trees name that no pack holds.
    pub lost_chunks: u64,
    /// Copies that became corrupt.
    pub corrupt_copies: u32,
}

impl Command for CheckRepositories {
    type Output = RepositoriesCheckDto;
    const NAME: &'static str = "CheckRepositories";
    /// Reads packs (up to GBs): not inside a database transaction.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        match &self.destination_id {
            Some(id) => parse_id::<DestinationId>(id).map(drop),
            None => Ok(()),
        }
    }
}

pub struct CheckRepositoriesHandler {
    ctx: StorageContext,
    sample: PackSample,
}

impl CheckRepositoriesHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self {
            ctx: ctx.clone(),
            sample: PackSample::default(),
        }
    }

    /// How much of each repository one pass reads (tests use a bigger share).
    #[must_use]
    pub fn with_sample(mut self, sample: PackSample) -> Self {
        self.sample = sample;
        self
    }

    /// `DedupRepositoryDamaged` on the destination.
    async fn record(&self, destination: DestinationId, check: &PackCheck) {
        if check.damaged.is_empty() {
            return;
        }
        for attempt in 0..2 {
            let Ok(Some(mut d)) = self.ctx.destinations.get(destination).await else {
                return;
            };
            if let Err(e) = d.dedup_repository_damaged(check.damaged.clone(), self.ctx.clock.now())
            {
                tracing::warn!(%destination, error = %e, "damaged packs not recorded");
                return;
            }
            match self.ctx.destinations.save(&mut d).await {
                Ok(()) => return,
                Err(e) if attempt == 0 => tracing::debug!(error = %e, "damaged packs: retrying"),
                Err(e) => tracing::warn!(%destination, error = %e, "damaged packs not recorded"),
            }
        }
    }

    /// The copies in `destination` whose trees are damaged become `Corrupt`.
    async fn mark_copies(
        &self,
        destination: DestinationId,
        trees: &HashSet<String>,
    ) -> Result<u32, AppError> {
        if trees.is_empty() {
            return Ok(0);
        }
        let mut marked = 0;
        for plan in self.ctx.plans.list().await? {
            for version in self.ctx.versions.list_by_plan(plan.id()).await? {
                let Some(copy) = version.copy(destination) else {
                    continue;
                };
                if !version.format().is_dedup()
                    || version.status().is_deleted()
                    || !copy.state().holds_file()
                    || matches!(copy.state(), arka_domain::catalog::CopyState::Corrupt)
                    || !trees.contains(version.copy_file(destination).as_str())
                {
                    continue;
                }
                let now = self.ctx.clock.now();
                crate::catalog_update::update_version(&*self.ctx.versions, version.id(), |v| {
                    v.mark_copy_corrupt(destination, now)?;
                    Ok(Some(()))
                })
                .await?;
                tracing::warn!(version_id = %version.id(), %destination, "copy corrupt: its tree names lost chunks");
                marked += 1;
            }
        }
        Ok(marked)
    }

    async fn destinations(
        &self,
        only: Option<DestinationId>,
    ) -> Result<Vec<Destination>, AppError> {
        let all = self.ctx.destinations.list().await?;
        Ok(all
            .into_iter()
            .filter(|d| !d.is_removed() && d.is_enabled())
            .filter(|d| only.is_none_or(|id| d.id() == id))
            .collect())
    }
}

#[async_trait]
impl CommandHandler<CheckRepositories> for CheckRepositoriesHandler {
    async fn handle(&self, cmd: CheckRepositories) -> Result<RepositoriesCheckDto, AppError> {
        let only = cmd
            .destination_id
            .as_deref()
            .map(parse_id::<DestinationId>)
            .transpose()?;
        let mut out = RepositoriesCheckDto::default();
        for destination in self.destinations(only).await? {
            if !is_connected(&self.ctx, &destination).await {
                continue;
            }
            let ctx = TransferContext::detached(CancellationToken::new());
            let check = match self
                .ctx
                .repositories
                .check_packs(&destination, self.sample, &ctx)
                .await
            {
                Ok(Some(check)) => check,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!(destination = %destination.id(), error = %e, "repository not checked");
                    continue;
                }
            };
            out.repositories += 1;
            out.packs_checked += check.checked;
            out.damaged_packs += u32::try_from(check.damaged.len()).unwrap_or(u32::MAX);
            out.lost_chunks += check.lost_chunks;
            self.record(destination.id(), &check).await;
            let trees: HashSet<String> = check.damaged_trees.iter().cloned().collect();
            out.corrupt_copies += self.mark_copies(destination.id(), &trees).await?;
        }
        Ok(out)
    }
}
