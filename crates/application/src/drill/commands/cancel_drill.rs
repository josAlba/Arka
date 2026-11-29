//! `CancelDrill`: stops a queued or running drill. Its temporary files (and its test
//! database) are deleted and nothing is recorded.

use arka_domain::shared::DrillId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::drill::DrillContext;
use crate::error::AppError;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CancelDrill {
    pub drill_id: String,
}

impl Command for CancelDrill {
    type Output = ();
    const NAME: &'static str = "CancelDrill";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DrillId>(&self.drill_id).map(drop)
    }
}

pub struct CancelDrillHandler {
    drill: DrillContext,
}

impl CancelDrillHandler {
    #[must_use]
    pub fn new(drill: &DrillContext) -> Self {
        Self {
            drill: drill.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<CancelDrill> for CancelDrillHandler {
    async fn handle(&self, cmd: CancelDrill) -> Result<(), AppError> {
        let id: DrillId = parse_id(&cmd.drill_id)?;
        if self.drill.runner.cancel(id) {
            Ok(())
        } else {
            Err(AppError::not_found("drill", id))
        }
    }
}
