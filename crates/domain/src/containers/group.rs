//! `ContainerGroup` aggregate (SDD §6.9): a group created by the user to order the view by
//! what each container means, across servers. Pure organisation: a group never changes
//! anything on the servers or in the monitoring.

use chrono::{DateTime, Utc};

use super::{
    ComposeProject, ComposeService, ContainerEvent, ContainerGroupId, ContainerGroupName,
    ContainerName, NamePattern,
};
use crate::shared::{Appearance, DomainError, DomainEvent, IconRef, IdentityColor, ServerId};

/// A **stable** rule saying which containers belong to a group. Never the Docker id, which
/// changes when a container is recreated.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MembershipSelector {
    /// Dragging a standalone container.
    Container {
        server: ServerId,
        name: ContainerName,
    },
    /// Dragging a container of a compose project.
    ComposeService {
        server: ServerId,
        project: ComposeProject,
        service: ComposeService,
    },
    /// Dragging a whole compose project.
    ComposeProject {
        server: ServerId,
        project: ComposeProject,
    },
    /// A rule written by hand: every server (`None`) or one; name and/or image globs.
    Pattern {
        server: Option<ServerId>,
        name: Option<NamePattern>,
        image: Option<NamePattern>,
    },
}

/// What the rules look at: the stable facts of a container.
#[derive(Debug, Clone, Copy)]
pub struct ContainerFacts<'a> {
    pub server: ServerId,
    pub name: &'a ContainerName,
    pub image: &'a str,
    pub project: Option<&'a ComposeProject>,
    pub service: Option<&'a ComposeService>,
}

impl MembershipSelector {
    /// A pattern needs at least a name or an image.
    pub fn pattern(
        server: Option<ServerId>,
        name: Option<NamePattern>,
        image: Option<NamePattern>,
    ) -> Result<Self, DomainError> {
        if name.is_none() && image.is_none() {
            return Err(DomainError::InvalidValue {
                field: "selector",
                reason: "a pattern needs a name or an image".to_owned(),
            });
        }
        Ok(Self::Pattern {
            server,
            name,
            image,
        })
    }

    /// The exact rule that pins one container where it is (what dragging it creates): its
    /// compose service if it has one, else its name.
    #[must_use]
    pub fn exact_for(facts: &ContainerFacts<'_>) -> Self {
        match (facts.project, facts.service) {
            (Some(project), Some(service)) => Self::ComposeService {
                server: facts.server,
                project: project.clone(),
                service: service.clone(),
            },
            _ => Self::Container {
                server: facts.server,
                name: facts.name.clone(),
            },
        }
    }

    /// `Container`, `ComposeService` and `ComposeProject` are exact; `Pattern` is not.
    #[must_use]
    pub const fn is_exact(&self) -> bool {
        !matches!(self, Self::Pattern { .. })
    }

    #[must_use]
    pub fn matches(&self, c: &ContainerFacts<'_>) -> bool {
        match self {
            Self::Container { server, name } => *server == c.server && name == c.name,
            Self::ComposeService {
                server,
                project,
                service,
            } => *server == c.server && Some(project) == c.project && Some(service) == c.service,
            Self::ComposeProject { server, project } => {
                *server == c.server && Some(project) == c.project
            }
            Self::Pattern {
                server,
                name,
                image,
            } => {
                server.is_none_or(|s| s == c.server)
                    && name.as_ref().is_none_or(|p| p.is_match(c.name.as_str()))
                    && image.as_ref().is_none_or(|p| p.is_match(c.image))
            }
        }
    }

    /// An exact rule that names this container (or its service or project): moving it
    /// elsewhere removes these from the other groups.
    #[must_use]
    pub fn pins(&self, c: &ContainerFacts<'_>) -> bool {
        self.is_exact() && self.matches(c)
    }
}

/// Raw state of a [`ContainerGroup`], used only by repositories to rehydrate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerGroupParts {
    pub id: ContainerGroupId,
    pub name: ContainerGroupName,
    pub color: IdentityColor,
    pub icon: Option<IconRef>,
    pub position: u32,
    pub selectors: Vec<MembershipSelector>,
    pub version: u64,
}

/// A group of containers.
///
/// Invariants: the name is unique (application); positions are consecutive from 0
/// ([`reorder_container_groups`]); no duplicated rules; a `Pattern` has a name or an image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerGroup {
    id: ContainerGroupId,
    name: ContainerGroupName,
    color: IdentityColor,
    icon: Option<IconRef>,
    position: u32,
    selectors: Vec<MembershipSelector>,
    version: u64,
    events: Vec<DomainEvent>,
}

fn check_selectors(selectors: &[MembershipSelector]) -> Result<(), DomainError> {
    for (i, s) in selectors.iter().enumerate() {
        if selectors[..i].contains(s) {
            return Err(DomainError::InvalidValue {
                field: "selectors",
                reason: "the same rule appears twice".to_owned(),
            });
        }
        if let MembershipSelector::Pattern {
            name: None,
            image: None,
            ..
        } = s
        {
            return Err(DomainError::InvalidValue {
                field: "selector",
                reason: "a pattern needs a name or an image".to_owned(),
            });
        }
    }
    Ok(())
}

impl ContainerGroup {
    /// A group at `position` (the end of the list). Emits `ContainerGroupCreated`.
    pub fn create(
        id: ContainerGroupId,
        name: ContainerGroupName,
        color: IdentityColor,
        icon: Option<IconRef>,
        position: u32,
        now: DateTime<Utc>,
    ) -> Self {
        let mut group = Self {
            id,
            name,
            color,
            icon,
            position,
            selectors: Vec::new(),
            version: 0,
            events: Vec::new(),
        };
        group.push(ContainerEvent::ContainerGroupCreated {
            group_id: id,
            name: group.name.clone(),
            color,
            occurred_at: now,
        });
        group
    }

    /// Rehydrates a group. **Only for repositories**: emits no events.
    #[must_use]
    pub fn restore(parts: ContainerGroupParts) -> Self {
        Self {
            id: parts.id,
            name: parts.name,
            color: parts.color,
            icon: parts.icon,
            position: parts.position,
            selectors: parts.selectors,
            version: parts.version,
            events: Vec::new(),
        }
    }

    fn push(&mut self, event: ContainerEvent) {
        self.events.push(DomainEvent::Containers(event));
    }

    /// Emits `ContainerGroupRenamed` only if the name changed.
    pub fn rename(&mut self, name: ContainerGroupName, now: DateTime<Utc>) {
        if self.name == name {
            return;
        }
        let previous = std::mem::replace(&mut self.name, name);
        self.push(ContainerEvent::ContainerGroupRenamed {
            group_id: self.id,
            previous,
            name: self.name.clone(),
            occurred_at: now,
        });
    }

    /// Colour and icon. Emits `ContainerGroupAppearanceChanged` only if they changed.
    pub fn change_appearance(
        &mut self,
        color: IdentityColor,
        icon: Option<IconRef>,
        now: DateTime<Utc>,
    ) {
        if self.color == color && self.icon == icon {
            return;
        }
        let previous = Appearance::new(Some(self.color), self.icon);
        self.color = color;
        self.icon = icon;
        self.push(ContainerEvent::ContainerGroupAppearanceChanged {
            group_id: self.id,
            previous,
            appearance: Appearance::new(Some(color), icon),
            occurred_at: now,
        });
    }

    /// Replaces the rules (the rule editor). Emits `ContainerGroupSelectorsChanged` only if
    /// they changed.
    pub fn set_selectors(
        &mut self,
        selectors: Vec<MembershipSelector>,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        check_selectors(&selectors)?;
        if self.selectors == selectors {
            return Ok(());
        }
        self.selectors = selectors;
        self.selectors_changed(now);
        Ok(())
    }

    /// Removes the exact rules that pin this container (its name, its service or its
    /// project). Returns whether some rule was removed.
    pub fn release(&mut self, facts: &ContainerFacts<'_>, now: DateTime<Utc>) -> bool {
        let before = self.selectors.len();
        self.selectors.retain(|s| !s.pins(facts));
        let removed = self.selectors.len() != before;
        if removed {
            self.selectors_changed(now);
        }
        removed
    }

    /// One container leaves a group that holds its whole compose project: the project rule
    /// becomes exact rules for the siblings that stay (`siblings`, without the one that
    /// leaves). Returns whether the group held the project.
    pub fn split_project(
        &mut self,
        leaving: &ContainerFacts<'_>,
        siblings: &[ContainerFacts<'_>],
        now: DateTime<Utc>,
    ) -> bool {
        let Some(i) = self.selectors.iter().position(|s| {
            matches!(s, MembershipSelector::ComposeProject { .. }) && s.matches(leaving)
        }) else {
            return false;
        };
        self.selectors.remove(i);
        for sibling in siblings {
            let rule = MembershipSelector::exact_for(sibling);
            if !self.selectors.contains(&rule) {
                self.selectors.push(rule);
            }
        }
        self.selectors_changed(now);
        true
    }

    /// Removes the exact rules of a whole compose project (the project itself and its
    /// services and containers).
    pub fn release_project(
        &mut self,
        server: ServerId,
        project: &ComposeProject,
        members: &[ContainerFacts<'_>],
        now: DateTime<Utc>,
    ) -> bool {
        let before = self.selectors.len();
        self.selectors.retain(|s| match s {
            MembershipSelector::ComposeProject {
                server: sv,
                project: p,
            }
            | MembershipSelector::ComposeService {
                server: sv,
                project: p,
                ..
            } => !(*sv == server && p == project),
            MembershipSelector::Container { .. } => !members.iter().any(|m| s.pins(m)),
            MembershipSelector::Pattern { .. } => true,
        });
        let removed = self.selectors.len() != before;
        if removed {
            self.selectors_changed(now);
        }
        removed
    }

    /// Adds a rule if it is not there yet. Returns whether it was added.
    pub fn adopt(&mut self, selector: MembershipSelector, now: DateTime<Utc>) -> bool {
        if self.selectors.contains(&selector) {
            return false;
        }
        self.selectors.push(selector);
        self.selectors_changed(now);
        true
    }

    fn selectors_changed(&mut self, now: DateTime<Utc>) {
        // One event per change: the last one carries the final count.
        self.events.retain(|e| {
            !matches!(
                e,
                DomainEvent::Containers(ContainerEvent::ContainerGroupSelectorsChanged { .. })
            )
        });
        let selectors = u32::try_from(self.selectors.len()).unwrap_or(u32::MAX);
        self.push(ContainerEvent::ContainerGroupSelectorsChanged {
            group_id: self.id,
            name: self.name.clone(),
            selectors,
            occurred_at: now,
        });
    }

    /// Marks the group as deleted: its containers go back to "Sin grupo". Emits
    /// `ContainerGroupDeleted`.
    pub fn delete(&mut self, now: DateTime<Utc>) {
        self.push(ContainerEvent::ContainerGroupDeleted {
            group_id: self.id,
            name: self.name.clone(),
            occurred_at: now,
        });
    }

    /// Takes the pending domain events.
    pub fn pull_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut self.events)
    }

    #[must_use]
    pub fn has_pending_events(&self) -> bool {
        !self.events.is_empty()
    }

    #[must_use]
    pub const fn id(&self) -> ContainerGroupId {
        self.id
    }

    #[must_use]
    pub const fn name(&self) -> &ContainerGroupName {
        &self.name
    }

    #[must_use]
    pub const fn color(&self) -> IdentityColor {
        self.color
    }

    #[must_use]
    pub const fn icon(&self) -> Option<IconRef> {
        self.icon
    }

    #[must_use]
    pub const fn position(&self) -> u32 {
        self.position
    }

    #[must_use]
    pub fn selectors(&self) -> &[MembershipSelector] {
        &self.selectors
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }
}

/// Gives the groups the order of `order` (every group exactly once): positions become
/// consecutive from 0. Returns `ContainerGroupsReordered` when a position changed (an event
/// of the whole list: the handler appends it to the outbox in the same transaction).
pub fn reorder_container_groups(
    groups: &mut [ContainerGroup],
    order: &[ContainerGroupId],
    now: DateTime<Utc>,
) -> Result<Option<DomainEvent>, DomainError> {
    if order.len() != groups.len() {
        return Err(DomainError::GroupOrderMismatch);
    }
    for (i, id) in order.iter().enumerate() {
        if order[..i].contains(id) || !groups.iter().any(|g| g.id == *id) {
            return Err(DomainError::GroupOrderMismatch);
        }
    }
    let mut changed = false;
    for group in groups.iter_mut() {
        let position = order
            .iter()
            .position(|id| *id == group.id)
            .and_then(|p| u32::try_from(p).ok())
            .ok_or(DomainError::GroupOrderMismatch)?;
        if group.position != position {
            group.position = position;
            changed = true;
        }
    }
    Ok(changed.then(|| {
        DomainEvent::Containers(ContainerEvent::ContainerGroupsReordered {
            order: order.to_vec(),
            occurred_at: now,
        })
    }))
}

/// Closes the gaps left by a deleted group, keeping the order. Emits nothing. Returns the
/// groups whose position changed.
pub fn compact_container_groups(groups: &mut [ContainerGroup]) -> Vec<ContainerGroupId> {
    groups.sort_by_key(|g| (g.position, g.id));
    let mut moved = Vec::new();
    for (i, group) in groups.iter_mut().enumerate() {
        let position = u32::try_from(i).unwrap_or(u32::MAX);
        if group.position != position {
            group.position = position;
            moved.push(group.id);
        }
    }
    moved
}
