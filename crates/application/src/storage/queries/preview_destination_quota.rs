//! `PreviewDestinationQuota` (SDD §6.11.3): the editor of the maximum space. What the copies
//! use now, which copies `freeOldest` would free, which plans could not store their next
//! version with `stopAndWarn`, and how many versions of each plan fit.

use std::collections::BTreeMap;

use arka_domain::catalog::BackupVersion;
use arka_domain::services::DestinationQuotaEvaluator;
use arka_domain::shared::{ByteSize, DestinationId, PlanId};
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::dto::timestamp;
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::{DestinationQuotaDto, QuotaPlanDto, QuotaPreviewDto, TransferVersionDto};
use crate::storage::support::{load_destination, next_version_estimate, quota_inputs};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewDestinationQuota {
    pub destination_id: String,
    pub quota: DestinationQuotaDto,
}

impl Query for PreviewDestinationQuota {
    type Output = QuotaPreviewDto;
    const NAME: &'static str = "PreviewDestinationQuota";
}

pub struct PreviewDestinationQuotaHandler {
    ctx: StorageContext,
}

impl PreviewDestinationQuotaHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<PreviewDestinationQuota> for PreviewDestinationQuotaHandler {
    async fn handle(&self, q: PreviewDestinationQuota) -> Result<QuotaPreviewDto, AppError> {
        let id: DestinationId = parse_id(&q.destination_id)?;
        let destination = load_destination(&*self.ctx.destinations, id).await?;
        let quota = q.quota.parse()?;
        let (versions, min_keep) = quota_inputs(&self.ctx, id).await?;
        // A deduplicated repository counts once (ADR-013 §5).
        let shared =
            crate::storage::support::shared_space(&self.ctx, &destination, &versions).await;
        let decision = match &shared {
            Some(space) => {
                DestinationQuotaEvaluator::evaluate_shared(&quota, &versions, id, &min_keep, space)
            }
            None => DestinationQuotaEvaluator::evaluate(&quota, &versions, id, &min_keep),
        };
        let names: BTreeMap<PlanId, String> = self
            .ctx
            .plans
            .list()
            .await?
            .iter()
            .map(|p| (p.id(), p.name().as_str().to_owned()))
            .collect();
        let name = |p: PlanId| names.get(&p).cloned().unwrap_or_default();
        let would_free = decision
            .delete
            .iter()
            .filter_map(|(v, plan, size)| {
                let version = versions.iter().find(|x| x.id() == *v)?;
                Some(TransferVersionDto {
                    version_id: v.to_string(),
                    plan_id: plan.to_string(),
                    plan_name: name(*plan),
                    created_at: timestamp(version.created_at()),
                    bytes: size.bytes(),
                })
            })
            .collect();
        let mut by_plan: BTreeMap<PlanId, Vec<BackupVersion>> = BTreeMap::new();
        for v in &versions {
            if v.copy(id).is_some_and(|c| c.state().holds_file()) {
                by_plan.entry(v.plan_id()).or_default().push(v.clone());
            }
        }
        let mut plans = Vec::new();
        let mut blocked = Vec::new();
        for (plan, own) in &by_plan {
            let total: u64 = own
                .iter()
                .map(|v| {
                    v.copy(id)
                        .and_then(|c| c.stored_size())
                        .unwrap_or(v.stored_size())
                        .bytes()
                })
                .sum();
            let average = total / u64::try_from(own.len()).unwrap_or(1).max(1);
            let next = next_version_estimate(own, ByteSize::new(average));
            let fit = match &shared {
                Some(space) => DestinationQuotaEvaluator::fits_shared(
                    &quota, &versions, id, &min_keep, next, space,
                ),
                None => DestinationQuotaEvaluator::fits(&quota, &versions, id, &min_keep, next),
            };
            let dto = QuotaPlanDto {
                plan_id: plan.to_string(),
                plan_name: name(*plan),
                average_bytes: average,
                fits_versions: u32::try_from(quota.max().bytes() / average.max(1))
                    .unwrap_or(u32::MAX),
                next_fits: fit.fits(),
            };
            if !fit.fits() {
                blocked.push(dto.clone());
            }
            plans.push(dto);
        }
        let space = self.ctx.space.paths(None).await?.into_iter().find(|p| {
            p.subject
                == if destination.is_default() {
                    arka_domain::ops::SpaceSubject::ThisMac
                } else {
                    arka_domain::ops::SpaceSubject::Destination(id)
                }
        });
        let reading = space.and_then(|s| s.reading);
        Ok(QuotaPreviewDto {
            used_bytes: decision.used.bytes(),
            max_bytes: quota.max().bytes(),
            total_bytes: reading
                .as_ref()
                .and_then(|r| r.total())
                .map(ByteSize::bytes),
            free_bytes: reading.as_ref().map(|r| r.free().bytes()),
            would_free,
            freed_bytes: decision.used.saturating_sub(decision.used_after).bytes(),
            exceeded_after: decision.exceeded,
            blocked_plans: blocked,
            plans,
        })
    }
}
