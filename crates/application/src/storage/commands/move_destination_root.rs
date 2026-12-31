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
use arka_domain::catalog::{CopyState, RepositoryPath};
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
use crate::storage::support::{ensure_transfer_free, load_destination, same_location};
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
            return Err(AppError::Unavailable(format!(
                "la carpeta de {} se cambia en Ajustes",
                crate::format::THIS_COMPUTER
            )));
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
        // A transient twin with its own id: the cache of stores keeps the old one meanwhile.
        let twin = Destination::add(
            DestinationId::new(),
            destination.name().clone(),
            destination.kind(),
            location.clone(),
            self.ctx.clock.now(),
        )?;
        if let Some(other) = self
            .ctx
            .destinations
            .list()
            .await?
            .iter()
            .find(|d| d.id() != id && !d.is_removed() && same_location(d, &twin))
        {
            return Err(AppError::Unavailable(format!(
                "{} ya usa esa carpeta: elige otra",
                other.name()
            )));
        }
        ensure_transfer_free(&self.ctx, &[id], None).await?;
        self.ctx.stores.wait_idle(id).await;
        // Every version the destination holds, deleted tasks included (their rows stay).
        let files = self.copies_in(id).await?;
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
        // Also once its encryption was turned off: the copies made before are still sealed.
        let sealed = destination.encryption().is_some() || files.iter().any(|f| f.sealed);
        let mut metas: Vec<(String, Vec<u8>)> = Vec::new();
        for name in [IDENTITY_FILE, RECOVERY_FILE] {
            match old_store.read_meta(name).await? {
                Some(bytes) => metas.push((name.to_owned(), bytes)),
                None if name == IDENTITY_FILE && sealed => {
                    return Err(AppError::Unavailable(format!(
                        "{} tiene copias cifradas y no se encontró su identidad en la carpeta: \
                         no se puede mover sin dejarlas ilegibles",
                        destination.name()
                    )));
                }
                None => {}
            }
        }
        let new_store = self.ctx.stores.store(&twin).await?;
        // The keys of another repository there open its copies: they are never replaced.
        for name in [IDENTITY_FILE, RECOVERY_FILE] {
            if new_store.read_meta(name).await?.is_some() {
                self.ctx.stores.forget(twin.id());
                return Err(AppError::Unavailable(
                    "esa carpeta ya tiene un repositorio cifrado de Arka: elige otra (no se ha \
                     tocado nada)"
                        .into(),
                ));
            }
        }
        for HeldFile { path, .. } in &files {
            if new_store.exists(path).await.unwrap_or(false) {
                self.ctx.stores.forget(twin.id());
                return Err(DomainError::NameAlreadyInUse(path.to_string()).into());
            }
        }
        let mut copied: Vec<RepositoryPath> = Vec::new();
        let mut bytes = 0u64;
        for file in &files {
            let path = &file.path;
            match self.copy(&*old_store, &*new_store, file).await {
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
        if let Err(e) = self.ctx.destinations.save(&mut destination).await {
            // The registry still names the old folder, which has everything.
            rollback(&*new_store, &copied).await;
            self.ctx.stores.forget(twin.id());
            return Err(e.into());
        }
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

/// A file of the destination that moves with the folder.
struct HeldFile {
    path: RepositoryPath,
    /// Of the file as it is stored.
    sha256: Sha256,
    /// Available: its content has to match. A corrupt copy travels as it is.
    sound: bool,
    sealed: bool,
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
    async fn copies_in(&self, id: DestinationId) -> Result<Vec<HeldFile>, AppError> {
        let mut out = Vec::new();
        for v in self.ctx.versions.list_by_destination(id).await? {
            // A missing copy has no file to move.
            if let Some(copy) = v
                .copy(id)
                .filter(|c| c.state().holds_file() && !matches!(c.state(), CopyState::Missing))
            {
                out.push(HeldFile {
                    path: v.copy_file(id),
                    sha256: copy.sha256().cloned().unwrap_or_else(|| v.sha256().clone()),
                    sound: copy.state().is_available(),
                    sealed: copy.is_sealed(),
                });
            }
        }
        Ok(out)
    }

    async fn copy(
        &self,
        from: &dyn DestinationStore,
        to: &dyn DestinationStore,
        file: &HeldFile,
    ) -> Result<u64, AppError> {
        let (path, sha) = (&file.path, &file.sha256);
        let ctx = TransferContext::detached(CancellationToken::new());
        if let Some(local) = from.local_file(path) {
            self.check(file, &local).await?;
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
                .map_err(|e| AppError::from(crate::ports::StoreError::Io(e.to_string())))?;
            writer
                .close()
                .await
                .map_err(|e| AppError::from(crate::ports::StoreError::Io(e.to_string())))?;
            let staged = self.ctx.staging.path(run, path.file_name()).await?;
            self.check(file, &staged).await?;
            Ok::<_, AppError>(to.store(&staged, path, sha, Delivery::Move, &ctx).await?)
        }
        .await;
        let _ = self.ctx.staging.cleanup(run).await;
        Ok(result?.size.bytes())
    }

    /// What was read of a sound copy is that copy: the original is deleted afterwards.
    async fn check(&self, file: &HeldFile, read: &std::path::Path) -> Result<(), AppError> {
        if file.sound && self.ctx.staging.sha256(read).await? != file.sha256 {
            return Err(AppError::Unavailable(format!(
                "{} no coincide con su huella: verifica las copias antes de mover la carpeta \
                 (no se ha tocado nada)",
                file.path
            )));
        }
        Ok(())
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
                    (ByteSize::new(4), crate::testing::fake_sha256(b"zip!")),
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

    /// A destination with one sealed copy and its keys, encryption turned off since.
    fn sealed_folder() -> (
        TestEnv,
        CommandBus,
        DestinationId,
        Arc<FakeCopyStore>,
        Arc<FakeCopyStore>,
        RepositoryPath,
    ) {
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
        let mut version = env.version(env.seed_version(&plan, env.clock.now(), 100).id());
        let sha = crate::testing::fake_sha256(b"sealed");
        version
            .copy_stored(
                disk.id(),
                TargetRole::Copy,
                (ByteSize::new(6), sha.clone()),
                env.clock.now(),
            )
            .unwrap();
        version
            .seal_copy(
                disk.id(),
                Some(arka_domain::storage::KeyId::new("ab12cd34ef56ab78").unwrap()),
            )
            .unwrap();
        version.pull_events();
        block_on(env.versions.save(&mut version)).unwrap();
        let file = version.copy_file(disk.id());
        old.put(file.as_str(), b"sealed".to_vec(), sha.as_str());
        block_on(old.write_meta(IDENTITY_FILE, b"identity".to_vec())).unwrap();
        (env, bus, disk.id(), old, new, file)
    }

    #[test]
    fn the_identity_travels_with_the_sealed_copies_even_with_the_encryption_off() {
        let (_env, bus, id, old, new, file) = sealed_folder();
        block_on(bus.dispatch(MoveDestinationRoot {
            destination_id: id.to_string(),
            root: "Arka2".to_owned(),
        }))
        .unwrap();
        assert!(new.file(file.as_str()).is_some());
        assert_eq!(
            block_on(new.read_meta(IDENTITY_FILE)).unwrap().as_deref(),
            Some(&b"identity"[..])
        );
        assert!(old.file(file.as_str()).is_none());
    }

    #[test]
    fn the_keys_of_another_repository_are_never_replaced() {
        let (_env, bus, id, old, new, file) = sealed_folder();
        block_on(new.write_meta(IDENTITY_FILE, b"another".to_vec())).unwrap();
        assert!(
            block_on(bus.dispatch(MoveDestinationRoot {
                destination_id: id.to_string(),
                root: "Arka2".to_owned(),
            }))
            .is_err()
        );
        assert_eq!(
            block_on(new.read_meta(IDENTITY_FILE)).unwrap().as_deref(),
            Some(&b"another"[..])
        );
        assert!(old.file(file.as_str()).is_some(), "nothing was touched");
        assert!(new.file(file.as_str()).is_none());
    }
}
