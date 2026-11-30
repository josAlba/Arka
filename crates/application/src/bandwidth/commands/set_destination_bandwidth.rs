//! `SetDestinationBandwidth(destination, policy?)`: the limit of the reads and writes of a
//! network destination (SDD §10.17). This Mac and the volumes mounted here are never limited.

use std::sync::Arc;

use arka_domain::DomainError;
use arka_domain::shared::DestinationId;
use async_trait::async_trait;

use crate::bandwidth::dto::{BandwidthPolicyDto, policy_of};
use crate::bandwidth::{BandwidthContext, destination_is_limitable};
use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{BandwidthGovernor, Clock};
use crate::storage::ports::DestinationRepository;
use crate::storage::support::load_destination;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SetDestinationBandwidth {
    pub destination_id: String,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub policy: Option<BandwidthPolicyDto>,
}

impl Command for SetDestinationBandwidth {
    type Output = ();
    const NAME: &'static str = "SetDestinationBandwidth";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id)?;
        policy_of(self.policy.as_ref())
            .map(drop)
            .map_err(Into::into)
    }
}

pub struct SetDestinationBandwidthHandler {
    destinations: Arc<dyn DestinationRepository>,
    governor: Arc<dyn BandwidthGovernor>,
    clock: Arc<dyn Clock>,
}

impl SetDestinationBandwidthHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, bandwidth: &BandwidthContext) -> Self {
        Self {
            destinations: bandwidth.destinations.clone(),
            governor: bandwidth.governor.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<SetDestinationBandwidth> for SetDestinationBandwidthHandler {
    async fn handle(&self, cmd: SetDestinationBandwidth) -> Result<(), AppError> {
        let policy = policy_of(cmd.policy.as_ref())?;
        let mut destination =
            load_destination(&*self.destinations, parse_id(&cmd.destination_id)?).await?;
        if policy.is_some() && !destination_is_limitable(&destination) {
            return Err(DomainError::InvalidValue {
                field: "policy",
                reason: "only network destinations can be limited".to_owned(),
            }
            .into());
        }
        if destination.set_bandwidth(policy.clone(), self.clock.now())? {
            self.destinations.save(&mut destination).await?;
            self.governor.set_destination(destination.id(), policy);
        }
        Ok(())
    }
}
