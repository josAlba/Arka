//! `DeleteVersion`: deletes the file (and its sidecar) and marks the version
//! `Deleted{Manual}`. The registry row stays as history.

use std::sync::Arc;

use arka_domain::catalog::DeletionReason;
use arka_domain::shared::VersionId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, DestinationStore, StoreError, VersionRepository};
use crate::support::{load_version, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DeleteVersion {
    pub version_id: String,
}

impl Command for DeleteVersion {
    type Output = ();
    const NAME: &'static str = "DeleteVersion";
    /// File I/O: not inside a database transaction.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<VersionId>(&self.version_id).map(drop)
    }
}

pub struct DeleteVersionHandler {
    versions: Arc<dyn VersionRepository>,
    destination: Arc<dyn DestinationStore>,
    clock: Arc<dyn Clock>,
    /// With destinations: every copy is deleted where it is (SDD §6.5).
    storage: Option<crate::storage::StorageContext>,
}

impl DeleteVersionHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            versions: ctx.versions.clone(),
            destination: ctx.destination.clone(),
            clock: ctx.clock.clone(),
            storage: None,
        }
    }

    /// Deletes the copy of every destination (a disconnected one keeps its file until the
    /// synchronizer finds it deleted when it comes back).
    #[must_use]
    pub fn with_storage(mut self, storage: crate::storage::StorageContext) -> Self {
        self.storage = Some(storage);
        self
    }
}

#[async_trait]
impl CommandHandler<DeleteVersion> for DeleteVersionHandler {
    async fn handle(&self, cmd: DeleteVersion) -> Result<(), AppError> {
        let id = parse_id(&cmd.version_id)?;
        load_version(&*self.versions, id).await?;
        // The domain decides first (pinned / already deleted) and the registry records it,
        // re-reading on a concurrent change; then the files go (SDD §6.5). A file that
        // cannot be deleted stays for the synchronizer, which purges deleted copies.
        let now = self.clock.now();
        let mut holding = Vec::new();
        let Some((version, ())) =
            crate::catalog_update::update_version(&*self.versions, id, |version| {
                holding = version
                    .copies()
                    .iter()
                    .filter(|c| c.state().holds_file())
                    .map(arka_domain::catalog::VersionCopy::destination)
                    .collect();
                version.delete(DeletionReason::Manual, now)?;
                Ok(Some(()))
            })
            .await?
        else {
            return Ok(());
        };
        let Some(storage) = &self.storage else {
            match self.destination.delete(version.file()).await {
                Ok(()) | Err(StoreError::NotFound(_)) => {}
                Err(e) => {
                    tracing::warn!(version_id = %id, error = %e, "deleted version: file not deleted");
                }
            }
            return Ok(());
        };
        for dest in holding {
            let Some(destination) = storage.destinations.get(dest).await? else {
                continue;
            };
            let Ok(store) = storage.stores.store(&destination).await else {
                continue;
            };
            if !store.status().await.is_ok_and(|s| s.mounted) {
                tracing::info!(destination = %dest, "copy deleted while its destination is away");
                continue;
            }
            let file = version.copy_file(dest);
            match crate::storage::support::delete_copy_file(storage, dest, &*store, &version, &file)
                .await
            {
                // The chunks only it used are freed by the compaction (SDD §7.5).
                Ok(true) => storage.compaction.compact(
                    dest,
                    crate::storage::ports::CompactionReason::AfterRetention,
                ),
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(version_id = %id, destination = %dest, error = %e, "deleted version: file not deleted, the synchronizer purges it");
                    storage.sync.deliver_now(Some(dest));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::catalog::VersionStatus;
    use futures::executor::block_on;

    use super::*;
    use crate::commands::PinVersion;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn deletes_file_and_marks_version() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let v = env.seed_version(&plan, env.clock.now(), 100);
        assert!(env.store.has_file(v.file().as_str()));
        block_on(env.commands().dispatch(DeleteVersion {
            version_id: v.id().to_string(),
        }))
        .unwrap();
        assert!(!env.store.has_file(v.file().as_str()));
        assert!(matches!(
            env.version(v.id()).status(),
            VersionStatus::Deleted {
                reason: DeletionReason::Manual,
                ..
            }
        ));
    }

    #[test]
    fn pinned_version_is_kept() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let v = env.seed_version(&plan, env.clock.now(), 100);
        block_on(env.commands().dispatch(PinVersion {
            version_id: v.id().to_string(),
        }))
        .unwrap();
        let err = block_on(env.commands().dispatch(DeleteVersion {
            version_id: v.id().to_string(),
        }))
        .unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.versionPinned");
        assert!(env.store.has_file(v.file().as_str()));
    }
}
