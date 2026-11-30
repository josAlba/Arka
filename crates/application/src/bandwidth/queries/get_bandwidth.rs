//! `GetBandwidth`: the general limit, the limit of every network destination and server, and
//! the ones in force now (Ajustes → *Red*, the editors of destinations and servers).

use std::sync::Arc;

use async_trait::async_trait;

use crate::bandwidth::dto::{
    BandwidthDto, BandwidthNowDto, BandwidthPolicyDto, DestinationBandwidthDto, ServerBandwidthDto,
};
use crate::bandwidth::ports::BandwidthSettingsStore;
use crate::bandwidth::{BandwidthContext, destination_is_limitable, server_is_limitable};
use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{BandwidthDirection, BandwidthGovernor, BandwidthScope, ServerRepository};
use crate::storage::ports::DestinationRepository;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetBandwidth {}

impl Query for GetBandwidth {
    type Output = BandwidthDto;
    const NAME: &'static str = "GetBandwidth";
}

pub struct GetBandwidthHandler {
    settings: Arc<dyn BandwidthSettingsStore>,
    governor: Arc<dyn BandwidthGovernor>,
    destinations: Arc<dyn DestinationRepository>,
    servers: Arc<dyn ServerRepository>,
}

impl GetBandwidthHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, bandwidth: &BandwidthContext) -> Self {
        Self {
            settings: bandwidth.settings.clone(),
            governor: bandwidth.governor.clone(),
            destinations: bandwidth.destinations.clone(),
            servers: ctx.servers.clone(),
        }
    }

    fn now(&self, scopes: &[BandwidthScope]) -> BandwidthNowDto {
        BandwidthNowDto {
            upload: self.governor.limit_now(scopes, BandwidthDirection::Upload),
            download: self
                .governor
                .limit_now(scopes, BandwidthDirection::Download),
        }
    }
}

#[async_trait]
impl QueryHandler<GetBandwidth> for GetBandwidthHandler {
    async fn handle(&self, _q: GetBandwidth) -> Result<BandwidthDto, AppError> {
        let general = self.settings.general().await?;
        let mut destinations: Vec<DestinationBandwidthDto> = self
            .destinations
            .list()
            .await?
            .into_iter()
            .filter(|d| !d.is_removed())
            .map(|d| {
                let limitable = destination_is_limitable(&d);
                let scopes = [BandwidthScope::Destination(d.id())];
                DestinationBandwidthDto {
                    destination_id: d.id().to_string(),
                    name: d.name().as_str().to_owned(),
                    limitable,
                    policy: d.bandwidth().map(BandwidthPolicyDto::from),
                    now: if limitable {
                        self.now(&scopes)
                    } else {
                        BandwidthNowDto::default()
                    },
                }
            })
            .collect();
        destinations.sort_by_key(|d| d.name.to_lowercase());
        let mut servers: Vec<ServerBandwidthDto> = self
            .servers
            .list()
            .await?
            .into_iter()
            .map(|s| {
                let limitable = server_is_limitable(&s);
                let (policy, apply_to_databases) = ServerBandwidthDto::policy_of(s.bandwidth());
                ServerBandwidthDto {
                    server_id: s.id().to_string(),
                    name: s.name().as_str().to_owned(),
                    limitable,
                    policy,
                    apply_to_databases,
                    now: if limitable {
                        self.now(&[BandwidthScope::Server(s.id())])
                    } else {
                        BandwidthNowDto::default()
                    },
                }
            })
            .collect();
        servers.sort_by_key(|s| s.name.to_lowercase());
        Ok(BandwidthDto {
            general: general.as_ref().map(BandwidthPolicyDto::from),
            general_now: self.now(&[BandwidthScope::General]),
            destinations,
            servers,
        })
    }
}
