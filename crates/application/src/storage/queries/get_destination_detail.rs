//! `GetDestinationDetail`: the side panel of a destination (space per plan, pending copies).

use std::collections::BTreeMap;

use arka_domain::shared::{DestinationId, PlanId};
use async_trait::async_trait;

use super::list_destinations::list;
use crate::bus::{Query, QueryHandler};
use crate::dto::timestamp;
use crate::error::AppError;
use crate::format::retention_label;
use crate::storage::StorageContext;
use crate::storage::dto::{
    DestinationDetailDto, DestinationPlanUsageDto, PendingCopyDto, VolumeDto,
};
use crate::storage::ports::mounted_volume;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetDestinationDetail {
    pub destination_id: String,
}

impl Query for GetDestinationDetail {
    type Output = DestinationDetailDto;
    const NAME: &'static str = "GetDestinationDetail";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id).map(drop)
    }
}

pub struct GetDestinationDetailHandler {
    ctx: StorageContext,
}

impl GetDestinationDetailHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<GetDestinationDetail> for GetDestinationDetailHandler {
    async fn handle(&self, q: GetDestinationDetail) -> Result<DestinationDetailDto, AppError> {
        let id: DestinationId = parse_id(&q.destination_id)?;
        let destination = list(&self.ctx)
            .await?
            .into_iter()
            .find(|d| d.id == id.to_string())
            .ok_or_else(|| AppError::not_found("destination", id))?;
        let copies = self.ctx.reader.copies(id).await?;
        let mut usage: BTreeMap<PlanId, DestinationPlanUsageDto> = BTreeMap::new();
        let mut pending = Vec::new();
        for c in &copies {
            let entry = usage
                .entry(c.plan_id)
                .or_insert_with(|| DestinationPlanUsageDto {
                    plan_id: c.plan_id.to_string(),
                    plan_name: c.plan_name.clone(),
                    server_name: c.server_name.clone(),
                    role: c.role.as_str().to_owned(),
                    versions: 0,
                    bytes: 0,
                    pending: 0,
                    retention_label: String::new(),
                });
            match c.state.as_str() {
                "available" => {
                    entry.versions += 1;
                    entry.bytes += c.bytes;
                }
                "pending" | "failed" => {
                    if c.state == "pending" {
                        entry.pending += 1;
                    }
                    pending.push(PendingCopyDto {
                        version_id: c.version_id.to_string(),
                        plan_id: c.plan_id.to_string(),
                        plan_name: c.plan_name.clone(),
                        created_at: timestamp(c.created_at),
                        pending_since: c.pending_since.map(timestamp),
                        bytes: c.bytes,
                        state: c.state.clone(),
                        message: c.message.clone(),
                    });
                }
                _ => {}
            }
        }
        // Plans that use it without copies yet, and the retention each one applies.
        for plan in self.ctx.plans.list().await? {
            let Some(target) = plan.targets().get(id) else {
                continue;
            };
            let entry = usage
                .entry(plan.id())
                .or_insert_with(|| DestinationPlanUsageDto {
                    plan_id: plan.id().to_string(),
                    plan_name: plan.name().as_str().to_owned(),
                    server_name: String::new(),
                    role: target.role().as_str().to_owned(),
                    versions: 0,
                    bytes: 0,
                    pending: 0,
                    retention_label: String::new(),
                });
            entry.role = target.role().as_str().to_owned();
            entry.retention_label = retention_label(target.retention_or(plan.retention()));
        }
        let aggregate = self.ctx.destinations.get(id).await?;
        let volume = aggregate
            .as_ref()
            .and_then(|d| d.location().volume().cloned())
            .and_then(|v| mounted_volume(&*self.ctx.volumes, &v))
            .map(|v| VolumeDto::of(&v, Some(id.to_string())));
        Ok(DestinationDetailDto {
            destination,
            plans: usage.into_values().collect(),
            pending,
            volume,
        })
    }
}
