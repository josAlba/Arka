//! `PinVersion`: protects a version from retention and manual deletion.

use std::sync::Arc;

use arka_domain::shared::VersionId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, VersionRepository};
use crate::support::{load_version, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PinVersion {
    pub version_id: String,
}

impl Command for PinVersion {
    type Output = ();
    const NAME: &'static str = "PinVersion";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<VersionId>(&self.version_id).map(drop)
    }
}

pub struct PinVersionHandler {
    versions: Arc<dyn VersionRepository>,
    clock: Arc<dyn Clock>,
}

impl PinVersionHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            versions: ctx.versions.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<PinVersion> for PinVersionHandler {
    async fn handle(&self, cmd: PinVersion) -> Result<(), AppError> {
        let mut version = load_version(&*self.versions, parse_id(&cmd.version_id)?).await?;
        version.pin(self.clock.now())?;
        self.versions.save(&mut version).await?;
        Ok(())
    }
}
