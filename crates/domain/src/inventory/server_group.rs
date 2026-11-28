//! `ServerGroup` aggregate (SDD §6.10): a named, coloured and ordered set of servers, with an
//! optional appearance (§6.10.1).
//!
//! Membership lives in [`super::Server`] (`server.move_to_group(..)`), not here: moving a
//! server changes one aggregate and the group does not grow with lists of ids.

use chrono::{DateTime, Utc};

use crate::shared::text::text_newtype;
use crate::shared::{Appearance, DomainError, DomainEvent, IdentityColor, ServerGroupId};

text_newtype!(
    /// Name of a server group (`Producción`). Unique ignoring case (checked by the
    /// application, it needs the repository).
    ServerGroupName,
    "server_group_name",
    40
);

/// A group of servers of the schematic, the task list and the registry.
///
/// Invariants: the name is unique (application); positions are consecutive from 0
/// ([`reorder_groups`]); deleting a group never deletes servers (the handler moves them to
/// "Sin grupo" in the same transaction).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerGroup {
    id: ServerGroupId,
    name: ServerGroupName,
    /// Colour (`None` = the app accent) and icon (`None` = the default group icon). Its
    /// servers without a colour of their own inherit the colour.
    appearance: Appearance,
    position: u32,
    version: u64,
    events: Vec<DomainEvent>,
}

/// Raw state of a [`ServerGroup`], used only by repositories to rehydrate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerGroupParts {
    pub id: ServerGroupId,
    pub name: ServerGroupName,
    pub appearance: Appearance,
    pub position: u32,
    pub version: u64,
}

impl ServerGroup {
    /// Creates a group at `position` (the end of the list). Emits `ServerGroupCreated`.
    #[must_use]
    pub fn create(
        id: ServerGroupId,
        name: ServerGroupName,
        color: Option<IdentityColor>,
        position: u32,
        now: DateTime<Utc>,
    ) -> Self {
        let mut group = Self {
            id,
            name,
            appearance: Appearance::new(color, None),
            position,
            version: 0,
            events: Vec::new(),
        };
        group.events.push(DomainEvent::ServerGroupCreated {
            group_id: id,
            name: group.name.clone(),
            color,
            occurred_at: now,
        });
        group
    }

    /// Rehydrates a group from storage. **Only for repositories**: emits no events.
    #[must_use]
    pub fn restore(parts: ServerGroupParts) -> Self {
        Self {
            id: parts.id,
            name: parts.name,
            appearance: parts.appearance,
            position: parts.position,
            version: parts.version,
            events: Vec::new(),
        }
    }

    /// Renames the group. Emits `ServerGroupRenamed` only if the name changed.
    pub fn rename(&mut self, name: ServerGroupName, now: DateTime<Utc>) {
        if self.name == name {
            return;
        }
        let previous = std::mem::replace(&mut self.name, name);
        self.events.push(DomainEvent::ServerGroupRenamed {
            group_id: self.id,
            previous,
            name: self.name.clone(),
            occurred_at: now,
        });
    }

    /// Changes colour and icon (`None` = accent / default icon). Emits
    /// `ServerGroupAppearanceChanged` only if it changed.
    pub fn set_appearance(&mut self, appearance: Appearance, now: DateTime<Utc>) {
        if self.appearance == appearance {
            return;
        }
        let previous = std::mem::replace(&mut self.appearance, appearance);
        self.events.push(DomainEvent::ServerGroupAppearanceChanged {
            group_id: self.id,
            previous,
            appearance,
            occurred_at: now,
        });
    }

    /// Changes only the colour, keeping the icon (the former `RecolorServerGroup`).
    pub fn recolor(&mut self, color: Option<IdentityColor>, now: DateTime<Utc>) {
        let appearance = Appearance::new(color, self.appearance.icon);
        self.set_appearance(appearance, now);
    }

    /// Marks the group as deleted. Its servers must be moved to "Sin grupo" first (same
    /// transaction). Emits `ServerGroupDeleted`.
    pub fn delete(&mut self, now: DateTime<Utc>) {
        self.events.push(DomainEvent::ServerGroupDeleted {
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
    pub const fn id(&self) -> ServerGroupId {
        self.id
    }

    #[must_use]
    pub const fn name(&self) -> &ServerGroupName {
        &self.name
    }

    /// Own colour (`None` = the app accent).
    #[must_use]
    pub const fn color(&self) -> Option<IdentityColor> {
        self.appearance.color
    }

    #[must_use]
    pub const fn appearance(&self) -> Appearance {
        self.appearance
    }

    #[must_use]
    pub const fn position(&self) -> u32 {
        self.position
    }

    /// Optimistic-concurrency version, managed by the repository.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }
}

/// Gives the groups the order of `order` (which must list every one of them exactly once):
/// positions become consecutive from 0. Returns `ServerGroupsReordered` when some position
/// changed (an event of the whole list, not of one aggregate: the handler appends it to the
/// outbox in the same transaction).
pub fn reorder_groups(
    groups: &mut [ServerGroup],
    order: &[ServerGroupId],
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
    Ok(changed.then(|| DomainEvent::ServerGroupsReordered {
        order: order.to_vec(),
        occurred_at: now,
    }))
}

/// Closes the gaps left by a deleted group, keeping the current order (positions
/// consecutive from 0). Part of `ServerGroupDeleted`: it emits nothing. Returns the groups
/// whose position changed.
pub fn compact_positions(groups: &mut [ServerGroup]) -> Vec<ServerGroupId> {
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

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::shared::{IconKey, IconRef, PaletteColor};

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 26, 3, 15, 0).unwrap()
    }

    fn group(name: &str, position: u32) -> ServerGroup {
        let mut g = ServerGroup::create(
            ServerGroupId::new(),
            ServerGroupName::new(name).unwrap(),
            Some(IdentityColor::Palette(PaletteColor::Identity1)),
            position,
            now(),
        );
        g.pull_events();
        g
    }

    #[test]
    fn names_are_bounded() {
        assert_eq!(
            ServerGroupName::new(" Producción ").unwrap().as_str(),
            "Producción"
        );
        assert!(ServerGroupName::new("").is_err());
        assert!(ServerGroupName::new("a".repeat(41)).is_err());
        assert!(ServerGroupName::new("a".repeat(40)).is_ok());
    }

    #[test]
    fn create_emits_event() {
        let mut g = ServerGroup::create(
            ServerGroupId::new(),
            ServerGroupName::new("Clientes").unwrap(),
            Some(IdentityColor::Palette(PaletteColor::Identity4)),
            2,
            now(),
        );
        assert_eq!(g.position(), 2);
        let events = g.pull_events();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            DomainEvent::ServerGroupCreated { color: Some(IdentityColor::Palette(PaletteColor::Identity4)), name, .. } if name.as_str() == "Clientes"
        ));
    }

    #[test]
    fn rename_and_recolor_emit_only_on_change() {
        let mut g = group("Producción", 0);
        g.rename(ServerGroupName::new("Producción").unwrap(), now());
        g.recolor(Some(IdentityColor::Palette(PaletteColor::Identity1)), now());
        assert!(g.pull_events().is_empty());
        g.rename(ServerGroupName::new("Prod").unwrap(), now());
        g.recolor(Some(IdentityColor::Palette(PaletteColor::Identity6)), now());
        let events = g.pull_events();
        assert_eq!(
            events.iter().map(DomainEvent::name).collect::<Vec<_>>(),
            vec!["ServerGroupRenamed", "ServerGroupAppearanceChanged"]
        );
        assert!(matches!(
            &events[0],
            DomainEvent::ServerGroupRenamed { previous, name, .. }
                if previous.as_str() == "Producción" && name.as_str() == "Prod"
        ));
        assert_eq!(
            g.color(),
            Some(IdentityColor::Palette(PaletteColor::Identity6))
        );
    }

    #[test]
    fn appearance_keeps_the_icon_when_recoloring() {
        let mut g = group("Tienda", 0);
        let icon = IconRef::Library(IconKey::new("store").unwrap());
        g.set_appearance(Appearance::new(g.color(), Some(icon)), now());
        g.recolor(IdentityColor::custom(200).ok(), now());
        assert_eq!(g.appearance().icon, Some(icon));
        assert_eq!(g.color().map(IdentityColor::hue), Some(200));
        g.recolor(None, now());
        assert_eq!(g.color(), None);
        let events = g.pull_events();
        assert_eq!(events.len(), 3);
        assert!(matches!(
            &events[2],
            DomainEvent::ServerGroupAppearanceChanged { previous, appearance, .. }
                if previous.color.is_some() && appearance.color.is_none() && appearance.icon == Some(icon)
        ));
    }

    #[test]
    fn delete_emits_event_with_the_name() {
        let mut g = group("Staging", 0);
        g.delete(now());
        assert!(matches!(
            &g.pull_events()[0],
            DomainEvent::ServerGroupDeleted { name, .. } if name.as_str() == "Staging"
        ));
    }

    #[test]
    fn reorder_assigns_consecutive_positions() {
        let mut groups = vec![group("a", 0), group("b", 1), group("c", 2)];
        let order = vec![groups[2].id(), groups[0].id(), groups[1].id()];
        let event = reorder_groups(&mut groups, &order, now()).unwrap();
        assert!(matches!(
            event,
            Some(DomainEvent::ServerGroupsReordered { .. })
        ));
        let positions: Vec<_> = groups
            .iter()
            .map(|g| (g.name().as_str().to_owned(), g.position()))
            .collect();
        assert_eq!(
            positions,
            vec![
                ("a".to_owned(), 1),
                ("b".to_owned(), 2),
                ("c".to_owned(), 0)
            ]
        );
        // Same order again: nothing changes, no event.
        assert_eq!(reorder_groups(&mut groups, &order, now()).unwrap(), None);
    }

    #[test]
    fn reorder_needs_every_group_once() {
        let mut groups = vec![group("a", 0), group("b", 1)];
        let a = groups[0].id();
        assert_eq!(
            reorder_groups(&mut groups, &[a], now()).unwrap_err(),
            DomainError::GroupOrderMismatch
        );
        assert_eq!(
            reorder_groups(&mut groups, &[a, a], now()).unwrap_err(),
            DomainError::GroupOrderMismatch
        );
        assert_eq!(
            reorder_groups(&mut groups, &[a, ServerGroupId::new()], now()).unwrap_err(),
            DomainError::GroupOrderMismatch
        );
    }

    #[test]
    fn compact_closes_gaps() {
        let mut groups = vec![group("c", 3), group("a", 0)];
        let moved = compact_positions(&mut groups);
        assert_eq!(moved.len(), 1);
        assert_eq!(groups[0].name().as_str(), "a");
        assert_eq!(groups[1].position(), 1);
    }
}
