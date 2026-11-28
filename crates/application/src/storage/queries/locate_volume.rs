//! `LocateVolume` (task wizard, SDD §6.3.1): is a folder of this computer on a removable
//! volume? Then the plan keeps the UUID of the volume and the path relative to its root.

use std::path::Path;

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::{VolumeDto, VolumeLocationDto};
use crate::storage::ports::VolumeKind;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct LocateVolume {
    /// An absolute folder of this computer.
    pub path: String,
}

impl Query for LocateVolume {
    type Output = VolumeLocationDto;
    const NAME: &'static str = "LocateVolume";
}

pub struct LocateVolumeHandler {
    ctx: StorageContext,
}

impl LocateVolumeHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<LocateVolume> for LocateVolumeHandler {
    async fn handle(&self, q: LocateVolume) -> Result<VolumeLocationDto, AppError> {
        let path = Path::new(&q.path);
        let Some(volume) = self.ctx.volumes.locate(path).filter(|v| !v.is_system) else {
            return Ok(VolumeLocationDto {
                volume: None,
                relative_root: String::new(),
                removable: false,
            });
        };
        let relative = path
            .strip_prefix(&volume.mount_point)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let removable = matches!(
            volume.kind,
            VolumeKind::Removable | VolumeKind::External | VolumeKind::Network
        );
        Ok(VolumeLocationDto {
            volume: Some(VolumeDto::of(&volume, None)),
            relative_root: relative.trim_matches('/').to_owned(),
            removable,
        })
    }
}
