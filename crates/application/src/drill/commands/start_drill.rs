//! `StartDrill`: "Probar restauración" on a version of the Registro (SDD §10.11). Queues a
//! drill of the version (one at a time, in the background) and returns its id; the drill
//! already queued or running for the version keeps its id.

use std::sync::Arc;

use arka_domain::drill::DrillTrigger;
use arka_domain::shared::VersionId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::drill::DrillContext;
use crate::drill::scheduler::enqueue;
use crate::error::AppError;
use crate::ports::VersionRepository;
use crate::support::{load_version, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct StartDrill {
    pub version_id: String,
}

impl Command for StartDrill {
    type Output = String;
    const NAME: &'static str = "StartDrill";
    /// The runtime must see the drill as soon as it is queued.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<VersionId>(&self.version_id).map(drop)
    }
}

pub struct StartDrillHandler {
    versions: Arc<dyn VersionRepository>,
    drill: DrillContext,
}

impl StartDrillHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, drill: &DrillContext) -> Self {
        Self {
            versions: ctx.versions.clone(),
            drill: drill.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<StartDrill> for StartDrillHandler {
    async fn handle(&self, cmd: StartDrill) -> Result<String, AppError> {
        let version = load_version(&*self.versions, parse_id(&cmd.version_id)?).await?;
        if !version.status().is_available() {
            return Err(AppError::Unavailable(format!(
                "version {} is {}",
                version.id(),
                version.status().as_str()
            )));
        }
        let id = enqueue(
            &self.drill.progress,
            &*self.drill.runner,
            version.id(),
            version.plan_id(),
            DrillTrigger::Manual,
        )?;
        tracing::info!(drill = %id, version = %version.id(), "drill queued by hand");
        Ok(id.to_string())
    }
}
