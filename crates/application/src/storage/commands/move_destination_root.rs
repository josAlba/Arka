//! `MoveDestinationRoot` (SDD §6.11.2): moves the repository of a destination to another
//! folder of the same volume or server. Where the store can rename it in place (a volume,
//! same file system) it is a single rename; otherwise every version is copied to the new
//! folder first (atomically, like any delivery) and only when all of them are there the
//! destination points to the new folder and the old files are deleted — the safe order of a
//! transfer. Any failure removes what was copied and leaves the destination as it was.

use arka_domain::DomainError;
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{DestinationId, RunId, Sha256};
use arka_domain::storage::{Destination, DestinationLocation, RelativePath};
use arka_domain::tasks::RemotePath;
use async_trait::async_trait;
use futures::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::ports::{Delivery, DestinationStore, TransferContext};
use crate::storage::StorageContext;
use crate::storage::dto::MoveRootReportDto;
use crate::storage::support::{ensure_transfer_free, load_destination};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct MoveDestinationRoot {
    pub destination_id: String,
    /// Relative to the volume root, or absolute on the server.
    pub root: String,
}

impl Command for MoveDestinationRoot {
    type Output = MoveRootReportDto;
    const NAME: &'static str = "MoveDestinationRoot";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id).map(drop)
    }
}

pub struct MoveDestinationRootHandler {
    ctx: StorageContext,
}

impl MoveDestinationRootHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

fn relocated(location: &DestinationLocation, root: &str) -> Result<DestinationLocation, AppError> {
    Ok(match location {
        DestinationLocation::ThisMac => {
            return Err(AppError::Unavailable(
                "la carpeta de Este Mac se cambia en Ajustes".into(),
            ));
        }
        DestinationLocation::Volume { volume, share, .. } => DestinationLocation::Volume {
            volume: volume.clone(),
            root: RelativePath::new(root)?,
            share: share.clone(),
        },
        DestinationLocation::Remote { host, access, .. } => DestinationLocation::Remote {
            host: host.clone(),
            access: access.clone(),
            root: RemotePath::new(root)?,
        },
        // The prefix inside the same bucket, or the folder inside the same collection.
        DestinationLocation::S3 {
            provider,
            endpoint,
            region,
            bucket,
            path_style,
            access_key,
            secret,
            ..
        } => DestinationLocation::S3 {
            provider: *provider,
            endpoint: endpoint.clone(),
            region: region.clone(),
            bucket: bucket.clone(),
            prefix: RelativePath::new(root)?,
            path_style: *path_style,
            access_key: access_key.clone(),
            secret: secret.clone(),
        },
        DestinationLocation::WebDav {
            url, user, secret, ..
        } => DestinationLocation::WebDav {
            url: url.clone(),
            root: RelativePath::new(root)?,
            user: user.clone(),
            secret: secret.clone(),
        },
    })
}

#[async_trait]
impl CommandHandler<MoveDestinationRoot> for MoveDestinationRootHandler {
    async fn handle(&self, cmd: MoveDestinationRoot) -> Result<MoveRootReportDto, AppError> {
        let id: DestinationId = parse_id(&cmd.destination_id)?;
        let mut destination = load_destination(&*self.ctx.destinations, id).await?;
        let location = relocated(destination.location(), &cmd.root)?;
        if location == *destination.location() {
            return Ok(MoveRootReportDto {
                moved_files: 0,
                moved_bytes: 0,
            });
        }
        let old_store = self.ctx.stores.store(&destination).await?;
        if !old_store.status().await?.mounted {
            return Err(AppError::Unavailable(format!(
                "{} no está conectado",
                destination.name()
            )));
        }
        ensure_transfer_free(&self.ctx, &[id], None).await?;
        self.ctx.stores.wait_idle(id).await;
        let files = self.files_in(id).await?;
        // The fast way: one rename of the whole repository.
        if old_store.rename_root(&cmd.root).await? {
            destination.update(
                destination.name().clone(),
                destination.kind(),
                location,
                self.ctx.clock.now(),
            )?;
            self.ctx.destinations.save(&mut destination).await?;
            self.ctx.stores.forget(id);
            let bytes = self.ctx.reader.get(id).await?.map_or(0, |r| r.used_bytes);
            tracing::info!(destination = %id, root = %cmd.root, "destination root renamed in place");
            return Ok(MoveRootReportDto {
                moved_files: u32::try_from(files.len()).unwrap_or(u32::MAX),
                moved_bytes: bytes,
            });
        }
        // A transient twin with its own id: the cache of stores keeps the old one meanwhile.
        let twin = Destination::add(
            DestinationId::new(),
            destination.name().clone(),
            destination.kind(),
            location.clone(),
            self.ctx.clock.now(),
        )?;
        let new_store = self.ctx.stores.store(&twin).await?;
        for (path, _) in &files {
            if new_store.exists(path).await.unwrap_or(false) {
                self.ctx.stores.forget(twin.id());
                return Err(DomainError::NameAlreadyInUse(path.to_string()).into());
            }
        }
        let mut copied: Vec<RepositoryPath> = Vec::new();
        let mut bytes = 0u64;
        for (path, sha) in &files {
            match self.copy(&*old_store, &*new_store, path, sha).await {
                Ok(size) => {
                    copied.push(path.clone());
                    bytes += size;
                }
                Err(e) => {
                    for done in &copied {
                        let _ = new_store.delete(done).await;
                    }
                    self.ctx.stores.forget(twin.id());
                    return Err(e);
                }
            }
        }
        destination.update(
            destination.name().clone(),
            destination.kind(),
            location,
            self.ctx.clock.now(),
        )?;
        self.ctx.destinations.save(&mut destination).await?;
        self.ctx.stores.forget(id);
        self.ctx.stores.forget(twin.id());
        for path in &copied {
            if let Err(e) = old_store.delete(path).await {
                tracing::warn!(%path, error = %e, "old copy not removed after moving the root");
            }
        }
        Ok(MoveRootReportDto {
            moved_files: u32::try_from(copied.len()).unwrap_or(u32::MAX),
            moved_bytes: bytes,
        })
    }
}

impl MoveDestinationRootHandler {
    /// The files that live in the destination (copies holding a file).
    async fn files_in(&self, id: DestinationId) -> Result<Vec<(RepositoryPath, Sha256)>, AppError> {
        let mut out = Vec::new();
        for plan in self.ctx.plans.list().await? {
            if !plan.targets().contains(id) {
                continue;
            }
            for v in self.ctx.versions.list_by_plan(plan.id()).await? {
                if let Some(copy) = v.copy(id).filter(|c| c.state().holds_file()) {
                    let sha = copy.sha256().cloned().unwrap_or_else(|| v.sha256().clone());
                    out.push((v.file().clone(), sha));
                }
            }
        }
        Ok(out)
    }

    async fn copy(
        &self,
        from: &dyn DestinationStore,
        to: &dyn DestinationStore,
        path: &RepositoryPath,
        sha: &Sha256,
    ) -> Result<u64, AppError> {
        let ctx = TransferContext::detached(CancellationToken::new());
        if let Some(local) = from.local_file(path) {
            return Ok(to
                .store(&local, path, sha, Delivery::Copy, &ctx)
                .await?
                .size
                .bytes());
        }
        let run = RunId::new();
        let result = async {
            let mut reader = from.open(path).await?;
            let mut writer = self.ctx.staging.writer(run, path.file_name()).await?;
            futures::io::copy(&mut reader, &mut writer)
                .await
                .map_err(|e| crate::ports::StoreError::Io(e.to_string()))?;
            writer
                .close()
                .await
                .map_err(|e| crate::ports::StoreError::Io(e.to_string()))?;
            let staged = self.ctx.staging.path(run, path.file_name()).await?;
            to.store(&staged, path, sha, Delivery::Move, &ctx).await
        }
        .await;
        let _ = self.ctx.staging.cleanup(run).await;
        Ok(result?.size.bytes())
    }
}
