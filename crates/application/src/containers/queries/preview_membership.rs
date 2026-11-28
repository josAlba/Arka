//! `PreviewGroupMembership`: the rule editor shows, live, which containers would be in the
//! group, which would be taken from another one and which an earlier group keeps.

use std::sync::Arc;

use arka_domain::containers::{
    ContainerGroup, ContainerGroupId, ContainerGroupName, GroupMembershipResolver,
    MembershipSelector, ObservedContainer,
};
use arka_domain::shared::{IdentityColor, PaletteColor, ServerId};
use async_trait::async_trait;
use chrono::{TimeZone, Utc};

use super::get_container_map::unmatched;
use crate::bus::{Query, QueryHandler};
use crate::containers::ContainersContext;
use crate::containers::dto::{ContainerRefDto, MembershipPreviewDto, SelectorDto};
use crate::containers::ports::{ContainerGroupRepository, ContainerMapReader};
use crate::containers::support::facts;
use crate::error::AppError;
use crate::ports::SchematicReader;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewGroupMembership {
    /// The group being edited; `None` = a new group (at the end).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub group_id: Option<String>,
    pub selectors: Vec<SelectorDto>,
}

impl Query for PreviewGroupMembership {
    type Output = MembershipPreviewDto;
    const NAME: &'static str = "PreviewGroupMembership";

    fn validate(&self) -> Result<(), AppError> {
        if let Some(id) = &self.group_id {
            parse_id::<ContainerGroupId>(id)?;
        }
        self.selectors
            .iter()
            .try_for_each(|s| MembershipSelector::try_from(s).map(drop))
    }
}

pub struct PreviewGroupMembershipHandler {
    map: Arc<dyn ContainerMapReader>,
    groups: Arc<dyn ContainerGroupRepository>,
    schematic: Arc<dyn SchematicReader>,
}

impl PreviewGroupMembershipHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            map: ctx.map.clone(),
            groups: ctx.groups.clone(),
            schematic: ctx.schematic.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<PreviewGroupMembership> for PreviewGroupMembershipHandler {
    async fn handle(
        &self,
        query: PreviewGroupMembership,
    ) -> Result<MembershipPreviewDto, AppError> {
        let selectors = query
            .selectors
            .iter()
            .map(MembershipSelector::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        let current = self.groups.list().await?;
        let target = match &query.group_id {
            Some(raw) => {
                let id: ContainerGroupId = parse_id(raw)?;
                if !current.iter().any(|g| g.id() == id) {
                    return Err(AppError::not_found("container_group", id));
                }
                id
            }
            None => ContainerGroupId::new(),
        };
        // The groups as they would be: the edited one with the new rules (a draft is never
        // saved; it only feeds the pure resolver).
        let mut proposed: Vec<ContainerGroup> = current.clone();
        let epoch = Utc.timestamp_opt(0, 0).single().unwrap_or_default();
        match proposed.iter_mut().find(|g| g.id() == target) {
            Some(g) => g.set_selectors(selectors, epoch)?,
            None => {
                let position = u32::try_from(proposed.len()).unwrap_or(u32::MAX);
                let mut draft = ContainerGroup::create(
                    target,
                    ContainerGroupName::new("draft")?,
                    IdentityColor::Palette(PaletteColor::Identity1),
                    None,
                    position,
                    epoch,
                );
                draft.set_selectors(selectors, epoch)?;
                proposed.push(draft);
            }
        }
        let containers = self.map.containers().await?;
        let names: std::collections::HashMap<ServerId, String> = self
            .schematic
            .servers()
            .await?
            .into_iter()
            .map(|s| (s.id, s.name))
            .collect();
        let all: Vec<_> = containers.iter().map(|(s, c)| facts(*s, c)).collect();
        let to_ref = |server: ServerId, c: &ObservedContainer, group: Option<ContainerGroupId>| {
            ContainerRefDto {
                server_id: server.to_string(),
                server_name: names.get(&server).cloned().unwrap_or_default(),
                name: c.name.to_string(),
                image: c.image.to_string(),
                group_id: group.map(|g| g.to_string()),
            }
        };
        let draft = proposed.iter().find(|g| g.id() == target);
        let mut preview = MembershipPreviewDto {
            members: vec![],
            entering: vec![],
            leaving: vec![],
            shadowed: vec![],
            unmatched_selectors: draft.map(|g| unmatched(g, &all)).unwrap_or_default(),
        };
        for ((server, c), f) in containers.iter().zip(&all) {
            let before = GroupMembershipResolver::resolve(&current, f).map(|m| m.group);
            let after = GroupMembershipResolver::resolve(&proposed, f).map(|m| m.group);
            let in_target = after == Some(target);
            if in_target {
                preview.members.push(to_ref(*server, c, before));
                if before != Some(target) {
                    preview.entering.push(to_ref(*server, c, before));
                }
            } else {
                if before == Some(target) {
                    preview.leaving.push(to_ref(*server, c, after));
                }
                if draft.is_some_and(|g| g.selectors().iter().any(|s| s.matches(f))) {
                    preview.shadowed.push(to_ref(*server, c, after));
                }
            }
        }
        Ok(preview)
    }
}
