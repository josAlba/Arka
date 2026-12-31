//! `PreviewRestore`: what a restore request would do, for the steps "Dónde" and "Resumen"
//! of the wizard (SDD §14.9): problems per item, whether a database exists, how many files
//! already exist at the target (conflicts), what would be written and whether a safety
//! backup would run. Reads only (the target tree is listed, nothing is written).

use std::collections::HashSet;
use std::sync::Arc;

use arka_domain::inventory::{Access, Host};
use arka_domain::restore::{NewRestoreItem, RestoreJob, RestoreTarget};
use arka_domain::shared::{RestoreId, RestoreItemId, ServerId};
use arka_domain::tasks::{Glob, TableFilter};
use async_trait::async_trait;
use futures::StreamExt;
use tokio_util::sync::CancellationToken;

use super::restore_contents::{open_version, tables_of};
use crate::bus::{Query, QueryHandler};
use crate::commands::restore_inputs::{
    PlannedItem, RestoreItemInput, ensure_targets_free, plan_items,
};
use crate::context::AppContext;
use crate::dto::{RestoreItemPreviewDto, RestorePreviewDto};
use crate::error::AppError;
use crate::execution::{RESTORE_CONNECT_TIMEOUT, RestoreContext};
use crate::ports::{
    ArchiveEntryKind, ArchiveReader, Clock, ConnectorRegistry, DestinationStore, FileFilter,
    PlanRepository, ResolvedAccess, RestoreRegistry, RestoreRepository, SecretStore,
    ServerRepository, VersionRepository,
};
use crate::space::ports::SpaceGauge;
use crate::support::resolve_access;

/// Conflicting paths returned at most.
const SAMPLES: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewRestore {
    pub items: Vec<RestoreItemInput>,
    pub safety_backup: bool,
}

impl Query for PreviewRestore {
    type Output = RestorePreviewDto;
    const NAME: &'static str = "PreviewRestore";
}

pub struct PreviewRestoreHandler {
    servers: Arc<dyn ServerRepository>,
    plans: Arc<dyn PlanRepository>,
    versions: Arc<dyn VersionRepository>,
    restores: Arc<dyn RestoreRepository>,
    secrets: Arc<dyn SecretStore>,
    connectors: Arc<ConnectorRegistry>,
    destination: Arc<dyn DestinationStore>,
    clock: Arc<dyn Clock>,
    registry: Arc<RestoreRegistry>,
    archives: Arc<dyn ArchiveReader>,
    space: Option<Arc<dyn SpaceGauge>>,
}

impl PreviewRestoreHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, restore: &RestoreContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            plans: ctx.plans.clone(),
            versions: ctx.versions.clone(),
            restores: ctx.restores.clone(),
            secrets: ctx.secrets.clone(),
            connectors: ctx.connectors.clone(),
            destination: ctx.destination.clone(),
            clock: ctx.clock.clone(),
            registry: restore.registry.clone(),
            archives: restore.archives.clone(),
            space: restore.space.clone(),
        }
    }

    async fn connect(&self, planned: &PlannedItem) -> Result<ResolvedAccess, AppError> {
        match &planned.server {
            None => Ok(ResolvedAccess::new(
                ServerId::new(),
                Host::parse("localhost")?,
                Access::local(),
                RESTORE_CONNECT_TIMEOUT,
                Vec::new(),
            )),
            Some(server) => {
                let kind = planned.target.access();
                let access = server
                    .effective_access(kind)
                    .ok_or(arka_domain::DomainError::AccessNotFound(kind.as_str()))?;
                Ok(resolve_access(
                    &*self.secrets,
                    server.id(),
                    server.host(),
                    &access,
                    RESTORE_CONNECT_TIMEOUT,
                )
                .await?)
            }
        }
    }

    async fn preview(
        &self,
        planned: &PlannedItem,
        dto: &mut RestoreItemPreviewDto,
    ) -> Result<(), AppError> {
        let conn = self.connect(planned).await?;
        let archive = open_version(&*self.destination, &*self.archives, &planned.version).await?;
        match &planned.target {
            RestoreTarget::Database {
                access,
                database,
                tables,
                ..
            } => {
                let restorer = self.registry.restorer(*access)?;
                dto.database_exists = Some(restorer.database_exists(&conn, database).await?);
                let all = tables_of(&*archive).await?;
                dto.writes = match tables {
                    TableFilter::All => u64::try_from(all.len()).unwrap_or(u64::MAX),
                    TableFilter::Only(list) => u64::try_from(list.len()).unwrap_or(u64::MAX),
                };
                dto.bytes = planned.version.original_size().bytes();
            }
            RestoreTarget::LocalFolder {
                path: root, subset, ..
            }
            | RestoreTarget::ServerFiles { root, subset, .. } => {
                let files: Vec<(String, u64)> = archive
                    .entries()
                    .iter()
                    .filter(|e| e.kind == ArchiveEntryKind::File)
                    .filter_map(|e| {
                        let rel = e.path.strip_prefix("files/")?;
                        in_subset(rel, subset).then(|| (rel.to_owned(), e.size))
                    })
                    .collect();
                dto.writes = u64::try_from(files.len()).unwrap_or(u64::MAX);
                dto.bytes = files.iter().map(|(_, s)| s).sum();
                let existing = self.existing(&conn, planned.target.access(), root).await?;
                let writer = self.registry.writer(planned.target.access())?;
                let conflicts: Vec<&String> = files
                    .iter()
                    .map(|(rel, _)| rel)
                    .filter(|rel| {
                        // The name it is written with (another one on Windows for `a:b`).
                        let renamed = writer.renamed(&conn, rel);
                        existing.contains(renamed.as_deref().unwrap_or(rel))
                    })
                    .collect();
                dto.conflicts = u64::try_from(conflicts.len()).unwrap_or(u64::MAX);
                dto.conflict_samples = conflicts.into_iter().take(SAMPLES).cloned().collect();
            }
        }
        if let Some(gauge) = &self.space
            && let Some((path, reading)) = space_at(&**gauge, planned).await
        {
            dto.free_bytes = Some(reading.free().bytes());
            dto.space_path = Some(path.to_string());
            dto.insufficient_space = dto.bytes > reading.free().bytes();
        }
        Ok(())
    }

    /// Relative paths of the files already at the target (empty if the folder is new).
    async fn existing(
        &self,
        conn: &ResolvedAccess,
        access: arka_domain::inventory::AccessKind,
        root: &arka_domain::tasks::RemotePath,
    ) -> Result<HashSet<String>, AppError> {
        let source = self.connectors.file_source(access)?;
        let filter = FileFilter {
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            // What is at the target, all of it: an ignore file there is not about the copy.
            ignore: arka_domain::tasks::FileSelectionOptions::none(),
        };
        let mut stream = match source
            .list(conn, root, &filter, &CancellationToken::new())
            .await
        {
            Ok(listing) => listing.entries,
            Err(e) if e.is_not_found() => return Ok(HashSet::new()),
            Err(e) => return Err(e.into()),
        };
        let mut out = HashSet::new();
        while let Some(entry) = stream.next().await {
            match entry {
                Ok(entry) => {
                    out.insert(entry.relative);
                }
                Err(e) if e.is_not_found() => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(out)
    }
}

fn in_subset(rel: &str, subset: &[Glob]) -> bool {
    if subset.is_empty() {
        return true;
    }
    let mut prefix = String::new();
    rel.split('/').any(|part| {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        subset.iter().any(|g| g.is_match(&prefix))
    })
}

/// The free space where an item writes: the data folder of a database, the target folder (or
/// its nearest parent) of files. `None` when it cannot be measured.
pub(crate) async fn space_at(
    gauge: &dyn SpaceGauge,
    planned: &PlannedItem,
) -> Option<(arka_domain::ops::SpacePath, arka_domain::ops::SpaceReading)> {
    match (&planned.target, &planned.server) {
        (RestoreTarget::Database { access, .. }, Some(server)) => {
            gauge.free_for_database(server, *access).await
        }
        (RestoreTarget::ServerFiles { root, .. }, Some(server)) => {
            gauge.free_at(Some(server), root.as_str()).await
        }
        (RestoreTarget::LocalFolder { path, .. }, _) => gauge.free_at(None, path.as_str()).await,
        _ => None,
    }
}

fn problem(dto: &mut RestoreItemPreviewDto, e: &AppError) {
    dto.problem_key = Some(e.message_key().to_owned());
    dto.problem_details = Some(e.details());
}

#[async_trait]
impl QueryHandler<PreviewRestore> for PreviewRestoreHandler {
    async fn handle(&self, q: PreviewRestore) -> Result<RestorePreviewDto, AppError> {
        let mut items = Vec::with_capacity(q.items.len());
        let mut planned_ok: Vec<PlannedItem> = Vec::new();
        for (index, input) in q.items.iter().enumerate() {
            let mut dto = RestoreItemPreviewDto {
                index: u32::try_from(index).unwrap_or(u32::MAX),
                problem_key: None,
                problem_details: None,
                database_exists: None,
                conflicts: 0,
                conflict_samples: Vec::new(),
                writes: 0,
                bytes: 0,
                destructive: false,
                safety_plan_id: None,
                free_bytes: None,
                space_path: None,
                insufficient_space: false,
            };
            match plan_items(
                &*self.versions,
                &*self.servers,
                &*self.plans,
                std::slice::from_ref(input),
            )
            .await
            {
                Ok(mut planned) => {
                    let planned = planned.remove(0);
                    dto.destructive = planned.target.is_destructive();
                    dto.safety_plan_id = planned
                        .resource_plan
                        .as_ref()
                        .filter(|_| planned.target.is_destructive())
                        .map(|p| p.id().to_string());
                    // The item on its own (kind, confirmation, access).
                    let alone = RestoreJob::queue(
                        RestoreId::new(),
                        vec![NewRestoreItem {
                            id: RestoreItemId::new(),
                            version: &planned.version,
                            target: planned.target.clone(),
                            target_server: planned.server.as_ref(),
                            resource_plan: None,
                        }],
                        None,
                        false,
                        self.clock.now(),
                    );
                    match alone {
                        Err(e) => problem(&mut dto, &e.into()),
                        Ok(_) => {
                            // Another active job writes there (`StartRestore` refuses it).
                            let free =
                                ensure_targets_free(&*self.restores, [&planned.target]).await;
                            if let Err(e) = free {
                                problem(&mut dto, &e);
                            } else if let Err(e) = self.preview(&planned, &mut dto).await {
                                problem(&mut dto, &e);
                            }
                            planned_ok.push(planned);
                        }
                    }
                }
                Err(e) => problem(&mut dto, &e),
            }
            items.push(dto);
        }
        // The request as a whole (two items to the same place…).
        let whole = RestoreJob::queue(
            RestoreId::new(),
            planned_ok
                .iter()
                .map(|p| NewRestoreItem {
                    id: RestoreItemId::new(),
                    version: &p.version,
                    target: p.target.clone(),
                    target_server: p.server.as_ref(),
                    resource_plan: p.resource_plan.as_ref().map(|plan| plan.id()),
                })
                .collect(),
            None,
            q.safety_backup,
            self.clock.now(),
        );
        let (problem_key, safety_backup) = match &whole {
            Ok(job) => (None, job.safety_backup().is_on()),
            Err(e) if planned_ok.is_empty() => (
                (!q.items.is_empty() && items.iter().all(|i| i.problem_key.is_some()))
                    .then(|| AppError::from(e.clone()).message_key().to_owned()),
                false,
            ),
            Err(e) => (
                Some(AppError::from(e.clone()).message_key().to_owned()),
                false,
            ),
        };
        Ok(RestorePreviewDto {
            total_bytes: items.iter().map(|i| i.bytes).sum(),
            items,
            problem_key,
            safety_backup,
        })
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::commands::restore_inputs::RestoreTargetInput;
    use crate::dto::{AccessKindDto, ConflictPolicyDto, DbRestoreModeDto};
    use crate::testing::{FakeEntry, TestEnv, mysql_access, sftp_access};

    #[test]
    fn counts_conflicts_and_reports_problems_per_item() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access(), sftp_access(None)]);
        let db_plan = env.seed_db_plan(&server, "shop");
        let files_plan = env.seed_files_plan(&server, "/var/www");
        let db_v = env.seed_restorable_version(
            &db_plan,
            &[FakeEntry::file(
                "db/shop.sql",
                b"--\n-- Table structure for table `a`\n--\n",
            )],
        );
        let files_v = env.seed_restorable_version(
            &files_plan,
            &[
                FakeEntry::file("files/index.php", b"x"),
                FakeEntry::file("files/src/a.php", b"yy"),
                FakeEntry::file("files/new.txt", b"zzz"),
            ],
        );
        env.files.add_file("/var/www/index.php", b"old");
        env.files.add_file("/var/www/src/a.php", b"old");
        env.files.add_file("/var/www/other.txt", b"old");
        env.restore.restorer.set_existing(&["shop"]);
        env.secrets.insert("arka/web-01/mysql", "pw");
        env.secrets.insert("arka/web-01/sftp", "pw");
        let preview = block_on(env.restore_queries().ask(PreviewRestore {
            items: vec![
                RestoreItemInput {
                    version_id: db_v.id().to_string(),
                    target: RestoreTargetInput::Database {
                        server_id: server.id().to_string(),
                        access: None,
                        database: "shop".into(),
                        mode: DbRestoreModeDto::ReplaceExisting,
                        confirmed_name: Some("shop".into()),
                        tables: None,
                        file: None,
                    },
                },
                RestoreItemInput {
                    version_id: files_v.id().to_string(),
                    target: RestoreTargetInput::ServerFiles {
                        server_id: server.id().to_string(),
                        access: AccessKindDto::Sftp,
                        root: "/var/www".into(),
                        conflict: ConflictPolicyDto::Overwrite,
                        subset: vec![],
                    },
                },
                RestoreItemInput {
                    version_id: db_v.id().to_string(),
                    target: RestoreTargetInput::Database {
                        server_id: server.id().to_string(),
                        access: None,
                        database: "crm".into(),
                        mode: DbRestoreModeDto::ReplaceExisting,
                        confirmed_name: Some("nope".into()),
                        tables: None,
                        file: None,
                    },
                },
            ],
            safety_backup: true,
        }))
        .unwrap();
        let db = &preview.items[0];
        assert_eq!(db.problem_key, None, "{db:?}");
        assert_eq!(db.database_exists, Some(true));
        assert_eq!(db.writes, 1);
        assert!(db.destructive);
        assert_eq!(db.safety_plan_id, Some(db_plan.id().to_string()));
        let files = &preview.items[1];
        assert_eq!(files.writes, 3);
        assert_eq!(files.bytes, 6);
        assert_eq!(files.conflicts, 2);
        assert_eq!(
            files.conflict_samples,
            vec!["index.php".to_owned(), "src/a.php".to_owned()]
        );
        assert_eq!(
            preview.items[2].problem_key.as_deref(),
            Some("errors.validation.restoreNotConfirmed")
        );
        assert!(preview.safety_backup);
        assert_eq!(preview.problem_key, None);
        assert_eq!(preview.total_bytes, db.bytes + 6);
    }
}
