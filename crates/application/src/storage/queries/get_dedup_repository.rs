//! `GetDedupRepository` (SDD §14.4, ADR-013 §5): the physical and logical space of the
//! deduplicated repository of a destination, its savings and what a compaction would free.
//! Reads the repository (a listing of its objects and the local index cache): it answers
//! `None` without I/O when the destination keeps no incremental version, and leaves the
//! physical figures empty when the repository cannot be read now.

use std::collections::BTreeMap;

use arka_domain::services::SharedSpace;
use arka_domain::shared::{DestinationId, PlanId};
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::{DedupPlanSpaceDto, DedupRepositoryDto};
use crate::storage::support::{load_destination, shared_space};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetDedupRepository {
    pub destination_id: String,
}

impl Query for GetDedupRepository {
    type Output = Option<DedupRepositoryDto>;
    const NAME: &'static str = "GetDedupRepository";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id).map(drop)
    }
}

pub struct GetDedupRepositoryHandler {
    ctx: StorageContext,
}

impl GetDedupRepositoryHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[derive(Default)]
struct PlanTotals {
    logical: u64,
    versions: u32,
}

#[async_trait]
impl QueryHandler<GetDedupRepository> for GetDedupRepositoryHandler {
    async fn handle(&self, q: GetDedupRepository) -> Result<Option<DedupRepositoryDto>, AppError> {
        let id: DestinationId = parse_id(&q.destination_id)?;
        let destination = load_destination(&*self.ctx.destinations, id).await?;
        // Nothing to show for a destination without incremental versions: no version
        // listing and no repository read (a cheap SQL check first).
        if !self.ctx.versions.has_dedup_versions(id).await? {
            return Ok(None);
        }
        let versions = self.ctx.versions.list_by_destination(id).await?;
        let mut totals: BTreeMap<PlanId, PlanTotals> = BTreeMap::new();
        for v in &versions {
            if v.format().is_dedup() && v.copy(id).is_some_and(|c| c.state().is_available()) {
                let t = totals.entry(v.plan_id()).or_default();
                t.logical += v.original_size().bytes();
                t.versions += 1;
            }
        }
        if totals.is_empty() {
            return Ok(None);
        }
        // A disconnected destination is not even tried (it would wait for its connection).
        let space = if !matches!(
            destination.status(),
            arka_domain::storage::DestinationStatus::Disconnected { .. }
        ) {
            shared_space(&self.ctx, &destination, &versions).await
        } else {
            None
        };
        let names: BTreeMap<PlanId, String> = self
            .ctx
            .plans
            .list()
            .await?
            .iter()
            .map(|p| (p.id(), p.name().as_str().to_owned()))
            .collect();
        let mut plans: Vec<DedupPlanSpaceDto> = totals
            .iter()
            .map(|(plan, t)| DedupPlanSpaceDto {
                plan_id: plan.to_string(),
                plan_name: names.get(plan).cloned().unwrap_or_default(),
                attributed_bytes: space.as_ref().map(|s| s.attributed(*plan).bytes()),
                logical_bytes: t.logical,
                versions: t.versions,
            })
            .collect();
        plans.sort_by(|a, b| {
            b.attributed_bytes
                .cmp(&a.attributed_bytes)
                .then_with(|| b.logical_bytes.cmp(&a.logical_bytes))
                .then_with(|| a.plan_name.cmp(&b.plan_name))
        });
        Ok(Some(DedupRepositoryDto {
            physical_bytes: space.as_ref().map(|s| s.physical().bytes()),
            logical_bytes: totals.values().map(|t| t.logical).sum(),
            garbage_bytes: space.as_ref().map(|s| s.garbage().bytes()),
            versions: totals.values().map(|t| t.versions).sum(),
            plans,
        }))
    }
}
