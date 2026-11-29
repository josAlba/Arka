//! What the restore queries (and the restore projector of the infrastructure) share: the
//! DTOs of a job and the resources being restored.

use std::collections::{HashMap, HashSet};

use arka_domain::catalog::BackupVersion;
use arka_domain::restore::{ItemState, RestoreItem, RestoreJob, RestoreTarget};
use arka_domain::shared::ServerId;
use arka_domain::tasks::{SourceKind, TableFilter};

use crate::dto::{
    RestoreItemDto, RestoreServerDto, RestoreSummaryDto, RestoreTargetDto, error_dto, timestamp,
};
use crate::error::AppError;
use crate::ports::RestoreRepository;

/// Plans whose resource a running restore item writes into (`lineState = 'restoring'`).
pub(crate) async fn restoring_plans(
    restores: &dyn RestoreRepository,
) -> Result<HashSet<String>, AppError> {
    Ok(restores
        .list_active()
        .await?
        .iter()
        .flat_map(|job| job.items().iter())
        .filter(|i| i.is_running())
        .filter_map(RestoreItem::resource_plan)
        .map(|p| p.to_string())
        .collect())
}

fn server_name(names: &HashMap<ServerId, String>, id: ServerId) -> String {
    names
        .get(&id)
        .cloned()
        .unwrap_or_else(|| "servidor desconocido".to_owned())
}

/// The target as shown to the user.
#[must_use]
pub fn target_dto(target: &RestoreTarget, names: &HashMap<ServerId, String>) -> RestoreTargetDto {
    match target {
        RestoreTarget::Database {
            server,
            access,
            database,
            mode,
            tables,
            file,
        } => RestoreTargetDto::Database {
            file: file.as_ref().map(ToString::to_string),
            server_id: server.to_string(),
            server_name: server_name(names, *server),
            access: (*access).into(),
            database: database.to_string(),
            mode: mode.into(),
            tables: match tables {
                TableFilter::All => None,
                TableFilter::Only(list) => Some(list.iter().map(ToString::to_string).collect()),
            },
        },
        RestoreTarget::LocalFolder {
            path,
            conflict,
            subset,
        } => RestoreTargetDto::LocalFolder {
            path: path.to_string(),
            conflict: (*conflict).into(),
            subset: subset.iter().map(ToString::to_string).collect(),
        },
        RestoreTarget::ServerFiles {
            server,
            access,
            root,
            conflict,
            subset,
        } => RestoreTargetDto::ServerFiles {
            server_id: server.to_string(),
            server_name: server_name(names, *server),
            access: (*access).into(),
            root: root.to_string(),
            conflict: (*conflict).into(),
            subset: subset.iter().map(ToString::to_string).collect(),
        },
    }
}

/// "BD shop", "ficheros /var/www".
fn item_title(item: &RestoreItem) -> String {
    match item.target() {
        RestoreTarget::Database { database, .. } => format!("BD {database}"),
        RestoreTarget::LocalFolder { path, .. } => format!("ficheros → {path}"),
        RestoreTarget::ServerFiles { root, .. } => format!("ficheros {root}"),
    }
}

/// A row of the history.
#[must_use]
pub fn restore_summary(job: &RestoreJob, names: &HashMap<ServerId, String>) -> RestoreSummaryDto {
    let count = |pred: fn(&ItemState) -> bool| {
        u32::try_from(job.items().iter().filter(|i| pred(i.state())).count()).unwrap_or(u32::MAX)
    };
    let mut kinds = Vec::new();
    for kind in job.items().iter().map(RestoreItem::version_kind) {
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    kinds.sort_by_key(|k| *k != SourceKind::Database);
    RestoreSummaryDto {
        id: job.id().to_string(),
        created_at: timestamp(job.created_at()),
        started_at: job.started_at().map(timestamp),
        finished_at: job.finished_at().map(timestamp),
        duration_ms: match (job.started_at(), job.finished_at()) {
            (Some(s), Some(f)) => u64::try_from((f - s).num_milliseconds()).ok(),
            _ => None,
        },
        state: job.state().into(),
        point_in_time: job.point_in_time().map(timestamp),
        servers: job
            .servers()
            .into_iter()
            .map(|id| RestoreServerDto {
                id: id.to_string(),
                name: server_name(names, id),
            })
            .collect(),
        kinds: kinds.into_iter().map(Into::into).collect(),
        items: u32::try_from(job.items().len()).unwrap_or(u32::MAX),
        succeeded: count(|s| matches!(s, ItemState::Succeeded)),
        failed: count(|s| matches!(s, ItemState::Failed(_))),
        title: job
            .items()
            .iter()
            .map(item_title)
            .collect::<Vec<_>>()
            .join(" + "),
        safety_version_ids: job
            .safety_backup()
            .versions()
            .iter()
            .map(ToString::to_string)
            .collect(),
    }
}

/// An item with its result. `version` and `plan_name` describe the restored version (absent
/// if it is no longer in the registry).
#[must_use]
pub fn item_dto(
    item: &RestoreItem,
    version: Option<&BackupVersion>,
    plan_name: &str,
    names: &HashMap<ServerId, String>,
) -> RestoreItemDto {
    let outcome = item.outcome();
    RestoreItemDto {
        id: item.id().to_string(),
        version_id: item.version().to_string(),
        version_file: version
            .map(|v| v.file().file_name().to_owned())
            .unwrap_or_default(),
        version_created_at: version
            .map(|v| timestamp(v.created_at()))
            .unwrap_or_default(),
        kind: item.version_kind().into(),
        plan_id: item.version_plan().to_string(),
        plan_name: plan_name.to_owned(),
        target: target_dto(item.target(), names),
        resource_plan_id: item.resource_plan().map(|p| p.to_string()),
        state: item.state().into(),
        phase: match item.state() {
            ItemState::Running(p) => Some((*p).into()),
            _ => item.current_phase().map(Into::into),
        },
        phases: item.phases().iter().map(Into::into).collect(),
        error: item.error().map(error_dto),
        warnings: item.warnings(),
        restored_items: outcome.items,
        restored_bytes: outcome.bytes.bytes(),
        skipped: outcome.skipped,
        duration_ms: item
            .duration()
            .and_then(|d| u64::try_from(d.num_milliseconds()).ok()),
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::restore::{ConflictPolicy, NewRestoreItem};
    use arka_domain::shared::{RestoreId, RestoreItemId};
    use arka_domain::tasks::RemotePath;

    use super::*;
    use crate::dto::{RestoreStateDto, SourceKindDto};
    use crate::testing::{TestEnv, sftp_access};

    /// While an item writes into a resource, its line is "Restaurando" (it beats copying).
    #[test]
    fn the_schematic_shows_restoring_lines() {
        use arka_domain::inventory::ServerHealth;
        use arka_domain::restore::RestorePhase;
        use futures::executor::block_on;

        use crate::dto::LineState;
        use crate::ports::RestoreRepository;
        use crate::queries::GetSchematic;
        use crate::testing::{resource_row, server_row};

        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![sftp_access(None)]);
        let plan = env.seed_files_plan(&server, "/var/www");
        let v = env.seed_version(&plan, env.clock.now(), 10);
        let row = server_row("web-01", ServerHealth::Online);
        let mut writing = resource_row(&row, "/var/www");
        writing.plan_id = plan.id();
        let other = resource_row(&row, "shop");
        env.reader.set(vec![row], vec![writing, other]);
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
            false,
            env.clock.now(),
        )
        .unwrap();
        block_on(env.restores.save(&mut job)).unwrap();
        let states = |env: &TestEnv| {
            block_on(env.queries().ask(GetSchematic))
                .unwrap()
                .resources
                .iter()
                .map(|r| (r.id.clone(), r.line_state))
                .collect::<Vec<_>>()
        };
        // Queued: not writing yet.
        assert!(states(&env).iter().all(|(_, s)| *s != LineState::Restoring));
        job.start(env.clock.now()).unwrap();
        job.begin_item_phase(
            job.items()[0].id(),
            RestorePhase::Restoring,
            env.clock.now(),
        )
        .unwrap();
        block_on(env.restores.save(&mut job)).unwrap();
        let now = states(&env);
        assert_eq!(
            now.iter()
                .find(|(id, _)| *id == plan.id().to_string())
                .unwrap()
                .1,
            LineState::Restoring
        );
        assert_eq!(
            now.iter()
                .filter(|(_, s)| *s == LineState::Restoring)
                .count(),
            1
        );
    }

    #[test]
    fn summaries_name_the_items_and_their_servers() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![sftp_access(None)]);
        let plan = env.seed_files_plan(&server, "/var/www");
        let v = env.seed_version(&plan, env.clock.now(), 10);
        let job = RestoreJob::queue(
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
        let names = HashMap::from([(server.id(), "web-01".to_owned())]);
        let s = restore_summary(&job, &names);
        assert_eq!(s.title, "ficheros /var/www");
        assert_eq!(s.servers[0].name, "web-01");
        assert_eq!(s.state, RestoreStateDto::Queued);
        assert_eq!(s.kinds, vec![SourceKindDto::Files]);
        let item = item_dto(&job.items()[0], Some(&v), "www", &names);
        assert_eq!(item.version_file, v.file().file_name());
        assert_eq!(item.resource_plan_id, Some(plan.id().to_string()));
        assert!(
            matches!(item.target, RestoreTargetDto::ServerFiles { ref server_name, .. } if server_name == "web-01")
        );
    }
}
