//! Bandwidth limits (SDD §10.17, RF-67, ADR-013 §10): the general limit (Ajustes → *Red*),
//! the limit of each destination and of each server, with optional time windows. The token
//! buckets live in the infrastructure ([`crate::ports::BandwidthGovernor`]); this context
//! keeps the policies and tells the governor when they change.

pub mod commands;
pub mod dto;
pub mod ports;
pub mod queries;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use arka_domain::inventory::{Access, Server};
use arka_domain::storage::{Destination, DestinationLocation};

use self::commands::{
    SetDestinationBandwidth, SetDestinationBandwidthHandler, SetGlobalBandwidth,
    SetGlobalBandwidthHandler, SetServerBandwidth, SetServerBandwidthHandler,
};
use self::ports::BandwidthSettingsStore;
use self::queries::{GetBandwidth, GetBandwidthHandler};
use crate::bus::{CommandBusBuilder, QueryBusBuilder};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ops::ports::ActivityRecorder;
use crate::ports::{BandwidthGovernor, ServerRepository};
use crate::storage::ports::DestinationRepository;

/// What the bandwidth handlers need, besides the [`AppContext`].
#[derive(Clone)]
pub struct BandwidthContext {
    pub governor: Arc<dyn BandwidthGovernor>,
    pub settings: Arc<dyn BandwidthSettingsStore>,
    pub destinations: Arc<dyn DestinationRepository>,
    /// The change of the general limit in the activity (the others are audited events).
    pub activity: Arc<dyn ActivityRecorder>,
}

/// Registers the commands of the limits.
#[must_use]
pub fn register_commands(
    builder: CommandBusBuilder,
    ctx: &AppContext,
    bandwidth: &BandwidthContext,
) -> CommandBusBuilder {
    builder
        .handler::<SetGlobalBandwidth>(Arc::new(SetGlobalBandwidthHandler::new(ctx, bandwidth)))
        .handler::<SetDestinationBandwidth>(Arc::new(SetDestinationBandwidthHandler::new(
            ctx, bandwidth,
        )))
        .handler::<SetServerBandwidth>(Arc::new(SetServerBandwidthHandler::new(ctx, bandwidth)))
}

/// Registers `GetBandwidth`.
#[must_use]
pub fn register_queries(
    builder: QueryBusBuilder,
    ctx: &AppContext,
    bandwidth: &BandwidthContext,
) -> QueryBusBuilder {
    builder.handler::<GetBandwidth>(Arc::new(GetBandwidthHandler::new(ctx, bandwidth)))
}

/// Network destinations (SFTP, FTP, S3, WebDAV) can be limited; this Mac and the volumes
/// mounted here cannot (SDD §10.17).
#[must_use]
pub fn destination_is_limitable(destination: &Destination) -> bool {
    matches!(
        destination.location(),
        DestinationLocation::Remote { .. }
            | DestinationLocation::S3 { .. }
            | DestinationLocation::WebDav { .. }
    )
}

/// Any server reached through the network can be limited; *Este Mac* cannot.
#[must_use]
pub fn server_is_limitable(server: &Server) -> bool {
    server
        .accesses()
        .iter()
        .any(|a| !matches!(a, Access::Local { .. }))
}

/// Hands every stored limit to the governor (at start).
///
/// # Errors
/// When a repository cannot be read.
pub async fn load_limits(
    governor: &dyn BandwidthGovernor,
    settings: &dyn BandwidthSettingsStore,
    servers: &dyn ServerRepository,
    destinations: &dyn DestinationRepository,
) -> Result<(), AppError> {
    governor.set_general(settings.general().await?);
    for d in destinations.list().await? {
        if destination_is_limitable(&d) {
            governor.set_destination(d.id(), d.bandwidth().cloned());
        }
    }
    for s in servers.list().await? {
        if server_is_limitable(&s) {
            governor.set_server(s.id(), s.bandwidth().cloned());
        }
    }
    Ok(())
}
