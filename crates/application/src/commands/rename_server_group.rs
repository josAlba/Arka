//! `RenameServerGroup`.

use std::sync::Arc;

use arka_domain::inventory::ServerGroupName;
use arka_domain::shared::ServerGroupId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, ServerGroupRepository};
use crate::support::{ensure_group_name_free, load_group, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RenameServerGroup {
    pub group_id: String,
    pub name: String,
}

impl Command for RenameServerGroup {
    type Output = ();
    const NAME: &'static str = "RenameServerGroup";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerGroupId>(&self.group_id)?;
        ServerGroupName::new(&self.name)
            .map(drop)
            .map_err(Into::into)
    }
}

pub struct RenameServerGroupHandler {
    groups: Arc<dyn ServerGroupRepository>,
    clock: Arc<dyn Clock>,
}

impl RenameServerGroupHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            groups: ctx.server_groups.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<RenameServerGroup> for RenameServerGroupHandler {
    async fn handle(&self, cmd: RenameServerGroup) -> Result<(), AppError> {
        let mut group = load_group(&*self.groups, parse_id(&cmd.group_id)?).await?;
        let name = ServerGroupName::new(&cmd.name)?;
        ensure_group_name_free(&*self.groups, &name, Some(group.id())).await?;
        group.rename(name, self.clock.now());
        self.groups.save(&mut group).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::TestEnv;

    #[test]
    fn renames_and_checks_uniqueness() {
        let env = TestEnv::new();
        let prod = env.seed_group("Producción");
        env.seed_group("Clientes");
        let rename = |name: &str| RenameServerGroup {
            group_id: prod.id().to_string(),
            name: name.into(),
        };
        block_on(env.commands().dispatch(rename("Prod"))).unwrap();
        assert_eq!(env.group(prod.id()).unwrap().name().as_str(), "Prod");
        assert_eq!(env.events_named("ServerGroupRenamed"), 1);
        // Same name ignoring case for itself is fine; another group's name is not.
        block_on(env.commands().dispatch(rename("PROD"))).unwrap();
        let err = block_on(env.commands().dispatch(rename("clientes"))).unwrap_err();
        assert_eq!(err.code(), "name_taken");
        let missing = RenameServerGroup {
            group_id: ServerGroupId::new().to_string(),
            name: "x".into(),
        };
        assert_eq!(
            block_on(env.commands().dispatch(missing))
                .unwrap_err()
                .code(),
            "not_found"
        );
    }
}
