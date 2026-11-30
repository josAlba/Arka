//! `SetServerBandwidth(server, policy?, applyToDatabases)`: the limit of the file transfers
//! of a server (extraction, restores, the file explorer) and, when asked, of its database
//! dumps and restores (SDD §10.17). *Este Mac* is never limited.

use std::sync::Arc;

use arka_domain::DomainError;
use arka_domain::inventory::ServerBandwidth;
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::bandwidth::dto::{BandwidthPolicyDto, policy_of};
use crate::bandwidth::{BandwidthContext, server_is_limitable};
use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{BandwidthGovernor, Clock, ServerRepository};
use crate::support::{load_server, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SetServerBandwidth {
    pub server_id: String,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub policy: Option<BandwidthPolicyDto>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub apply_to_databases: bool,
}

impl Command for SetServerBandwidth {
    type Output = ();
    const NAME: &'static str = "SetServerBandwidth";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        policy_of(self.policy.as_ref())
            .map(drop)
            .map_err(Into::into)
    }
}

pub struct SetServerBandwidthHandler {
    servers: Arc<dyn ServerRepository>,
    governor: Arc<dyn BandwidthGovernor>,
    clock: Arc<dyn Clock>,
}

impl SetServerBandwidthHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, bandwidth: &BandwidthContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            governor: bandwidth.governor.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<SetServerBandwidth> for SetServerBandwidthHandler {
    async fn handle(&self, cmd: SetServerBandwidth) -> Result<(), AppError> {
        let policy = policy_of(cmd.policy.as_ref())?;
        let mut server = load_server(&*self.servers, parse_id(&cmd.server_id)?).await?;
        if policy.is_some() && !server_is_limitable(&server) {
            return Err(DomainError::InvalidValue {
                field: "policy",
                reason: "this computer is never limited".to_owned(),
            }
            .into());
        }
        let bandwidth = policy.map(|p| ServerBandwidth::new(p, cmd.apply_to_databases));
        if server.set_bandwidth(bandwidth.clone(), self.clock.now()) {
            self.servers.save(&mut server).await?;
            self.governor.set_server(server.id(), bandwidth);
        }
        Ok(())
    }
}
