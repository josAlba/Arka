//! `GetRestoreDetail`: the result of a restore (a card per item with its rows or files, its
//! warnings and duration, the Gantt of its phases), its safety backup ("Deshacer") and its
//! log (`runs/<restore_id>.log`).

use std::collections::HashMap;
use std::sync::Arc;

use arka_domain::shared::{RestoreId, RunId};
use async_trait::async_trait;

use super::restore_support::{item_dto, restore_summary};
use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::{RestoreDetailDto, RunLogLineDto, SafetyBackupDto};
use crate::error::AppError;
use crate::ports::{
    PlanRepository, RestoreRepository, RunLogReader, ServerRepository, VersionRepository,
};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetRestoreDetail {
    pub restore_id: String,
}

impl Query for GetRestoreDetail {
    type Output = RestoreDetailDto;
    const NAME: &'static str = "GetRestoreDetail";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<RestoreId>(&self.restore_id).map(drop)
    }
}

pub struct GetRestoreDetailHandler {
    restores: Arc<dyn RestoreRepository>,
    servers: Arc<dyn ServerRepository>,
    plans: Arc<dyn PlanRepository>,
    versions: Arc<dyn VersionRepository>,
    logs: Arc<dyn RunLogReader>,
}

impl GetRestoreDetailHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            restores: ctx.restores.clone(),
            servers: ctx.servers.clone(),
            plans: ctx.plans.clone(),
            versions: ctx.versions.clone(),
            logs: ctx.run_logs.clone(),
        }
    }
}

/// The log of a restore shares the folder of the run logs (`<restore_id>.log`).
#[must_use]
pub fn restore_log_id(id: RestoreId) -> RunId {
    RunId::from_uuid(*id.as_uuid())
}

#[async_trait]
impl QueryHandler<GetRestoreDetail> for GetRestoreDetailHandler {
    async fn handle(&self, q: GetRestoreDetail) -> Result<RestoreDetailDto, AppError> {
        let id: RestoreId = parse_id(&q.restore_id)?;
        let job = self
            .restores
            .get(id)
            .await?
            .ok_or_else(|| AppError::not_found("restore", id))?;
        let mut names = HashMap::new();
        for server in job.servers() {
            if let Some(s) = self.servers.get(server).await? {
                names.insert(server, s.name().to_string());
            }
        }
        let mut items = Vec::with_capacity(job.items().len());
        for item in job.items() {
            let version = self.versions.get(item.version()).await?;
            let plan_name = self
                .plans
                .get(item.version_plan())
                .await?
                .map(|p| p.name().to_string())
                .unwrap_or_default();
            items.push(item_dto(item, version.as_ref(), &plan_name, &names));
        }
        let log_id = restore_log_id(id);
        let log = match self.logs.read(log_id).await {
            Ok(lines) => lines.iter().map(RunLogLineDto::from).collect(),
            Err(e) => {
                tracing::warn!(restore_id = %id, error = %e, "restore log not readable");
                Vec::new()
            }
        };
        let safety = job.safety_backup();
        Ok(RestoreDetailDto {
            summary: restore_summary(&job, &names),
            items,
            safety_backup: SafetyBackupDto {
                enabled: safety.is_on(),
                run_ids: safety.runs().iter().map(ToString::to_string).collect(),
                version_ids: safety.versions().iter().map(ToString::to_string).collect(),
            },
            log_path: self.logs.location(log_id),
            log,
        })
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::restore::{ConflictPolicy, NewRestoreItem, RestoreJob, RestoreTarget};
    use arka_domain::shared::RestoreItemId;
    use arka_domain::tasks::RemotePath;
    use arka_time::Timestamp;
    use futures::executor::block_on;

    use super::*;
    use crate::dto::RestoreItemStateDto;
    use crate::ports::{RunLogLevel, RunLogLine};
    use crate::testing::{TestEnv, sftp_access};

    #[test]
    fn detail_has_items_safety_backup_and_log() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![sftp_access(None)]);
        let plan = env.seed_files_plan(&server, "/var/www");
        let v = env.seed_version(&plan, env.clock.now(), 10);
        let mut job = RestoreJob::queue(
            RestoreId::new(),
            vec![NewRestoreItem {
                id: RestoreItemId::new(),
                version: &v,
                target: RestoreTarget::ServerFiles {
                    server: server.id(),
                    access: arka_domain::inventory::AccessKind::Sftp,
                    root: RemotePath::new("/var/www").unwrap(),
                    conflict: ConflictPolicy::Overwrite,
                    subset: vec![],
                },
                target_server: Some(&server),
                resource_plan: Some(plan.id()),
            }],
            None,
            true,
            env.clock.now(),
        )
        .unwrap();
        block_on(env.restores.save(&mut job)).unwrap();
        env.run_logs.push(
            restore_log_id(job.id()),
            RunLogLine {
                at: Timestamp::now(),
                level: RunLogLevel::Info,
                message: "Restauración: inicio".into(),
            },
        );
        let detail = block_on(env.restore_queries().ask(GetRestoreDetail {
            restore_id: job.id().to_string(),
        }))
        .unwrap();
        assert_eq!(detail.summary.servers[0].name, "web-01");
        assert_eq!(detail.items.len(), 1);
        assert_eq!(detail.items[0].state, RestoreItemStateDto::Pending);
        assert_eq!(detail.items[0].plan_name, "/var/www");
        assert!(detail.safety_backup.enabled);
        assert_eq!(detail.log.len(), 1);
        assert!(detail.log_path.ends_with(&format!("{}.log", job.id())));
        assert_eq!(
            block_on(env.restore_queries().ask(GetRestoreDetail {
                restore_id: RestoreId::new().to_string()
            }))
            .unwrap_err()
            .code(),
            "not_found"
        );
    }
}
