//! Helpers shared by handlers and the pipeline.

use std::str::FromStr;
use std::time::Duration;

use arka_domain::DomainError;
use arka_domain::catalog::BackupVersion;
use arka_domain::execution::BackupRun;
use arka_domain::inventory::{
    Access, Host, SecretRef, Server, ServerGroup, ServerGroupName, ServerName,
};
use arka_domain::shared::{ImageId, PlanId, RunId, ServerGroupId, ServerId, VersionId};
use arka_domain::tasks::{BackupPlan, PlanName};
use chrono::{DateTime, Utc};
use secrecy::SecretString;

use crate::error::{AppError, ConflictKind};
use crate::ports::{
    ImageRepository, PlanRepository, ResolvedAccess, RunRepository, SecretError, SecretStore,
    ServerGroupRepository, ServerRepository, VersionRepository, secret_refs,
};

/// The image an icon points to must exist.
pub(crate) async fn ensure_image_exists(
    images: &dyn ImageRepository,
    image: Option<ImageId>,
) -> Result<(), AppError> {
    match image {
        Some(id) if !images.exists(id).await? => Err(AppError::not_found("image", id)),
        _ => Ok(()),
    }
}

/// After an appearance changed (or its owner was removed): deletes the previous image if
/// it was replaced and nobody else uses it.
pub(crate) async fn release_image(
    images: &dyn ImageRepository,
    previous: Option<ImageId>,
    current: Option<ImageId>,
) -> Result<(), AppError> {
    if let Some(id) = previous.filter(|p| Some(*p) != current)
        && images.delete_if_unreferenced(id).await?
    {
        tracing::info!(image_id = %id, "unused image deleted");
    }
    Ok(())
}

/// Parses an id sent by the UI.
pub(crate) fn parse_id<T: FromStr<Err = DomainError>>(raw: &str) -> Result<T, AppError> {
    raw.trim().parse::<T>().map_err(Into::into)
}

/// Parses an optional RFC 3339 date.
pub(crate) fn parse_time(
    field: &'static str,
    raw: Option<&str>,
) -> Result<Option<DateTime<Utc>>, AppError> {
    raw.map(|r| {
        DateTime::parse_from_rfc3339(r)
            .map(|d| d.with_timezone(&Utc))
            .map_err(|e| {
                AppError::from(DomainError::InvalidValue {
                    field,
                    reason: e.to_string(),
                })
            })
    })
    .transpose()
}

pub(crate) async fn load_server(
    repo: &dyn ServerRepository,
    id: ServerId,
) -> Result<Server, AppError> {
    repo.get(id)
        .await?
        .ok_or_else(|| AppError::not_found("server", id))
}

/// A live plan (deleted plans are reported as not found).
pub(crate) async fn load_group(
    repo: &dyn ServerGroupRepository,
    id: ServerGroupId,
) -> Result<ServerGroup, AppError> {
    repo.get(id)
        .await?
        .ok_or_else(|| AppError::not_found("server_group", id))
}

/// Group names are unique ignoring case.
pub(crate) async fn ensure_group_name_free(
    repo: &dyn ServerGroupRepository,
    name: &ServerGroupName,
    except: Option<ServerGroupId>,
) -> Result<(), AppError> {
    match repo.find_by_name(name).await? {
        Some(other) if Some(other.id()) != except => Err(AppError::Conflict(
            ConflictKind::NameTaken(name.to_string()),
        )),
        _ => Ok(()),
    }
}

pub(crate) async fn load_plan(
    repo: &dyn PlanRepository,
    id: PlanId,
) -> Result<BackupPlan, AppError> {
    repo.get(id)
        .await?
        .filter(|p| !p.is_deleted())
        .ok_or_else(|| AppError::not_found("plan", id))
}

pub(crate) async fn load_run(repo: &dyn RunRepository, id: RunId) -> Result<BackupRun, AppError> {
    repo.get(id)
        .await?
        .ok_or_else(|| AppError::not_found("run", id))
}

pub(crate) async fn load_version(
    repo: &dyn VersionRepository,
    id: VersionId,
) -> Result<BackupVersion, AppError> {
    repo.get(id)
        .await?
        .ok_or_else(|| AppError::not_found("version", id))
}

/// Server names are unique across the inventory (case-insensitive in the repository).
pub(crate) async fn ensure_server_name_free(
    repo: &dyn ServerRepository,
    name: &ServerName,
    except: Option<ServerId>,
) -> Result<(), AppError> {
    match repo.find_by_name(name).await? {
        Some(other) if Some(other.id()) != except => Err(AppError::Conflict(
            ConflictKind::NameTaken(name.to_string()),
        )),
        _ => Ok(()),
    }
}

/// Plan names are unique per server.
pub(crate) async fn ensure_plan_name_free(
    repo: &dyn PlanRepository,
    server: ServerId,
    name: &PlanName,
    except: Option<PlanId>,
) -> Result<(), AppError> {
    match repo.find_by_name(server, name).await? {
        Some(other) if Some(other.id()) != except => Err(AppError::Conflict(
            ConflictKind::NameTaken(name.to_string()),
        )),
        _ => Ok(()),
    }
}

pub(crate) async fn store_secrets(
    store: &dyn SecretStore,
    secrets: &[(SecretRef, SecretString)],
) -> Result<(), AppError> {
    for (reference, secret) in secrets {
        store.put(reference, secret).await?;
    }
    Ok(())
}

/// Deletes secrets that are no longer referenced. Failures are only logged.
pub(crate) async fn forget_secrets(store: &dyn SecretStore, references: &[SecretRef]) {
    for reference in references {
        if let Err(e) = store.delete(reference).await {
            tracing::warn!(secret_ref = %reference, error = %e, "could not delete secret");
        }
    }
}

/// Fetches the secrets of an access from the keychain.
pub async fn resolve_access(
    secrets: &dyn SecretStore,
    server: ServerId,
    host: &Host,
    access: &Access,
    connect_timeout: Duration,
) -> Result<ResolvedAccess, SecretError> {
    let mut resolved = Vec::new();
    for reference in secret_refs(access) {
        let secret = secrets.get(&reference).await?;
        resolved.push((reference, secret));
    }
    Ok(ResolvedAccess::new(
        server,
        host.clone(),
        access.clone(),
        connect_timeout,
        resolved,
    ))
}

/// Adds the database container of `source` (RF-33) to an access resolved for it: its
/// password comes from the keychain. A source without a container is returned as it was.
pub async fn with_source_container(
    secrets: &dyn SecretStore,
    conn: ResolvedAccess,
    source: &arka_domain::tasks::Source,
) -> Result<ResolvedAccess, SecretError> {
    match source.container() {
        Some(container) => {
            let password = secrets.get(container.secret()).await?;
            Ok(conn.with_container(container.clone(), password))
        }
        None => Ok(conn),
    }
}

/// The entry of a database version: the dump (`db/<name>.sql`, a MongoDB
/// `db/<name>.archive.gz` or a Redis `db/dump.rdb`, RF-56, RF-57) or, for a SQLite source,
/// the consistent copy of the database (`db/<name>.sqlite`).
#[must_use]
pub fn is_database_entry(path: &str) -> bool {
    path.starts_with("db/")
        && !path[3..].contains('/')
        && [".sql", ".sqlite", ".archive.gz", ".rdb"]
            .iter()
            .any(|ext| path.ends_with(ext))
}

/// `access` logging in with the user and password of the access `from` of `accesses`, if it
/// asked to (`loginFrom`, SDD §6.2): a reference to the same keychain item.
pub(crate) fn share_login(
    access: arka_domain::inventory::Access,
    from: Option<arka_domain::inventory::AccessKind>,
    accesses: &[arka_domain::inventory::Access],
) -> Result<arka_domain::inventory::Access, AppError> {
    let Some(from) = from else {
        return Ok(access);
    };
    let lender = accesses
        .iter()
        .find(|a| a.kind() == from)
        .ok_or(arka_domain::DomainError::AccessNotFound(from.as_str()))?;
    Ok(access.sharing_login_of(lender)?)
}
