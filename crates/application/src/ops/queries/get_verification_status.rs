//! `GetVerificationStatus`: the schedule of the periodic verification and the pass in flight.

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::dto::VerificationStatusDto;
use crate::ops::ports::VerificationRunner;
use crate::ports::SettingsRepository;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetVerificationStatus;

impl Query for GetVerificationStatus {
    type Output = VerificationStatusDto;
    const NAME: &'static str = "GetVerificationStatus";
}

pub struct GetVerificationStatusHandler {
    settings: Arc<dyn SettingsRepository>,
    runner: Arc<dyn VerificationRunner>,
}

impl GetVerificationStatusHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, ops: &OpsContext) -> Self {
        Self {
            settings: ctx.settings.clone(),
            runner: ops.verification.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetVerificationStatus> for GetVerificationStatusHandler {
    async fn handle(&self, _: GetVerificationStatus) -> Result<VerificationStatusDto, AppError> {
        let schedule = self.settings.get().await?.verification;
        Ok(VerificationStatusDto::new(schedule, self.runner.progress()))
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::ops::testing::OpsFakes;
    use crate::testing::TestEnv;

    #[test]
    fn schedule_and_progress() {
        let env = TestEnv::new();
        let ops = OpsFakes::new();
        let dto = block_on(ops.queries(&env).ask(GetVerificationStatus)).unwrap();
        assert!(dto.enabled);
        assert_eq!(dto.every_days, 7);
        assert!(!dto.running);
        ops.runner.start();
        let dto = block_on(ops.queries(&env).ask(GetVerificationStatus)).unwrap();
        assert!(dto.running);
    }
}
