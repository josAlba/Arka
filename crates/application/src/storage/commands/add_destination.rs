//! `AddDestination` (RF-35): a disk, a pen drive, a NAS or a server where versions are kept.

use arka_domain::shared::DestinationId;
use arka_domain::storage::{Destination, DestinationKind, DestinationLocation, DestinationName};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::{DestinationKindDto, DestinationLocationInput};
use crate::storage::ports::mounted_volume;
use crate::storage::support::{ensure_name_free, parse_location};
use crate::support::{forget_secrets, store_secrets};

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct AddDestination {
    pub name: String,
    pub kind: DestinationKindDto,
    pub location: DestinationLocationInput,
}

impl Command for AddDestination {
    type Output = String;
    const NAME: &'static str = "AddDestination";
    /// Writes the keychain and reads the volumes: not inside the single writer.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        DestinationName::new(&self.name)?;
        if matches!(self.kind, DestinationKindDto::ThisMac) {
            return Err(arka_domain::DomainError::InvalidTargets(
                "there is only one destination of this computer",
            )
            .into());
        }
        Ok(())
    }
}

pub struct AddDestinationHandler {
    ctx: StorageContext,
}

impl AddDestinationHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<AddDestination> for AddDestinationHandler {
    async fn handle(&self, cmd: AddDestination) -> Result<String, AppError> {
        let name = DestinationName::new(&cmd.name)?;
        ensure_name_free(&*self.ctx.destinations, &name, None).await?;
        let id = DestinationId::new();
        let (location, secrets) = parse_location(&cmd.location, id, None)?;
        let kind = DestinationKind::from(cmd.kind);
        // A read-only volume cannot hold versions (SDD §6.11).
        if let DestinationLocation::Volume { volume, .. } = &location
            && let Some(info) = mounted_volume(&*self.ctx.volumes, volume)
            && info.read_only
        {
            return Err(AppError::Unavailable(format!(
                "{} es de solo lectura: no puede guardar copias",
                info.name
            )));
        }
        let now = self.ctx.clock.now();
        let mut destination = Destination::add(id, name, kind, location, now)?;
        if let DestinationLocation::Volume { volume, .. } = destination.location()
            && mounted_volume(&*self.ctx.volumes, volume).is_some()
        {
            destination.mark_connected(now)?;
        }
        store_secrets(&*self.ctx.secrets, &secrets).await?;
        if let Err(e) = self.ctx.destinations.save(&mut destination).await {
            let refs: Vec<arka_domain::inventory::SecretRef> =
                secrets.into_iter().map(|(r, _)| r).collect();
            forget_secrets(&*self.ctx.secrets, &refs).await;
            return Err(e.into());
        }
        tracing::info!(destination_id = %id, kind = %kind, "destination added");
        Ok(id.to_string())
    }
}
