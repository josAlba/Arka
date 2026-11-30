//! `CompactRepository` ("Compactar ahora", SDD §10.16): asks the runtime to compact the
//! deduplicated repository of a destination now. The compaction runs in the background and
//! leaves its summary in the activity.

use arka_domain::shared::DestinationId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::ports::CompactionReason;
use crate::storage::support::load_destination;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CompactRepository {
    pub destination_id: String,
}

impl Command for CompactRepository {
    type Output = ();
    const NAME: &'static str = "CompactRepository";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id).map(drop)
    }
}

pub struct CompactRepositoryHandler {
    ctx: StorageContext,
}

impl CompactRepositoryHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<CompactRepository> for CompactRepositoryHandler {
    async fn handle(&self, cmd: CompactRepository) -> Result<(), AppError> {
        let id: DestinationId = parse_id(&cmd.destination_id)?;
        let destination = load_destination(&*self.ctx.destinations, id).await?;
        let mounted = match self.ctx.stores.store(&destination).await {
            Ok(store) => store.status().await.is_ok_and(|s| s.mounted),
            Err(_) => false,
        };
        if !mounted {
            return Err(AppError::Unavailable(format!(
                "{} no está conectado: conéctalo para compactarlo",
                destination.name()
            )));
        }
        self.ctx.compaction.compact(id, CompactionReason::Manual);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::storage::testing::StorageFakes;
    use crate::testing::TestEnv;

    #[test]
    fn asks_the_runtime_for_a_compaction() {
        let env = TestEnv::new();
        let fakes = StorageFakes::new(&env);
        let (usb, _) = fakes.seed_usb(&env, "Pendrive azul", "1234-ABCD");
        block_on(
            CompactRepositoryHandler::new(&fakes.ctx).handle(CompactRepository {
                destination_id: usb.id().to_string(),
            }),
        )
        .unwrap();
        assert_eq!(
            *fakes.compaction.requests.lock().unwrap(),
            vec![(usb.id(), CompactionReason::Manual)]
        );
        assert!(
            block_on(
                CompactRepositoryHandler::new(&fakes.ctx).handle(CompactRepository {
                    destination_id: arka_domain::shared::DestinationId::new().to_string(),
                })
            )
            .is_err()
        );
    }
}
