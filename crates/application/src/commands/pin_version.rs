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
        let id = parse_id(&cmd.version_id)?;
        load_version(&*self.versions, id).await?;
        let now = self.clock.now();
        // Re-read and retried if the retention or a delivery changed it meanwhile.
        crate::catalog_update::update_version(&*self.versions, id, |version| {
            version.pin(now)?;
            Ok(Some(()))
        })
        .await?;
        Ok(())
    }
}
