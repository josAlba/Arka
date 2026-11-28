//! `DetectVolumes` (wizard, ghost node): the volumes mounted now, live from the
//! `VolumeWatcher`, with the destination that uses each one.

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::VolumeDto;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DetectVolumes {}

impl Query for DetectVolumes {
    type Output = Vec<VolumeDto>;
    const NAME: &'static str = "DetectVolumes";
}

pub struct DetectVolumesHandler {
    ctx: StorageContext,
}

impl DetectVolumesHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<DetectVolumes> for DetectVolumesHandler {
    async fn handle(&self, _q: DetectVolumes) -> Result<Vec<VolumeDto>, AppError> {
        let destinations = self.ctx.destinations.list().await?;
        let mut out: Vec<VolumeDto> = self
            .ctx
            .volumes
            .mounted()
            .iter()
            .map(|v| {
                let used = destinations
                    .iter()
                    .find(|d| d.location().volume() == Some(&v.uuid))
                    .map(|d| d.id().to_string());
                VolumeDto::of(v, used)
            })
            .collect();
        out.sort_by(|a, b| a.is_system.cmp(&b.is_system).then(a.name.cmp(&b.name)));
        Ok(out)
    }
}
