//! Inputs of `StartRestore` and `PreviewRestore`, and how a request becomes the facts the
//! `RestoreJob` invariants need (versions, target servers, resource plans).

use arka_domain::catalog::BackupVersion;
use arka_domain::inventory::{AccessKind, Server};
use arka_domain::restore::{DbRestoreMode, RestoreTarget};
use arka_domain::shared::{ServerId, VersionId};
use arka_domain::tasks::{BackupPlan, DbName, Glob, RemotePath, TableFilter, TableName};

use crate::dto::{AccessKindDto, ConflictPolicyDto, DbRestoreModeDto};
use crate::error::{AppError, ConflictKind};
use crate::ports::{PlanRepository, RestoreRepository, ServerRepository, VersionRepository};
use crate::support::{load_server, load_version, parse_id};

/// Where an item writes.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(
        tag = "kind",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )
)]
pub enum RestoreTargetInput {
    /// A database of a server: `createNew` (it must not exist) or `replaceExisting` (with the
    /// name typed by the user in `confirmedName`). `tables`: only these (absent = all).
    Database {
        server_id: String,
        #[cfg_attr(
            feature = "ipc",
            serde(default, skip_serializing_if = "Option::is_none"),
            specta(optional)
        )]
        access: Option<AccessKindDto>,
        database: String,
        mode: DbRestoreModeDto,
        #[cfg_attr(
            feature = "ipc",
            serde(default, skip_serializing_if = "Option::is_none"),
            specta(optional)
        )]
        confirmed_name: Option<String>,
        #[cfg_attr(
            feature = "ipc",
            serde(default, skip_serializing_if = "Option::is_none"),
            specta(optional)
        )]
        tables: Option<Vec<String>>,
        /// A SQLite database file (`access: local | sftp`): the file written (`database` is
        /// then its file name).
        #[cfg_attr(
            feature = "ipc",
            serde(default, skip_serializing_if = "Option::is_none"),
            specta(optional)
        )]
        file: Option<String>,
    },
    /// A folder of this computer.
    LocalFolder {
        path: String,
        conflict: ConflictPolicyDto,
        /// Entries of the version to restore (globs relative to its root; empty = all).
        #[cfg_attr(feature = "ipc", serde(default))]
        subset: Vec<String>,
    },
    /// Back to a server (its original path or another one).
    ServerFiles {
        server_id: String,
        access: AccessKindDto,
        root: String,
        conflict: ConflictPolicyDto,
        #[cfg_attr(feature = "ipc", serde(default))]
        subset: Vec<String>,
    },
}

/// One version to restore and where.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RestoreItemInput {
    pub version_id: String,
    pub target: RestoreTargetInput,
}

fn globs(raw: &[String]) -> Result<Vec<Glob>, AppError> {
    raw.iter()
        .filter(|g| !g.trim().is_empty())
        .map(|g| Glob::new(g).map_err(AppError::from))
        .collect()
}

impl RestoreTargetInput {
    /// The validated domain target (value objects only; the invariants are the job's).
    /// A database target without an explicit access defaults to MySQL; prefer
    /// [`Self::to_domain_with`] with the engine of the version being restored.
    pub fn to_domain(&self) -> Result<RestoreTarget, AppError> {
        self.to_domain_with(AccessKind::MySql)
    }

    /// Like [`Self::to_domain`], with the access a database target uses when the caller
    /// did not say (the access of the plan that produced the version: MySQL, PostgreSQL…).
    pub fn to_domain_with(&self, default_db_access: AccessKind) -> Result<RestoreTarget, AppError> {
        Ok(match self {
            Self::Database {
                server_id,
                access,
                database,
                mode,
                confirmed_name,
                tables,
                file,
            } => RestoreTarget::Database {
                server: parse_id(server_id)?,
                access: access.map_or(default_db_access, AccessKind::from),
                database: match file {
                    Some(path) => DbName::new(
                        RemotePath::new(path)?
                            .as_str()
                            .rsplit('/')
                            .next()
                            .unwrap_or_default(),
                    )?,
                    None => DbName::new(database)?,
                },
                file: file.as_deref().map(RemotePath::new).transpose()?,
                mode: match mode {
                    DbRestoreModeDto::CreateNew => DbRestoreMode::CreateNew,
                    DbRestoreModeDto::ReplaceExisting => DbRestoreMode::ReplaceExisting {
                        confirmed_name: DbName::new(confirmed_name.as_deref().unwrap_or(""))
                            .map_err(|_| {
                                AppError::from(arka_domain::DomainError::RestoreNotConfirmed(
                                    database.clone(),
                                ))
                            })?,
                    },
                },
                tables: match tables {
                    None => TableFilter::All,
                    Some(list) => TableFilter::Only(
                        list.iter().map(TableName::new).collect::<Result<_, _>>()?,
                    ),
                },
            },
            Self::LocalFolder {
                path,
                conflict,
                subset,
            } => RestoreTarget::LocalFolder {
                path: RemotePath::new(path)?,
                conflict: (*conflict).into(),
                subset: globs(subset)?,
            },
            Self::ServerFiles {
                server_id,
                access,
                root,
                conflict,
                subset,
            } => RestoreTarget::ServerFiles {
                server: parse_id(server_id)?,
                access: (*access).into(),
                root: RemotePath::new(root)?,
                conflict: (*conflict).into(),
                subset: globs(subset)?,
            },
        })
    }
}

/// An item with everything the job needs to validate it.
#[derive(Debug, Clone)]
pub(crate) struct PlannedItem {
    pub version: BackupVersion,
    pub target: RestoreTarget,
    pub server: Option<Server>,
    /// The live plan of the target resource.
    pub resource_plan: Option<BackupPlan>,
}

/// The live plan of `server` whose resource `target` writes into.
pub(crate) fn resource_plan_of(
    target: &RestoreTarget,
    server: ServerId,
    plans: &[BackupPlan],
) -> Option<BackupPlan> {
    plans
        .iter()
        .find(|p| p.server_id() == server && target.writes_into(server, p.source()))
        .cloned()
}

/// Loads the versions, the target servers and the plans of their resources.
pub(crate) async fn plan_items(
    versions: &dyn VersionRepository,
    servers: &dyn ServerRepository,
    plans: &dyn PlanRepository,
    items: &[RestoreItemInput],
) -> Result<Vec<PlannedItem>, AppError> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let version_id: VersionId = parse_id(&item.version_id)?;
        let version = load_version(versions, version_id).await?;
        // A database target with no explicit access restores with the engine the version
        // was taken from (a PostgreSQL dump goes back to PostgreSQL), not MySQL.
        let default_db_access = match plans.get(version.plan_id()).await {
            Ok(Some(plan)) if plan.source().kind() == arka_domain::tasks::SourceKind::Database => {
                plan.source().access()
            }
            _ => AccessKind::MySql,
        };
        let target = item.target.to_domain_with(default_db_access)?;
        let (server, resource_plan) = match target.server() {
            Some(id) => {
                let server = load_server(servers, id).await?;
                let live = plans.list_by_server(id).await?;
                (Some(server), resource_plan_of(&target, id, &live))
            }
            None => (None, None),
        };
        out.push(PlannedItem {
            version,
            target,
            server,
            resource_plan,
        });
    }
    Ok(out)
}

/// Refuses targets that an active restore job (queued or running) is still going to write:
/// the same database of a server, or a folder that contains or is inside one of its folders
/// (`RestoreTarget::overlaps`). Two jobs to the same place would race, and the `Cleanup` of
/// one could undo the other.
pub(crate) async fn ensure_targets_free<'a>(
    restores: &dyn RestoreRepository,
    targets: impl IntoIterator<Item = &'a RestoreTarget>,
) -> Result<(), AppError> {
    let active = restores.list_active().await?;
    let busy: Vec<&RestoreTarget> = active
        .iter()
        .flat_map(|job| job.items())
        .filter(|item| !item.state().is_terminal())
        .map(arka_domain::restore::RestoreItem::target)
        .collect();
    for target in targets {
        if busy.iter().any(|b| b.overlaps(target)) {
            return Err(AppError::Conflict(ConflictKind::RestoreTargetBusy));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_convert_to_the_domain() {
        let server = ServerId::new();
        let replace = RestoreTargetInput::Database {
            server_id: server.to_string(),
            access: None,
            database: "shop".into(),
            mode: DbRestoreModeDto::ReplaceExisting,
            confirmed_name: Some("shop".into()),
            tables: Some(vec!["orders".into()]),
            file: None,
        };
        let RestoreTarget::Database {
            access,
            mode,
            tables,
            ..
        } = replace.to_domain().unwrap()
        else {
            panic!("database expected")
        };
        assert_eq!(access, AccessKind::MySql);
        assert!(mode.replaces());
        assert_eq!(
            tables,
            TableFilter::Only(vec![TableName::new("orders").unwrap()])
        );
        let unconfirmed = RestoreTargetInput::Database {
            server_id: server.to_string(),
            access: None,
            database: "shop".into(),
            mode: DbRestoreModeDto::ReplaceExisting,
            confirmed_name: None,
            tables: None,
            file: None,
        };
        assert_eq!(unconfirmed.to_domain().unwrap_err().code(), "validation");
        let local = RestoreTargetInput::LocalFolder {
            path: "/Users/ana/restaurado".into(),
            conflict: ConflictPolicyDto::KeepBoth,
            subset: vec!["src/**".into(), " ".into()],
        };
        assert_eq!(local.to_domain().unwrap().subset().len(), 1);
        let bad = RestoreTargetInput::ServerFiles {
            server_id: "nope".into(),
            access: AccessKindDto::Sftp,
            root: "/var/www".into(),
            conflict: ConflictPolicyDto::Skip,
            subset: vec![],
        };
        assert!(bad.to_domain().is_err());
    }
}
