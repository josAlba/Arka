//! `GroupMembershipResolver` (SDD §6.9): which group each container belongs to. Pure.
//!
//! - A container belongs to **one** group: the first one, by `position`, with a rule that
//!   matches it. Those without a match go to "Sin grupo".
//! - Within a group an exact rule (`Container`, `ComposeService`, `ComposeProject`) wins over
//!   a `Pattern` (it is the one reported as the reason).
//! - The rules use names, compose labels and globs, never Docker ids: a recreated container
//!   keeps its group.

use super::{ContainerFacts, ContainerGroup, ContainerGroupId, MembershipSelector};

/// Why a container is in its group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MembershipReason {
    /// An exact rule (dragged there).
    Exact,
    /// A pattern written by hand.
    Pattern,
}

/// The group of one container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Membership {
    pub group: ContainerGroupId,
    pub reason: MembershipReason,
}

/// A pattern of an earlier group that takes a container away from where it was pinned
/// ("La regla *db-** de *Bases de datos* tiene prioridad").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shadowing {
    /// The group the container was pinned to.
    pub pinned_to: ContainerGroupId,
    /// The earlier group whose pattern wins.
    pub winner: ContainerGroupId,
    /// That pattern.
    pub pattern: MembershipSelector,
}

/// Assigns containers to groups (see the module docs).
#[derive(Debug, Clone, Copy, Default)]
pub struct GroupMembershipResolver;

impl GroupMembershipResolver {
    fn ordered(groups: &[ContainerGroup]) -> Vec<&ContainerGroup> {
        let mut ordered: Vec<_> = groups.iter().collect();
        ordered.sort_by_key(|g| (g.position(), g.id()));
        ordered
    }

    /// The group of a container, or `None` ("Sin grupo").
    #[must_use]
    pub fn resolve(
        groups: &[ContainerGroup],
        container: &ContainerFacts<'_>,
    ) -> Option<Membership> {
        Self::ordered(groups).into_iter().find_map(|g| {
            let matching = || g.selectors().iter().filter(|s| s.matches(container));
            if matching().any(MembershipSelector::is_exact) {
                Some(Membership {
                    group: g.id(),
                    reason: MembershipReason::Exact,
                })
            } else if matching().next().is_some() {
                Some(Membership {
                    group: g.id(),
                    reason: MembershipReason::Pattern,
                })
            } else {
                None
            }
        })
    }

    /// The group of every container, in the same order.
    #[must_use]
    pub fn resolve_all(
        groups: &[ContainerGroup],
        containers: &[ContainerFacts<'_>],
    ) -> Vec<Option<Membership>> {
        containers
            .iter()
            .map(|c| Self::resolve(groups, c))
            .collect()
    }

    /// A container pinned by an exact rule in a group that does not get it, because a
    /// pattern of an earlier group wins.
    #[must_use]
    pub fn shadowing(
        groups: &[ContainerGroup],
        container: &ContainerFacts<'_>,
    ) -> Option<Shadowing> {
        let ordered = Self::ordered(groups);
        let pinned = ordered
            .iter()
            .find(|g| g.selectors().iter().any(|s| s.pins(container)))?;
        let resolved = Self::resolve(groups, container)?;
        if resolved.group == pinned.id() {
            return None;
        }
        let winner = ordered.iter().find(|g| g.id() == resolved.group)?;
        let pattern = winner
            .selectors()
            .iter()
            .find(|s| !s.is_exact() && s.matches(container))?
            .clone();
        Some(Shadowing {
            pinned_to: pinned.id(),
            winner: resolved.group,
            pattern,
        })
    }
}
