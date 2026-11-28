//! `DetectRecoverySources` (SDD §16.2, "Recuperar desde mis copias"): where copies of Arka
//! are — the mounted volumes that hold a repository (found on their root and two levels
//! below) and the destinations already known (*Este Mac*, servers added in the destination
//! wizard).

use arka_domain::storage::{DestinationKind, DestinationLocation};
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::{RecoverySourceDto, VolumeKindDto};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DetectRecoverySources;

impl Query for DetectRecoverySources {
    type Output = Vec<RecoverySourceDto>;
    const NAME: &'static str = "DetectRecoverySources";
}

pub struct DetectRecoverySourcesHandler {
    ctx: StorageContext,
    finder: std::sync::Arc<dyn crate::storage::ports::RepositoryFinder>,
}

impl DetectRecoverySourcesHandler {
    #[must_use]
    pub fn new(
        ctx: &StorageContext,
        finder: std::sync::Arc<dyn crate::storage::ports::RepositoryFinder>,
    ) -> Self {
        Self {
            ctx: ctx.clone(),
            finder,
        }
    }
}

#[async_trait]
impl QueryHandler<DetectRecoverySources> for DetectRecoverySourcesHandler {
    async fn handle(&self, _: DetectRecoverySources) -> Result<Vec<RecoverySourceDto>, AppError> {
        let known = self.ctx.destinations.list().await?;
        let mut out = Vec::new();
        for volume in self.ctx.volumes.mounted() {
            for found in self.finder.find(&volume.mount_point).await {
                let registered = known.iter().find(|d| {
                    matches!(d.location(), DestinationLocation::Volume { volume: v, root, .. }
                        if *v == volume.uuid && root.as_str() == found.root)
                });
                if registered.is_some_and(|d| d.is_default()) {
                    continue;
                }
                let path = if found.root.is_empty() {
                    volume.mount_point.display().to_string()
                } else {
                    volume.mount_point.join(&found.root).display().to_string()
                };
                out.push(RecoverySourceDto {
                    key: format!("volume:{}:{}", volume.uuid.as_str(), found.root),
                    destination_id: registered.map(|d| d.id().to_string()),
                    volume_uuid: Some(volume.uuid.as_str().to_owned()),
                    root: Some(found.root.clone()),
                    name: registered
                        .map_or_else(|| volume.name.clone(), |d| d.name().as_str().to_owned()),
                    path,
                    kind: registered.map_or_else(
                        || VolumeKindDto::from(volume.kind).suggested(),
                        |d| d.kind().into(),
                    ),
                    encrypted: found.encrypted,
                    has_config: found.has_config,
                    connected: true,
                });
            }
        }
        // The destinations already known (Este Mac, servers): their snapshot is read when
        // chosen.
        for d in known.iter().filter(|d| d.is_enabled()) {
            if out
                .iter()
                .any(|s| s.destination_id.as_deref() == Some(&d.id().to_string()))
            {
                continue;
            }
            if matches!(d.location(), DestinationLocation::Volume { .. })
                && d.kind() != DestinationKind::ThisMac
            {
                continue; // A volume that is not mounted (or holds no repository).
            }
            let connected = match self.ctx.stores.store(d).await {
                Ok(store) => store.status().await.is_ok_and(|s| s.mounted),
                Err(_) => false,
            };
            out.push(RecoverySourceDto {
                key: format!("destination:{}", d.id()),
                destination_id: Some(d.id().to_string()),
                volume_uuid: None,
                root: None,
                name: d.name().as_str().to_owned(),
                path: crate::storage::dto::DestinationLocationDto::of(d.location()).describe(),
                kind: d.kind().into(),
                encrypted: d.encryption().is_some(),
                has_config: false,
                connected,
            });
        }
        Ok(out)
    }
}
