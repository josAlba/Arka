//! `StartVerification` ("Verificar todo ahora"): starts a pass of the periodic verification
//! over every stored version, in the background.

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::ports::VerificationRunner;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct StartVerification;

impl Command for StartVerification {
    /// `false`: a pass is already running.
    type Output = bool;
    const NAME: &'static str = "StartVerification";
    const TRANSACTIONAL: bool = false;
}

pub struct StartVerificationHandler {
    runner: Arc<dyn VerificationRunner>,
}

impl StartVerificationHandler {
    #[must_use]
    pub fn new(ops: &OpsContext) -> Self {
        Self {
            runner: ops.verification.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<StartVerification> for StartVerificationHandler {
    async fn handle(&self, _: StartVerification) -> Result<bool, AppError> {
        Ok(self.runner.start())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::ops::testing::OpsFakes;
    use crate::testing::TestEnv;

    #[test]
    fn starts_once() {
        let env = TestEnv::new();
        let ops = OpsFakes::new();
        let bus = ops.commands(&env);
        assert!(block_on(bus.dispatch(StartVerification)).unwrap());
        assert!(
            !block_on(bus.dispatch(StartVerification)).unwrap(),
            "already running"
        );
        assert_eq!(ops.runner.starts(), 1);
    }
}
