//! `StartRestore`: validates a restore request (SDD §6.12), records the job `Queued` and
//! hands it to the executor. Returns the restore id.
//!
//! - Every item names an `Available` version and a target that fits it.
//! - The plan of each target resource is looked up: it gives the safety backup (on by
//!   default, only for items that replace a database or overwrite files of a resource with
//!   a plan) and the "Restaurando" line of the schematic.
//! - No target may be one that another active job still writes (the same database or an
//!   overlapping folder): `restore_target_busy`. The check and the save are serialized, so
//!   two requests at once cannot both pass it.
//! - If the executor refuses the job, it is cancelled (nothing ran).

use std::sync::Arc;

use arka_domain::restore::{NewRestoreItem, RestoreJob};
use arka_domain::shared::{RestoreId, RestoreItemId};
use async_trait::async_trait;

use super::restore_inputs::{RestoreItemInput, ensure_targets_free, plan_items};
use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::execution::RestoreContext;
use crate::ports::{
    Clock, PlanRepository, RestoreExecutor, RestoreRepository, ServerRepository, VersionRepository,
};
use crate::support::parse_time;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct StartRestore {
    pub items: Vec<RestoreItemInput>,
    /// "Restaurar el servidor a un momento": the instant chosen (RFC 3339).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub point_in_time: Option<String>,
    /// Back up the current state first (the UI switch, on by default).
    pub safety_backup: bool,
}

impl Command for StartRestore {
    type Output = RestoreId;
    const NAME: &'static str = "StartRestore";
    /// The executor must see the queued job as soon as it is submitted.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_time("point_in_time", self.point_in_time.as_deref())?;
        for item in &self.items {
            item.target.to_domain()?;
        }
        Ok(())
    }
}

pub struct StartRestoreHandler {
    servers: Arc<dyn ServerRepository>,
    plans: Arc<dyn PlanRepository>,
    versions: Arc<dyn VersionRepository>,
    restores: Arc<dyn RestoreRepository>,
    executor: Arc<dyn RestoreExecutor>,
    clock: Arc<dyn Clock>,
    /// With destinations: an encrypted copy needs its destination unlocked (SDD §16.1).
    storage: Option<crate::storage::StorageContext>,
    /// Serializes "is the target free?" and the save of the job.
    admission: futures::lock::Mutex<()>,
}

impl StartRestoreHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, restore: &RestoreContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            plans: ctx.plans.clone(),
            versions: ctx.versions.clone(),
            restores: ctx.restores.clone(),
            executor: restore.executor.clone(),
            clock: ctx.clock.clone(),
            storage: None,
            admission: futures::lock::Mutex::new(()),
        }
    }

    #[must_use]
    pub fn with_storage(mut self, storage: crate::storage::StorageContext) -> Self {
        self.storage = Some(storage);
        self
    }
}

#[async_trait]
impl CommandHandler<StartRestore> for StartRestoreHandler {
    async fn handle(&self, cmd: StartRestore) -> Result<RestoreId, AppError> {
        let point_in_time = parse_time("point_in_time", cmd.point_in_time.as_deref())?;
        let planned = plan_items(&*self.versions, &*self.servers, &*self.plans, &cmd.items).await?;
        if let Some(storage) = &self.storage {
            for p in &planned {
                crate::storage::support::ensure_readable(storage, &p.version).await?;
            }
        }
        let items: Vec<NewRestoreItem<'_>> = planned
            .iter()
            .map(|p| NewRestoreItem {
                id: RestoreItemId::new(),
                version: &p.version,
                target: p.target.clone(),
                target_server: p.server.as_ref(),
                resource_plan: p.resource_plan.as_ref().map(|plan| plan.id()),
            })
            .collect();
        let _admission = self.admission.lock().await;
        ensure_targets_free(&*self.restores, planned.iter().map(|p| &p.target)).await?;
        let id = RestoreId::new();
        let mut job = RestoreJob::queue(
            id,
            items,
            point_in_time,
            cmd.safety_backup,
            self.clock.now(),
        )?;
        self.restores.save(&mut job).await?;
        if let Err(e) = self.executor.submit(id) {
            tracing::error!(restore_id = %id, error = %e, "executor rejected the restore");
            job.cancel(self.clock.now())?;
            self.restores.save(&mut job).await?;
            return Err(e);
        }
        tracing::info!(restore_id = %id, items = job.items().len(), safety = job.safety_backup().is_on(), "restore queued");
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::execution::{ErrorCode, RunError, RunErrorKind};
    use arka_domain::restore::RestoreState;
    use arka_domain::shared::RestoreId;
    use arka_time::SignedDuration;
    use futures::executor::block_on;

    use super::*;
    use crate::commands::restore_inputs::RestoreTargetInput;
    use crate::dto::{AccessKindDto, ConflictPolicyDto, DbRestoreModeDto};
    use crate::testing::{TestEnv, mysql_access, sftp_access};

    fn replace(server: &str, db: &str, typed: &str) -> RestoreTargetInput {
        RestoreTargetInput::Database {
            server_id: server.into(),
            access: None,
            database: db.into(),
            mode: DbRestoreModeDto::ReplaceExisting,
            confirmed_name: Some(typed.into()),
            tables: None,
            file: None,
        }
    }

    #[test]
    fn a_database_target_without_access_restores_with_the_engine_of_its_version() {
        use arka_domain::inventory::{Access, Port, SecretRef, TlsMode, Username};
        use arka_domain::restore::RestoreTarget;
        use arka_domain::tasks::{DbName, Source, TableSelection};
        let env = TestEnv::new();
        let pg = Access::Postgres {
            port: Port::POSTGRES,
            user: Username::new("backup").unwrap(),
            secret: SecretRef::new("arka/pg-01/pg").unwrap(),
            tls: TlsMode::Preferred,
            tunnel: None,
            certificate: None,
        };
        let server = env.seed_server("pg-01", vec![pg]);
        let plan = env.seed_source_plan(
            &server,
            "crm (PostgreSQL)",
            Source::Database {
                access: arka_domain::inventory::AccessKind::Postgres,
                database: DbName::new("crm").unwrap(),
                selection: TableSelection::all(),
                container: None,
                file: None,
            },
        );
        let version = env.seed_version(&plan, env.clock.now() - SignedDuration::from_hours(1), 10);
        let id = block_on(env.restore_commands().dispatch(StartRestore {
            items: vec![RestoreItemInput {
                version_id: version.id().to_string(),
                target: replace(&server.id().to_string(), "crm", "crm"),
            }],
            point_in_time: None,
            safety_backup: false,
        }))
        .unwrap();
        let job = env.restore_job(id);
        let RestoreTarget::Database { access, .. } = job.items()[0].target() else {
            panic!("database target expected")
        };
        assert_eq!(*access, arka_domain::inventory::AccessKind::Postgres);
    }

    #[test]
    fn queues_the_job_with_its_safety_backup_and_submits_it() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access(), sftp_access(None)]);
        let db_plan = env.seed_db_plan(&server, "shop");
        let files_plan = env.seed_files_plan(&server, "/var/www");
        let db_v = env.seed_version(
            &db_plan,
            env.clock.now() - SignedDuration::from_hours(2),
            10,
        );
        let files_v = env.seed_version(
            &files_plan,
            env.clock.now() - SignedDuration::from_hours(1),
            10,
        );
        let id = block_on(env.restore_commands().dispatch(StartRestore {
            items: vec![
                RestoreItemInput {
                    version_id: db_v.id().to_string(),
                    target: replace(&server.id().to_string(), "shop", "shop"),
                },
                RestoreItemInput {
                    version_id: files_v.id().to_string(),
                    target: RestoreTargetInput::ServerFiles {
                        server_id: server.id().to_string(),
                        access: AccessKindDto::Sftp,
                        root: "/var/www/html".into(),
                        conflict: ConflictPolicyDto::Overwrite,
                        subset: vec![],
                    },
                },
            ],
            point_in_time: Some("2026-11-26T03:00:00Z".into()),
            safety_backup: true,
        }))
        .unwrap();
        let job = env.restore_job(id);
        assert_eq!(job.state(), RestoreState::Queued);
        assert_eq!(job.items().len(), 2);
        assert_eq!(job.items()[0].resource_plan(), Some(db_plan.id()));
        assert_eq!(job.items()[1].resource_plan(), Some(files_plan.id()));
        assert_eq!(job.safety_plans(), vec![db_plan.id(), files_plan.id()]);
        assert!(job.point_in_time().is_some());
        assert_eq!(env.restore.executor.submitted(), vec![id]);
        assert_eq!(env.events_named("RestoreQueued"), 1);
    }

    #[test]
    fn the_safety_backup_only_covers_the_items_that_will_run() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access(), sftp_access(None)]);
        let db_plan = env.seed_db_plan(&server, "shop");
        let files_plan = env.seed_files_plan(&server, "/var/www");
        let db_v = env.seed_version(&db_plan, env.clock.now(), 10);
        let files_v = env.seed_version(&files_plan, env.clock.now(), 10);
        let sid = server.id().to_string();
        let id = block_on(env.restore_commands().dispatch(StartRestore {
            items: vec![
                RestoreItemInput {
                    version_id: db_v.id().to_string(),
                    target: RestoreTargetInput::Database {
                        server_id: sid.clone(),
                        access: None,
                        database: "shop".into(),
                        mode: DbRestoreModeDto::CreateNew,
                        confirmed_name: None,
                        tables: None,
                        file: None,
                    },
                },
                RestoreItemInput {
                    version_id: files_v.id().to_string(),
                    target: RestoreTargetInput::ServerFiles {
                        server_id: sid,
                        access: AccessKindDto::Sftp,
                        root: "/var/www/html".into(),
                        conflict: ConflictPolicyDto::Overwrite,
                        subset: vec![],
                    },
                },
            ],
            point_in_time: None,
            safety_backup: true,
        }))
        .unwrap();
        let mut job = env.restore_job(id);
        job.start(env.clock.now()).unwrap();
        let failed = job.items()[0].id();
        job.fail_item(
            failed,
            RunError::new(
                RunErrorKind::Permanent,
                ErrorCode::new("Test").unwrap(),
                "boom",
            ),
            env.clock.now(),
        )
        .unwrap();
        assert_eq!(job.safety_plans(), vec![files_plan.id()]);
    }

    #[test]
    fn invalid_requests_are_refused_and_nothing_is_recorded() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let v = env.seed_version(&plan, env.clock.now(), 10);
        let start = |target| {
            block_on(env.restore_commands().dispatch(StartRestore {
                items: vec![RestoreItemInput {
                    version_id: v.id().to_string(),
                    target,
                }],
                point_in_time: None,
                safety_backup: true,
            }))
        };
        // The typed name must match.
        let err = start(replace(&server.id().to_string(), "shop", "shop2")).unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.restoreNotConfirmed");
        // A dump cannot go to a folder.
        let err = start(RestoreTargetInput::LocalFolder {
            path: "/Users/ana/x".into(),
            conflict: ConflictPolicyDto::Skip,
            subset: vec![],
        })
        .unwrap_err();
        assert_eq!(
            err.message_key(),
            "errors.validation.incompatibleRestoreTarget"
        );
        // A deleted version cannot be restored.
        env.seed_deleted(&v);
        let err = start(replace(&server.id().to_string(), "shop", "shop")).unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.versionNotRestorable");
        // Unknown server.
        let err = start(replace(&RestoreId::new().to_string(), "shop", "shop")).unwrap_err();
        assert_eq!(err.code(), "not_found");
        assert!(env.restores.all().is_empty());
        assert!(env.restore.executor.submitted().is_empty());
    }

    #[test]
    fn a_target_that_another_active_job_writes_is_refused() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access(), sftp_access(None)]);
        let db_plan = env.seed_db_plan(&server, "shop");
        let files_plan = env.seed_files_plan(&server, "/var/www");
        let db_v = env.seed_version(&db_plan, env.clock.now(), 10);
        let files_v = env.seed_version(&files_plan, env.clock.now(), 10);
        let sid = server.id().to_string();
        let new_db = |name: &str| RestoreItemInput {
            version_id: db_v.id().to_string(),
            target: RestoreTargetInput::Database {
                server_id: sid.clone(),
                access: None,
                database: name.into(),
                mode: DbRestoreModeDto::CreateNew,
                confirmed_name: None,
                tables: None,
                file: None,
            },
        };
        let files_at = |root: &str| RestoreItemInput {
            version_id: files_v.id().to_string(),
            target: RestoreTargetInput::ServerFiles {
                server_id: sid.clone(),
                access: AccessKindDto::Sftp,
                root: root.into(),
                conflict: ConflictPolicyDto::Skip,
                subset: vec![],
            },
        };
        let start = |items| {
            block_on(env.restore_commands().dispatch(StartRestore {
                items,
                point_in_time: None,
                safety_backup: false,
            }))
        };
        // The first job is queued (still active).
        let first = start(vec![new_db("shop_copy"), files_at("/var/www")]).unwrap();
        // The same new database, or a folder inside the one being restored: refused.
        let err = start(vec![new_db("shop_copy")]).unwrap_err();
        assert_eq!(err.code(), "restore_target_busy");
        assert_eq!(err.message_key(), "errors.conflict.restoreTargetBusy");
        let err = start(vec![files_at("/var/www/html")]).unwrap_err();
        assert_eq!(err.code(), "restore_target_busy");
        assert_eq!(env.restores.all().len(), 1);
        assert_eq!(env.restore.executor.submitted(), vec![first]);
        // Other places are free.
        start(vec![new_db("shop_other"), files_at("/srv/app")]).unwrap();
        // Once the first job ends, its targets are free again.
        let mut job = env.restore_job(first);
        job.cancel(env.clock.now()).unwrap();
        block_on(env.restores.save(&mut job)).unwrap();
        start(vec![new_db("shop_copy")]).unwrap();
    }

    #[test]
    fn a_refused_submission_cancels_the_job() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let v = env.seed_version(&plan, env.clock.now(), 10);
        env.restore.executor.reject_submissions();
        let err = block_on(env.restore_commands().dispatch(StartRestore {
            items: vec![RestoreItemInput {
                version_id: v.id().to_string(),
                target: RestoreTargetInput::Database {
                    server_id: server.id().to_string(),
                    access: None,
                    database: "shop_restaurada".into(),
                    mode: DbRestoreModeDto::CreateNew,
                    confirmed_name: None,
                    tables: None,
                    file: None,
                },
            }],
            point_in_time: None,
            safety_backup: true,
        }))
        .unwrap_err();
        assert_eq!(err.code(), "unavailable");
        let jobs = env.restores.all();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].state(), RestoreState::Cancelled);
    }
}
