//! `ObserveContainers` (internal: only the monitor dispatches it, no IPC). The aggregate
//! decides which transitions are events; an unchanged inventory is not saved.

use std::sync::Arc;

use arka_domain::containers::{ContainerInventory, InventorySnapshot};
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::containers::ContainersContext;
use crate::containers::ports::ContainerInventoryRepository;
use crate::error::AppError;
use crate::ports::Clock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObserveContainers {
    pub server_id: ServerId,
    pub snapshot: InventorySnapshot,
}

impl Command for ObserveContainers {
    type Output = ();
    const NAME: &'static str = "ObserveContainers";
    // Every 2 s per watched server: no write transaction unless something changed (the
    // repository saves the aggregate and its events atomically on its own).
    const TRANSACTIONAL: bool = false;
}

pub struct ObserveContainersHandler {
    inventories: Arc<dyn ContainerInventoryRepository>,
    clock: Arc<dyn Clock>,
}

impl ObserveContainersHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            inventories: ctx.inventories.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<ObserveContainers> for ObserveContainersHandler {
    async fn handle(&self, cmd: ObserveContainers) -> Result<(), AppError> {
        let mut inventory = self
            .inventories
            .get(cmd.server_id)
            .await?
            .unwrap_or_else(|| ContainerInventory::new(cmd.server_id));
        inventory.observe(cmd.snapshot, self.clock.now())?;
        if inventory.has_pending_events() {
            self.inventories.save(&mut inventory).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use arka_time::SignedDuration;
    use futures::executor::block_on;

    use super::*;
    use crate::containers::testing::{ContainersEnv, observation};

    #[test]
    fn saves_only_when_something_changed() {
        let env = ContainersEnv::new();
        let server = env.seed_plain_server("web-01");
        let snapshot = InventorySnapshot {
            engine_version: "27.3.1".into(),
            containers: vec![observation(1, "shop-db", None)],
        };
        let observe = || {
            block_on(env.commands().dispatch(ObserveContainers {
                server_id: server,
                snapshot: snapshot.clone(),
            }))
            .unwrap();
        };
        observe();
        let saves = env.inventory_saves();
        assert_eq!(saves, 1);
        env.advance(SignedDuration::from_secs(2));
        observe();
        assert_eq!(env.inventory_saves(), saves, "identical: not saved");
        assert_eq!(env.events_named("ContainerDiscovered"), 1);
    }
}
