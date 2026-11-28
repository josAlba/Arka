//! `ReorderServerGroups`: the complete list of groups in their new order (positions become
//! consecutive from 0).

use std::sync::Arc;

use arka_domain::inventory::reorder_groups;
use arka_domain::shared::ServerGroupId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, OutboxWriter, ServerGroupRepository};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ReorderServerGroups {
    /// Every group id, in the new order.
    pub group_ids: Vec<String>,
}

impl Command for ReorderServerGroups {
    type Output = ();
    const NAME: &'static str = "ReorderServerGroups";

    fn validate(&self) -> Result<(), AppError> {
        self.group_ids
            .iter()
            .try_for_each(|id| parse_id::<ServerGroupId>(id).map(drop))
    }
}

pub struct ReorderServerGroupsHandler {
    groups: Arc<dyn ServerGroupRepository>,
    outbox: Arc<dyn OutboxWriter>,
    clock: Arc<dyn Clock>,
}

impl ReorderServerGroupsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            groups: ctx.server_groups.clone(),
            outbox: ctx.outbox.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<ReorderServerGroups> for ReorderServerGroupsHandler {
    async fn handle(&self, cmd: ReorderServerGroups) -> Result<(), AppError> {
        let order = cmd
            .group_ids
            .iter()
            .map(|id| parse_id::<ServerGroupId>(id))
            .collect::<Result<Vec<_>, _>>()?;
        let mut groups = self.groups.list().await?;
        let before: Vec<_> = groups.iter().map(|g| (g.id(), g.position())).collect();
        let Some(event) = reorder_groups(&mut groups, &order, self.clock.now())? else {
            return Ok(());
        };
        for group in &mut groups {
            if !before.contains(&(group.id(), group.position())) {
                self.groups.save(group).await?;
            }
        }
        self.outbox.append(vec![event]).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::TestEnv;

    #[test]
    fn reorders_and_records_one_event() {
        let env = TestEnv::new();
        let a = env.seed_group("Producción");
        let b = env.seed_group("Clientes");
        let c = env.seed_group("Staging");
        let order = vec![c.id().to_string(), a.id().to_string(), b.id().to_string()];
        block_on(env.commands().dispatch(ReorderServerGroups {
            group_ids: order.clone(),
        }))
        .unwrap();
        let names: Vec<_> = env
            .server_groups
            .all()
            .iter()
            .map(|g| g.name().as_str().to_owned())
            .collect();
        assert_eq!(names, vec!["Staging", "Producción", "Clientes"]);
        assert_eq!(env.events_named("ServerGroupsReordered"), 1);
        // The same order again changes nothing.
        block_on(
            env.commands()
                .dispatch(ReorderServerGroups { group_ids: order }),
        )
        .unwrap();
        assert_eq!(env.events_named("ServerGroupsReordered"), 1);
    }

    #[test]
    fn an_incomplete_order_is_rejected() {
        let env = TestEnv::new();
        let a = env.seed_group("Producción");
        env.seed_group("Clientes");
        let err = block_on(env.commands().dispatch(ReorderServerGroups {
            group_ids: vec![a.id().to_string()],
        }))
        .unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.groupOrderMismatch");
    }
}
