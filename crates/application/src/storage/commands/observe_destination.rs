//! `ObserveDestination` (internal, no IPC): the `VolumeWatcher` or a check of a remote
//! destination says whether it is reachable. Emits `DestinationConnected` /
//! `DestinationDisconnected` / `DestinationError` only on changes.

use arka_domain::shared::DestinationId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::support::load_destination;

/// What was observed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DestinationObservation {
    Connected,
    Disconnected,
    Unavailable { code: String, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObserveDestination {
    pub destination: DestinationId,
    pub observation: DestinationObservation,
}

impl Command for ObserveDestination {
    /// Whether the status changed.
    type Output = bool;
    const NAME: &'static str = "ObserveDestination";
}

pub struct ObserveDestinationHandler {
    ctx: StorageContext,
}

impl ObserveDestinationHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<ObserveDestination> for ObserveDestinationHandler {
    async fn handle(&self, cmd: ObserveDestination) -> Result<bool, AppError> {
        let mut destination = load_destination(&*self.ctx.destinations, cmd.destination).await?;
        let now = self.ctx.clock.now();
        let changed = match &cmd.observation {
            DestinationObservation::Connected => destination.mark_connected(now)?,
            DestinationObservation::Disconnected => destination.mark_disconnected(now)?,
            DestinationObservation::Unavailable { code, message } => {
                destination.mark_unavailable(code.clone(), message.clone(), now)?
            }
        };
        if changed {
            self.ctx.destinations.save(&mut destination).await?;
        }
        Ok(changed)
    }
}
