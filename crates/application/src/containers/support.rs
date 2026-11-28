//! Helpers shared by the container handlers.

use arka_domain::containers::{
    ComposeProject, ContainerFacts, ContainerGroup, ContainerGroupId, ContainerGroupName,
    ObservedContainer,
};
use arka_domain::shared::ServerId;

use super::ports::ContainerGroupRepository;
use crate::error::{AppError, ConflictKind};

pub(crate) async fn load_group(
    repo: &dyn ContainerGroupRepository,
    id: ContainerGroupId,
) -> Result<ContainerGroup, AppError> {
    repo.get(id)
        .await?
        .ok_or_else(|| AppError::not_found("container_group", id))
}

/// Group names are unique ignoring case.
pub(crate) async fn ensure_name_free(
    repo: &dyn ContainerGroupRepository,
    name: &ContainerGroupName,
    except: Option<ContainerGroupId>,
) -> Result<(), AppError> {
    match repo.find_by_name(name).await? {
        Some(other) if Some(other.id()) != except => Err(AppError::Conflict(
            ConflictKind::NameTaken(name.to_string()),
        )),
        _ => Ok(()),
    }
}

/// The stable facts of a known container (what the rules look at).
pub(crate) fn facts(server: ServerId, c: &ObservedContainer) -> ContainerFacts<'_> {
    ContainerFacts {
        server,
        name: &c.name,
        image: c.image.as_str(),
        project: c.project.as_ref(),
        service: c.service.as_ref(),
    }
}

/// The containers of a compose project of a server.
pub(crate) fn project_members<'a>(
    containers: &'a [(ServerId, ObservedContainer)],
    server: ServerId,
    project: &ComposeProject,
) -> Vec<ContainerFacts<'a>> {
    containers
        .iter()
        .filter(|(s, c)| *s == server && c.project.as_ref() == Some(project))
        .map(|(s, c)| facts(*s, c))
        .collect()
}

/// The keychain entry of the database login of a container (RF-33). One per container of a
/// server; the user is stored with the task.
pub fn container_db_secret(
    server: ServerId,
    container: &arka_domain::containers::ContainerName,
) -> Result<arka_domain::inventory::SecretRef, AppError> {
    Ok(arka_domain::inventory::SecretRef::new(format!(
        "arka/{server}/container-db/{container}"
    ))?)
}

/// The effective Docker access of a server with its secrets (SSH login, or the SFTP one).
pub(crate) async fn docker_access(
    secrets: &dyn crate::ports::SecretStore,
    server: &arka_domain::inventory::Server,
) -> Result<crate::ports::ResolvedAccess, AppError> {
    let access = server
        .effective_access(arka_domain::inventory::AccessKind::Docker)
        .ok_or(AppError::Validation(
            arka_domain::DomainError::AccessNotFound("docker"),
        ))?;
    Ok(crate::support::resolve_access(
        secrets,
        server.id(),
        server.host(),
        &access,
        std::time::Duration::from_secs(20),
    )
    .await?)
}

/// Actions need the monitoring of the server on (`OnDemand` or `Always`) and no global
/// pause (RF-32).
pub(crate) fn ensure_actions_available(
    server: &arka_domain::inventory::Server,
    paused: bool,
) -> Result<(), AppError> {
    match server.container_monitoring() {
        None => Err(AppError::Validation(
            arka_domain::DomainError::AccessNotFound("docker"),
        )),
        Some(mode) if paused || !mode.is_active() => {
            Err(AppError::Conflict(ConflictKind::ContainerMonitoringOff))
        }
        Some(_) => Ok(()),
    }
}
