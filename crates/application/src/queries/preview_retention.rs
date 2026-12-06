//! `PreviewRetention`: given a policy and the current versions of a plan, which ones would be
//! kept and which deleted (pure evaluation, nothing is deleted).

use std::sync::Arc;

use arka_domain::shared::PlanId;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::commands::inputs::RetentionInput;
use crate::context::AppContext;
use crate::dto::{RetentionPreviewDto, RetentionPreviewItemDto, timestamp};
use crate::error::AppError;
use crate::format;
use crate::ports::{Clock, PlanRepository, VersionRepository};
use crate::support::{load_plan, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewRetention {
    pub plan_id: String,
    /// `min_keep: None` uses the plan's current value.
    pub retention: RetentionInput,
}

impl Query for PreviewRetention {
    type Output = RetentionPreviewDto;
    const NAME: &'static str = "PreviewRetention";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<PlanId>(&self.plan_id)?;
        self.retention.parse(std::num::NonZeroU32::MIN).map(drop)
    }
}

pub struct PreviewRetentionHandler {
    plans: Arc<dyn PlanRepository>,
    versions: Arc<dyn VersionRepository>,
    clock: Arc<dyn Clock>,
    calendar: Arc<dyn crate::context::FireCalendar>,
}

impl PreviewRetentionHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            plans: ctx.plans.clone(),
            versions: ctx.versions.clone(),
            clock: ctx.clock.clone(),
            calendar: ctx.calendar.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<PreviewRetention> for PreviewRetentionHandler {
    async fn handle(&self, query: PreviewRetention) -> Result<RetentionPreviewDto, AppError> {
        let id: PlanId = parse_id(&query.plan_id)?;
        let plan = load_plan(&*self.plans, id).await?;
        let policy = query.retention.parse(plan.retention().min_keep())?;
        let mut versions: Vec<_> = self
            .versions
            .list_by_plan(id)
            .await?
            .into_iter()
            .filter(|v| v.status().is_available())
            .collect();
        versions.sort_by_key(|v| std::cmp::Reverse((v.created_at(), v.id())));
        let decision = self
            .calendar
            .retention(&policy, &versions, self.clock.now(), None);
        let items: Vec<_> = versions
            .iter()
            .map(|v| {
                let reason = decision
                    .delete
                    .iter()
                    .find(|(d, _)| *d == v.id())
                    .map(|(_, r)| r.as_str().to_owned());
                RetentionPreviewItemDto {
                    version_id: v.id().to_string(),
                    created_at: timestamp(v.created_at()),
                    stored_size: v.stored_size().bytes(),
                    pinned: v.is_pinned(),
                    keep: reason.is_none(),
                    reason,
                }
            })
            .collect();
        let deleted_bytes = items
            .iter()
            .filter(|i| !i.keep)
            .map(|i| i.stored_size)
            .sum();
        let count = |keep: bool| {
            u32::try_from(items.iter().filter(|i| i.keep == keep).count()).unwrap_or(u32::MAX)
        };
        Ok(RetentionPreviewDto {
            label: format::retention_label(&policy),
            kept_count: count(true),
            deleted_count: count(false),
            kept_bytes: decision.kept_size.bytes(),
            deleted_bytes,
            quota_exceeded: decision.quota_exceeded,
            items,
        })
    }
}

#[cfg(test)]
mod tests {
    use arka_time::SignedDuration;
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn shows_what_a_policy_would_keep() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let now = env.clock.now();
        for d in 0..5 {
            env.seed_version(&plan, now - SignedDuration::from_hours(24 * (d)), 100);
        }
        let dto = block_on(env.queries().ask(PreviewRetention {
            plan_id: plan.id().to_string(),
            retention: RetentionInput {
                keep_last: Some(3),
                ..Default::default()
            },
        }))
        .unwrap();
        assert_eq!(dto.label, "Últimas 3 copias");
        assert_eq!((dto.kept_count, dto.deleted_count), (3, 2));
        assert_eq!((dto.kept_bytes, dto.deleted_bytes), (300, 200));
        assert!(dto.items[0].keep && !dto.items[4].keep, "newest first");
        assert_eq!(dto.items[4].reason.as_deref(), Some("retention:keep_rules"));
        assert_eq!(env.versions.all().len(), 5, "nothing is deleted");
    }
}
