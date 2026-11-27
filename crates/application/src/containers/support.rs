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
