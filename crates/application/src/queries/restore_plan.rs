//! `GetRestorePlan`: the step "Cuándo" of the wizard (SDD §14.9). One lane per resource
//! (plan) of a server with its versions, and the version `PointInTimeResolver` picks in each
//! lane at an instant (now by default).

use std::sync::Arc;

use arka_domain::restore::{Lane, PointInTimeResolver, VersionPoint};
use arka_domain::shared::{PlanId, ServerId};
use arka_domain::tasks::SourceKind;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::{RestoreLaneDto, RestorePlanDto, RestoreVersionPointDto, timestamp};
use crate::error::AppError;
use crate::format::contents_label;
use crate::ports::{Clock, PlanRepository, ServerRepository, VersionRepository};
use crate::support::{load_server, parse_id, parse_time};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetRestorePlan {
    pub server_id: String,
    /// The instant of the cursor (RFC 3339); now when absent.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub at: Option<String>,
}

impl Query for GetRestorePlan {
    type Output = RestorePlanDto;
    const NAME: &'static str = "GetRestorePlan";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        parse_time("at", self.at.as_deref()).map(drop)
    }
}

pub struct GetRestorePlanHandler {
    servers: Arc<dyn ServerRepository>,
    plans: Arc<dyn PlanRepository>,
    versions: Arc<dyn VersionRepository>,
    clock: Arc<dyn Clock>,
}

impl GetRestorePlanHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            plans: ctx.plans.clone(),
            versions: ctx.versions.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetRestorePlan> for GetRestorePlanHandler {
    async fn handle(&self, q: GetRestorePlan) -> Result<RestorePlanDto, AppError> {
        let server_id: ServerId = parse_id(&q.server_id)?;
        let server = load_server(&*self.servers, server_id).await?;
        let at = parse_time("at", q.at.as_deref())?.unwrap_or_else(|| self.clock.now());
        let mut plans = self.plans.list_by_server(server_id).await?;
        // The database lane above the files lane.
        plans.sort_by_key(|p| {
            (
                p.source().kind() != SourceKind::Database,
                p.name().to_string(),
            )
        });
        let mut lanes: Vec<Lane<PlanId>> = Vec::with_capacity(plans.len());
        let mut dtos = Vec::with_capacity(plans.len());
        for plan in &plans {
            let mut versions = self.versions.list_by_plan(plan.id()).await?;
            versions.sort_by_key(|v| (v.created_at(), v.id()));
            lanes.push(Lane {
                resource: plan.id(),
                versions: versions
                    .iter()
                    .map(|v| VersionPoint {
                        id: v.id(),
                        created_at: v.created_at(),
                        restorable: v.status().is_available(),
                    })
                    .collect(),
            });
            let (_, access, title) = plan.source().resource_identity();
            dtos.push(RestoreLaneDto {
                plan_id: plan.id().to_string(),
                plan_name: plan.name().to_string(),
                kind: plan.source().kind().into(),
                access: access.into(),
                title: title.to_owned(),
                versions: versions
                    .iter()
                    .map(|v| RestoreVersionPointDto {
                        id: v.id().to_string(),
                        created_at: timestamp(v.created_at()),
                        stored_size: v.stored_size().bytes(),
                        original_size: v.original_size().bytes(),
                        pinned: v.is_pinned(),
                        status: (&v.status()).into(),
                        restorable: v.status().is_available(),
                        contents: contents_label(v.contents()),
                        warnings: v.warnings(),
                    })
                    .collect(),
                selected_version_id: None,
            });
        }
        let resolution = PointInTimeResolver::resolve(at, &lanes);
        for (dto, pick) in dtos.iter_mut().zip(&resolution.picks) {
            dto.selected_version_id = pick.version.map(|v| v.id.to_string());
        }
        Ok(RestorePlanDto {
            server_id: server_id.to_string(),
            server_name: server.name().to_string(),
            at: timestamp(at),
            lanes: dtos,
            gap_seconds: resolution.gap.and_then(|g| u64::try_from(g.as_secs()).ok()),
            gap_warning: resolution.warns(),
        })
    }
}

#[cfg(test)]
mod tests {
    use arka_time::SignedDuration;
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access, sftp_access};

    #[test]
    fn lanes_pick_the_last_version_before_the_instant() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access(), sftp_access(None)]);
        let db = env.seed_db_plan(&server, "shop");
        let files = env.seed_files_plan(&server, "/var/www");
        let now = env.clock.now();
        let db_old = env.seed_version(&db, now - SignedDuration::from_hours(30), 10);
        let db_new = env.seed_version(&db, now - SignedDuration::from_hours(6), 10);
        let files_v = env.seed_version(&files, now - SignedDuration::from_hours(4), 10);
        let deleted = env.seed_version(&files, now - SignedDuration::from_hours(1), 10);
        env.seed_deleted(&deleted);
        let plan = block_on(env.restore_queries().ask(GetRestorePlan {
            server_id: server.id().to_string(),
            at: None,
        }))
        .unwrap();
        assert_eq!(plan.server_name, "web-01");
        assert_eq!(plan.lanes.len(), 2);
        assert_eq!(plan.lanes[0].plan_id, db.id().to_string(), "database first");
        assert_eq!(plan.lanes[0].versions.len(), 2);
        assert_eq!(
            plan.lanes[0].selected_version_id,
            Some(db_new.id().to_string())
        );
        // The deleted version is drawn but never picked.
        assert_eq!(plan.lanes[1].versions.len(), 2);
        assert!(!plan.lanes[1].versions[1].restorable);
        assert_eq!(
            plan.lanes[1].selected_version_id,
            Some(files_v.id().to_string())
        );
        assert_eq!(plan.gap_seconds, Some(2 * 3600));
        assert!(plan.gap_warning);
        // At an earlier instant only the old dump exists.
        let earlier = block_on(env.restore_queries().ask(GetRestorePlan {
            server_id: server.id().to_string(),
            at: Some(timestamp(now - SignedDuration::from_hours(20))),
        }))
        .unwrap();
        assert_eq!(
            earlier.lanes[0].selected_version_id,
            Some(db_old.id().to_string())
        );
        assert_eq!(earlier.lanes[1].selected_version_id, None);
        assert!(!earlier.gap_warning);
        assert!(
            block_on(env.restore_queries().ask(GetRestorePlan {
                server_id: "x".into(),
                at: None
            }))
            .is_err()
        );
    }
}
