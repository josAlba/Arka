//! `UpdateDestination`: renames it, corrects its kind or changes its credentials / share.
//! The root folder moves with `MoveDestinationRoot`.

use arka_domain::DomainError;
use arka_domain::shared::DestinationId;
use arka_domain::storage::{DestinationKind, DestinationLocation, DestinationName};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::{DestinationKindDto, DestinationLocationInput};
use crate::storage::support::{
    ensure_name_free, load_destination, location_secrets, parse_location,
};
use crate::support::{forget_secrets, parse_id, store_secrets};

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct UpdateDestination {
    pub destination_id: String,
    pub name: String,
    pub kind: DestinationKindDto,
    /// `None` keeps the location. Its root must not change here.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub location: Option<DestinationLocationInput>,
}

impl Command for UpdateDestination {
    type Output = ();
    const NAME: &'static str = "UpdateDestination";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id)?;
        DestinationName::new(&self.name)?;
        Ok(())
    }
}

pub struct UpdateDestinationHandler {
    ctx: StorageContext,
}

impl UpdateDestinationHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

/// The location keeps its folder (volume + root, or root of the server).
fn same_root(a: &DestinationLocation, b: &DestinationLocation) -> bool {
    match (a, b) {
        (DestinationLocation::ThisMac, DestinationLocation::ThisMac) => true,
        (
            DestinationLocation::Volume {
                volume: va,
                root: ra,
                ..
            },
            DestinationLocation::Volume {
                volume: vb,
                root: rb,
                ..
            },
        ) => va == vb && ra == rb,
        (
            DestinationLocation::Remote { root: ra, .. },
            DestinationLocation::Remote { root: rb, .. },
        ) => ra == rb,
        (
            DestinationLocation::S3 {
                bucket: ba,
                prefix: pa,
                ..
            },
            DestinationLocation::S3 {
                bucket: bb,
                prefix: pb,
                ..
            },
        ) => ba == bb && pa == pb,
        (
            DestinationLocation::WebDav {
                url: ua, root: ra, ..
            },
            DestinationLocation::WebDav {
                url: ub, root: rb, ..
            },
        ) => ua.host() == ub.host() && ua.path() == ub.path() && ra == rb,
        _ => false,
    }
}

#[async_trait]
impl CommandHandler<UpdateDestination> for UpdateDestinationHandler {
    async fn handle(&self, cmd: UpdateDestination) -> Result<(), AppError> {
        let id: DestinationId = parse_id(&cmd.destination_id)?;
        let mut destination = load_destination(&*self.ctx.destinations, id).await?;
        let name = DestinationName::new(&cmd.name)?;
        ensure_name_free(&*self.ctx.destinations, &name, Some(id)).await?;
        let (location, secrets) = match &cmd.location {
            Some(input) => parse_location(input, id, Some(destination.location()))?,
            None => (destination.location().clone(), Vec::new()),
        };
        if !same_root(destination.location(), &location) {
            return Err(DomainError::invalid_root().into());
        }
        let old_refs = location_secrets(destination.location());
        destination.update(
            name,
            DestinationKind::from(cmd.kind),
            location,
            self.ctx.clock.now(),
        )?;
        store_secrets(&*self.ctx.secrets, &secrets).await?;
        self.ctx.destinations.save(&mut destination).await?;
        let kept = location_secrets(destination.location());
        let stale: Vec<_> = old_refs.into_iter().filter(|r| !kept.contains(r)).collect();
        forget_secrets(&*self.ctx.secrets, &stale).await;
        self.ctx.stores.forget(id);
        Ok(())
    }
}
