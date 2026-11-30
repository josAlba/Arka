//! `SetGlobalBandwidth(policy?)`: the general limit (Ajustes → *Red*, SDD §10.17). It applies
//! at once to the transfers in flight. `None` (or a policy without any rate) removes it.

use std::sync::Arc;

use async_trait::async_trait;

use crate::bandwidth::BandwidthContext;
use crate::bandwidth::dto::{BandwidthPolicyDto, policy_of};
use crate::bandwidth::ports::BandwidthSettingsStore;
use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::dto::{ActivityCategory, ActivityLevel};
use crate::error::AppError;
use crate::ops::ports::ActivityRecorder;
use crate::ports::{BandwidthGovernor, Clock};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SetGlobalBandwidth {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub policy: Option<BandwidthPolicyDto>,
}

impl Command for SetGlobalBandwidth {
    type Output = ();
    const NAME: &'static str = "SetGlobalBandwidth";
    // The settings store is not transactional (like the pause of the schedule).
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        policy_of(self.policy.as_ref())
            .map(drop)
            .map_err(Into::into)
    }
}

pub struct SetGlobalBandwidthHandler {
    settings: Arc<dyn BandwidthSettingsStore>,
    governor: Arc<dyn BandwidthGovernor>,
    activity: Arc<dyn ActivityRecorder>,
    clock: Arc<dyn Clock>,
}

impl SetGlobalBandwidthHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, bandwidth: &BandwidthContext) -> Self {
        Self {
            settings: bandwidth.settings.clone(),
            governor: bandwidth.governor.clone(),
            activity: bandwidth.activity.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<SetGlobalBandwidth> for SetGlobalBandwidthHandler {
    async fn handle(&self, cmd: SetGlobalBandwidth) -> Result<(), AppError> {
        let policy = policy_of(cmd.policy.as_ref())?;
        if self.settings.general().await? == policy {
            return Ok(());
        }
        self.settings.set_general(policy.clone()).await?;
        let message = if policy.is_some() {
            "Límite de ancho de banda general cambiado"
        } else {
            "Límite de ancho de banda general quitado"
        };
        self.governor.set_general(policy);
        if let Err(e) = self
            .activity
            .record(
                self.clock.now(),
                ActivityCategory::Config,
                ActivityLevel::Info,
                "settings.bandwidthChanged",
                message.to_owned(),
            )
            .await
        {
            tracing::warn!(error = %e, "bandwidth change not recorded in the activity log");
        }
        Ok(())
    }
}
