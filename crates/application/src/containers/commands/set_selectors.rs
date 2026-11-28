//! `SetContainerGroupSelectors`: the rules of a group (rule editor, with a live preview in
//! `PreviewGroupMembership`).

use std::sync::Arc;

use arka_domain::containers::{ContainerGroupId, MembershipSelector};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::containers::ContainersContext;
use crate::containers::dto::SelectorDto;
use crate::containers::ports::ContainerGroupRepository;
use crate::containers::support::load_group;
use crate::error::AppError;
use crate::ports::Clock;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SetContainerGroupSelectors {
    pub group_id: String,
    pub selectors: Vec<SelectorDto>,
}

impl Command for SetContainerGroupSelectors {
    type Output = ();
    const NAME: &'static str = "SetContainerGroupSelectors";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ContainerGroupId>(&self.group_id)?;
        self.selectors
            .iter()
            .try_for_each(|s| MembershipSelector::try_from(s).map(drop))
    }
}

pub struct SetContainerGroupSelectorsHandler {
    groups: Arc<dyn ContainerGroupRepository>,
    clock: Arc<dyn Clock>,
}

impl SetContainerGroupSelectorsHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            groups: ctx.groups.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<SetContainerGroupSelectors> for SetContainerGroupSelectorsHandler {
    async fn handle(&self, cmd: SetContainerGroupSelectors) -> Result<(), AppError> {
        let id: ContainerGroupId = parse_id(&cmd.group_id)?;
        let selectors = cmd
            .selectors
            .iter()
            .map(MembershipSelector::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        let mut group = load_group(&*self.groups, id).await?;
        group.set_selectors(selectors, self.clock.now())?;
        if group.has_pending_events() {
            self.groups.save(&mut group).await?;
        }
        Ok(())
    }
}
