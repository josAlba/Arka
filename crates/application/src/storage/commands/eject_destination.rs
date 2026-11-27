//! `EjectDestination` (RF-40): waits for the writes in flight and unmounts the volume.

use arka_domain::shared::DestinationId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::EjectReportDto;
use crate::storage::ports::mounted_volume;
use crate::storage::support::load_destination;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct EjectDestination {
    pub destination_id: String,
}

impl Command for EjectDestination {
    type Output = EjectReportDto;
    const NAME: &'static str = "EjectDestination";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id).map(drop)
    }
}

pub struct EjectDestinationHandler {
    ctx: StorageContext,
}

impl EjectDestinationHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<EjectDestination> for EjectDestinationHandler {
    async fn handle(&self, cmd: EjectDestination) -> Result<EjectReportDto, AppError> {
        let id: DestinationId = parse_id(&cmd.destination_id)?;
        let destination = load_destination(&*self.ctx.destinations, id).await?;
        let Some(volume) = destination.location().volume().cloned() else {
            return Err(AppError::Unavailable(
                "solo se pueden expulsar discos, pendrives y NAS montados".into(),
            ));
        };
        let Some(info) = mounted_volume(&*self.ctx.volumes, &volume) else {
            return Ok(EjectReportDto {
                ejected: false,
                waited_writes: false,
                message: Some(format!("{} no está conectado", destination.name())),
            });
        };
        if info.is_system {
            return Err(AppError::Unavailable(
                "el disco del sistema no se puede expulsar".into(),
            ));
        }
        self.ctx.stores.wait_idle(id).await;
        match self.ctx.volumes.eject(&volume).await {
            Ok(()) => Ok(EjectReportDto {
                ejected: true,
                waited_writes: true,
                message: None,
            }),
            Err(e) => Ok(EjectReportDto {
                ejected: false,
                waited_writes: true,
                message: Some(format!("No se pudo expulsar {}: {e}", info.name)),
            }),
        }
    }
}
