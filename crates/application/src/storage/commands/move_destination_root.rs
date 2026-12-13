//! `MoveDestinationRoot` (SDD §6.11.2): moves the repository of a destination to another
//! folder of the same volume or server. Where the store can rename it in place (a volume,
//! same file system) it is a single rename; otherwise every version the destination holds
//! (deleted tasks included, and the identity files of an encrypted destination) is copied to
//! the new folder first and only when all of them are there the destination points to the
//! new folder and the old files are deleted — the safe order of a transfer. Any failure
//! removes what was copied and leaves the destination as it was. A destination with a
//! deduplicated repository is refused: its `.arka/dedup` cannot be copied object by object
//! with the store ports, and moving the root would leave the versions without their chunks.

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
use crate::storage::crypto::{IDENTITY_FILE, RECOVERY_FILE};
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
        // Every version the destination holds, deleted tasks included (their rows stay).
        let files: Vec<(RepositoryPath, Sha256)> = self.copies_in(id).await?;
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
        // Without a rename, a repository can only be copied safely when it is made of plain
        // version files: the deduplicated repository (`.arka/dedup`) cannot be copied object
        // by object with the store ports, and moving the root would leave the versions
        // without their chunks. Refused before touching anything.
        if self.ctx.versions.has_dedup_versions(id).await? {
            return Err(AppError::Unavailable(format!(
                "{} guarda copias incrementales: mueve la carpeta desde el explorador del \
                 servidor o crea un destino nuevo en la carpeta nueva (no se ha tocado nada)",
                destination.name()
            )));
        }
        // The identity of an encrypted destination travels with its versions: without it the
        // copies cannot be opened from the new folder.
        let encrypted = destination.encryption().is_some();
        let mut metas: Vec<(String, Vec<u8>)> = Vec::new();
        if encrypted {
            for name in [IDENTITY_FILE, RECOVERY_FILE] {
                match old_store.read_meta(name).await? {
                    Some(bytes) => metas.push((name.to_owned(), bytes)),
                    None if name == IDENTITY_FILE => {
                        return Err(AppError::Unavailable(format!(
                            "{} cifra y no se encontró su identidad en la carpeta: no se puede \
                             mover sin dejar las copias ilegibles",
                            destination.name()
                        )));
                    }
                    None => {}
                }
            }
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
                    rollback(&*new_store, &copied).await;
                    self.ctx.stores.forget(twin.id());
                    return Err(e);
                }
            }
        }
        for (name, data) in &metas {
            if let Err(e) = new_store.write_meta(name, data.clone()).await {
                rollback(&*new_store, &copied).await;
                self.ctx.stores.forget(twin.id());
                return Err(e.into());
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

/// Removes the copies a failed move left in the new folder.
async fn rollback(store: &dyn DestinationStore, copied: &[RepositoryPath]) {
    for done in copied {
        let _ = store.delete(done).await;
    }
}

impl MoveDestinationRootHandler {
    /// Every version file the destination holds (`sealed` when its copy is), deleted tasks
    /// included: the registry keeps their rows and their files stay on disk.
    async fn copies_in(
        &self,
        id: DestinationId,
    ) -> Result<Vec<(RepositoryPath, Sha256)>, AppError> {
        let mut out = Vec::new();
        for v in self.ctx.versions.list_by_destination(id).await? {
            if let Some(copy) = v.copy(id).filter(|c| c.state().holds_file()) {
                let sha = copy.sha256().cloned().unwrap_or_else(|| v.sha256().clone());
                out.push((v.copy_file(id), sha));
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arka_domain::shared::ByteSize;
    use arka_domain::tasks::TargetRole;
    use futures::executor::block_on;

    use super::*;
    use crate::bus::CommandBus;
    use crate::ports::{PlanRepository, VersionRepository};
    use crate::storage::ports::DestinationRepository;
    use crate::storage::testing::{FakeCopyStore, StorageFakes};
    use crate::testing::{TestEnv, mysql_access};

    /// Stores for the test: the old destination and, for any other id (the transient twin),
    /// the new folder. Both read like a server (no `local_file`): the copy path of the
    /// command is exercised, not a rename.
    struct MoveStores {
        old: Arc<FakeCopyStore>,
        old_id: DestinationId,
        new: Arc<FakeCopyStore>,
    }

    #[async_trait]
    impl crate::storage::ports::DestinationStores for MoveStores {
        async fn store(
            &self,
            destination: &Destination,
        ) -> Result<Arc<dyn DestinationStore>, crate::ports::StoreError> {
            if destination.id() == self.old_id {
                Ok(self.old.clone())
            } else {
                Ok(self.new.clone())
            }
        }
        fn forget(&self, _destination: DestinationId) {}
        async fn wait_idle(&self, _destination: DestinationId) {}
    }

    #[test]
    fn moving_a_remote_folder_copies_the_versions_of_live_and_deleted_tasks() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let fakes = StorageFakes::new(&env);
        let old = Arc::new(FakeCopyStore::new(env.store.clone(), "/srv/arka").remote());
        let new = Arc::new(FakeCopyStore::new(env.store.clone(), "/srv/arka2").remote());
        let (disk, _) = fakes.seed_with(
            "Servidor",
            "AAAA-0001",
            arka_domain::storage::DestinationKind::ExternalDisk,
            old.clone(),
        );
        let mut ctx = fakes.ctx.clone();
        ctx.stores = Arc::new(MoveStores {
            old: old.clone(),
            old_id: disk.id(),
            new: new.clone(),
        });
        let bus = crate::storage::register_commands(
            CommandBus::builder_without_transactions(),
            &ctx,
            env.settings.clone(),
        )
        .build();

        // A version of a live task and one of a task that was deleted (its rows stay).
        let live = env.seed_version(&plan, env.clock.now(), 100);
        let retired = env.seed_db_plan(&server, "retired");
        let old_version = env.seed_version(&retired, env.clock.now(), 50);
        let mut deleted = env.plan(retired.id());
        deleted.delete(env.clock.now()).unwrap();
        block_on(env.plans.save(&mut deleted)).unwrap();
        for v in [&live, &old_version] {
            let mut version = env.version(v.id());
            version
                .copy_stored(
                    disk.id(),
                    TargetRole::Copy,
                    (ByteSize::new(4), v.sha256().clone()),
                    env.clock.now(),
                )
                .unwrap();
            version.pull_events();
            block_on(env.versions.save(&mut version)).unwrap();
            old.put(v.file().as_str(), b"zip!".to_vec(), v.sha256().as_str());
        }

        let done = block_on(bus.dispatch(MoveDestinationRoot {
            destination_id: disk.id().to_string(),
            root: "Arka2".to_owned(),
        }))
        .unwrap();
        assert_eq!(done.moved_files, 2);
        let moved: Vec<String> = new.zips();
        assert!(
            moved.contains(&live.file().as_str().to_owned()),
            "{moved:?}"
        );
        assert!(
            moved.contains(&old_version.file().as_str().to_owned()),
            "the version of the deleted task travels too: {moved:?}"
        );
        assert!(old.file(live.file().as_str()).is_none(), "the old files go");
        let destination = block_on(fakes.destinations.get(disk.id()))
            .unwrap()
            .unwrap();
        match destination.location() {
            DestinationLocation::Volume { root, .. } => assert_eq!(root.as_str(), "Arka2"),
            other => panic!("{other:?}"),
        }
    }
}
