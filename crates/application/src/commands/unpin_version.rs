//! `UnpinVersion`: the version is subject to retention again.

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
pub struct UnpinVersion {
    pub version_id: String,
}

impl Command for UnpinVersion {
    type Output = ();
    const NAME: &'static str = "UnpinVersion";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<VersionId>(&self.version_id).map(drop)
    }
}

pub struct UnpinVersionHandler {
    versions: Arc<dyn VersionRepository>,
    clock: Arc<dyn Clock>,
}

impl UnpinVersionHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            versions: ctx.versions.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<UnpinVersion> for UnpinVersionHandler {
    async fn handle(&self, cmd: UnpinVersion) -> Result<(), AppError> {
        let id = parse_id(&cmd.version_id)?;
        load_version(&*self.versions, id).await?;
        let now = self.clock.now();
        // Re-read and retried if the retention or a delivery changed it meanwhile.
        crate::catalog_update::update_version(&*self.versions, id, |version| {
            version.unpin(now)?;
            Ok(Some(()))
        })
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::commands::PinVersion;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn pin_and_unpin() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let v = env.seed_version(&plan, env.clock.now(), 100);
        let id = v.id().to_string();
        block_on(env.commands().dispatch(PinVersion {
            version_id: id.clone(),
        }))
        .unwrap();
        assert!(env.version(v.id()).is_pinned());
        block_on(env.commands().dispatch(UnpinVersion { version_id: id })).unwrap();
        assert!(!env.version(v.id()).is_pinned());
        assert_eq!(env.events_named("VersionPinned"), 1);
        assert_eq!(env.events_named("VersionUnpinned"), 1);
        let err = block_on(env.commands().dispatch(PinVersion {
            version_id: VersionId::new().to_string(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "not_found");
    }
}
