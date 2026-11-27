//! `MarkDockerUnreachable` (internal: the monitor, when the connection or the API fails
//! with monitoring active). Turning monitoring off never dispatches it.

use std::sync::Arc;

use arka_domain::containers::{ContainerInventory, UnreachableReason};
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::containers::ContainersContext;
use crate::containers::ports::ContainerInventoryRepository;
use crate::error::AppError;
use crate::ports::Clock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkDockerUnreachable {
    pub server_id: ServerId,
    pub reason: UnreachableReason,
}

impl Command for MarkDockerUnreachable {
    type Output = ();
    const NAME: &'static str = "MarkDockerUnreachable";
    const TRANSACTIONAL: bool = false;
}

pub struct MarkDockerUnreachableHandler {
    inventories: Arc<dyn ContainerInventoryRepository>,
    clock: Arc<dyn Clock>,
}

impl MarkDockerUnreachableHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            inventories: ctx.inventories.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<MarkDockerUnreachable> for MarkDockerUnreachableHandler {
    async fn handle(&self, cmd: MarkDockerUnreachable) -> Result<(), AppError> {
        let mut inventory = self
            .inventories
            .get(cmd.server_id)
            .await?
            .unwrap_or_else(|| ContainerInventory::new(cmd.server_id));
        inventory.mark_unreachable(cmd.reason, self.clock.now())?;
        if inventory.has_pending_events() {
            self.inventories.save(&mut inventory).await?;
        }
        Ok(())
    }
}
