//! Transfers between destinations (SDD §6.11.2) and the maximum space (SDD §6.11.3) over the
//! real adapters: a transfer from one volume to another with a disconnection half-way and
//! "Reanudar", the SHA-256 read back from the disk, the transfer and the quota round-tripping
//! through SQLite and its outbox.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use arka_time::{SignedDuration, Timestamp};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use arka_application::ports::{
    Delivery, DestinationStore, PlanRepository, RepositoryStatus, StoreError, StoredFile,
    TransferContext, VersionRepository,
};
use arka_application::storage::commands::{ResumeDestinationTransfer, TransferDestination};
use arka_application::storage::dto::TransferModeDto;
use arka_application::storage::ports::{
    DestinationRepository, DestinationStores, TransferRepository, VolumeKind,
};
use arka_application::storage::testing::StorageFakes;
use arka_application::storage::{DestinationTransferService, NoProgress, NoTransferProgress};
use arka_application::testing::{FixedClock, TestEnv, mysql_access};
use arka_domain::catalog::{BackupVersion, ContentsSummary, NewVersion, RepositoryPath};
use arka_domain::services::NextFireCalculator;
use arka_domain::shared::{ByteSize, DestinationId, RunId, Sha256, TransferId, VersionId};
use arka_domain::storage::{
    Destination, DestinationKind, DestinationLocation, DestinationName, DestinationQuota,
    DestinationTransfer, QuotaPolicy, RelativePath, TransferMode, TransferScope, TransferState,
    VolumeUuid,
};
use arka_domain::tasks::{PlanTarget, PlanTargets, RepoSubdir};
use arka_infrastructure::destinations::{MountedVolumeStore, StaticVolumeWatcher};
use arka_infrastructure::persistence::{Database, Persistence};
use arka_infrastructure::repository::{LocalStaging, LocalStorage, StoreConfig};
use async_trait::async_trait;
use futures::io::AsyncRead;
use tokio_util::sync::CancellationToken;

fn sha256(bytes: &[u8]) -> Sha256 {
    let digest = <sha2::Sha256 as sha2::Digest>::digest(bytes);
    Sha256::new(
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
    )
    .unwrap()
}

/// A volume store that unplugs its volume before the `n`-th store (a disconnection half-way).
struct Unplugging {
    inner: MountedVolumeStore,
    watcher: Arc<StaticVolumeWatcher>,
    uuid: VolumeUuid,
    calls: AtomicUsize,
    unplug_at: Mutex<Option<usize>>,
}

#[async_trait]
impl DestinationStore for Unplugging {
    async fn status(&self) -> Result<RepositoryStatus, StoreError> {
        self.inner.status().await
    }
    async fn free_space(&self) -> Result<ByteSize, StoreError> {
        self.inner.free_space().await
    }
    async fn store(
        &self,
        file: &Path,
        target: &RepositoryPath,
        sha256: &Sha256,
        delivery: Delivery,
        ctx: &TransferContext,
    ) -> Result<StoredFile, StoreError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if *self.unplug_at.lock().unwrap() == Some(n) {
            self.watcher.unmount(&self.uuid);
        }
        self.inner.store(file, target, sha256, delivery, ctx).await
    }
    async fn delete(&self, path: &RepositoryPath) -> Result<(), StoreError> {
        self.inner.delete(path).await
    }
    async fn exists(&self, path: &RepositoryPath) -> Result<bool, StoreError> {
        self.inner.exists(path).await
    }
    async fn remove_orphans(&self, subdir: &RepoSubdir) -> Result<u32, StoreError> {
        self.inner.remove_orphans(subdir).await
    }
    async fn open(
        &self,
        path: &RepositoryPath,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        self.inner.open(path).await
    }
    fn local_file(&self, path: &RepositoryPath) -> Option<std::path::PathBuf> {
        self.inner.local_file(path)
    }
    async fn checksum(&self, path: &RepositoryPath) -> Result<Option<Sha256>, StoreError> {
        self.inner.checksum(path).await
    }
}

/// The stores of the two volumes.
struct Stores(HashMap<DestinationId, Arc<dyn DestinationStore>>);

#[async_trait]
impl DestinationStores for Stores {
    async fn store(&self, d: &Destination) -> Result<Arc<dyn DestinationStore>, StoreError> {
        self.0
            .get(&d.id())
            .cloned()
            .ok_or_else(|| StoreError::Unavailable(d.name().to_string()))
    }
    fn forget(&self, _destination: DestinationId) {}
    async fn wait_idle(&self, _destination: DestinationId) {}
}

fn volume_destination(name: &str, uuid: &str) -> Destination {
    let mut d = Destination::add(
        DestinationId::new(),
        DestinationName::new(name).unwrap(),
        DestinationKind::ExternalDisk,
        DestinationLocation::Volume {
            volume: VolumeUuid::new(uuid).unwrap(),
            root: RelativePath::new("Arka").unwrap(),
            share: None,
        },
        Timestamp::now(),
    )
    .unwrap();
    d.mark_connected(Timestamp::now()).unwrap();
    d.pull_events();
    d
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_to_volume_move_survives_a_disconnection_and_resumes() {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let plan = env.seed_db_plan(&server, "shop");
    let mut fakes = StorageFakes::new(&env);

    // Two disks on temporary folders.
    let (old_mount, new_mount) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let watcher = Arc::new(StaticVolumeWatcher::new());
    for (uuid, mount) in [("OLD-1", old_mount.path()), ("NEW-2", new_mount.path())] {
        watcher
            .mount(StaticVolumeWatcher::volume(uuid, uuid, mount, VolumeKind::External).unwrap());
    }
    let old = volume_destination("Disco viejo", "OLD-1");
    let new = volume_destination("Disco nuevo", "NEW-2");
    fakes.destinations.insert(old.clone());
    fakes.destinations.insert(new.clone());
    let old_store = Arc::new(MountedVolumeStore::new(
        VolumeUuid::new("OLD-1").unwrap(),
        RelativePath::new("Arka").unwrap(),
        watcher.clone(),
    ));
    let new_store = Arc::new(Unplugging {
        inner: MountedVolumeStore::new(
            VolumeUuid::new("NEW-2").unwrap(),
            RelativePath::new("Arka").unwrap(),
            watcher.clone(),
        ),
        watcher: watcher.clone(),
        uuid: VolumeUuid::new("NEW-2").unwrap(),
        calls: AtomicUsize::new(0),
        unplug_at: Mutex::new(Some(1)),
    });
    fakes.ctx.stores = Arc::new(Stores(HashMap::from([
        (old.id(), old_store.clone() as Arc<dyn DestinationStore>),
        (new.id(), new_store.clone() as Arc<dyn DestinationStore>),
    ])));

    // Real files: a real staging area checks them.
    let staging = tempfile::tempdir().unwrap();
    fakes.ctx.staging = Arc::new(LocalStaging::new(Arc::new(LocalStorage::new(
        StoreConfig::new(staging.path().join("repo")).with_staging(staging.path().join("staging")),
    ))));

    // The plan keeps three versions on the old disk (real files).
    let mut stored = env.plan(plan.id());
    stored
        .change_targets(
            PlanTargets::new(vec![PlanTarget::primary(old.id())]).unwrap(),
            Timestamp::now(),
        )
        .unwrap();
    env.plans.save(&mut stored).await.unwrap();
    let staging = tempfile::tempdir().unwrap();
    let mut files = Vec::new();
    for i in 0..3u8 {
        let bytes = vec![i; 4096 + usize::from(i)];
        let sha = sha256(&bytes);
        let file = RepositoryPath::new(format!("web-01/db-shop/2026-11-2{i}_031500.zip")).unwrap();
        let staged = staging.path().join(format!("{i}.zip"));
        std::fs::write(&staged, &bytes).unwrap();
        old_store
            .store(
                &staged,
                &file,
                &sha,
                Delivery::Move,
                &TransferContext::detached(CancellationToken::new()),
            )
            .await
            .unwrap();
        let size = ByteSize::new(u64::try_from(bytes.len()).unwrap());
        let mut v = BackupVersion::record_delivered(
            NewVersion {
                id: VersionId::new(),
                plan: plan.id(),
                server: server.id(),
                run: RunId::new(),
                kind: plan.source().kind(),
                created_at: Timestamp::now() - SignedDuration::from_hours(24 * (3 - i64::from(i))),
                file: file.clone(),
                original_size: size,
                stored_size: size,
                sha256: sha.clone(),
                contents: ContentsSummary::Files {
                    files: 1,
                    directories: 0,
                    breakdown: vec![],
                },
                warnings: 0,
                dedup: None,
            },
            old.id(),
            (size, sha),
            Timestamp::now(),
        );
        v.pull_events();
        env.versions.save(&mut v).await.unwrap();
        files.push(file);
    }

    let commands = fakes.commands(&env);
    let id: TransferId = commands
        .dispatch(TransferDestination {
            from_id: old.id().to_string(),
            to_id: new.id().to_string(),
            mode: TransferModeDto::Move,
            plan_ids: None,
            retarget_plans: true,
            remove_source: false,
            allow_decrypt: false,
        })
        .await
        .unwrap()
        .parse()
        .unwrap();
    let service = DestinationTransferService::new(
        fakes.ctx.clone(),
        Arc::new(NoTransferProgress),
        Arc::new(NoProgress),
    );
    let (never, closing) = (CancellationToken::new(), CancellationToken::new());
    let run = || service.run(id, &never, &closing);

    // The new disk goes away before the second version: paused, nothing released.
    let dto = run().await.unwrap();
    let state = fakes
        .transfers
        .get(id)
        .await
        .unwrap()
        .unwrap()
        .state()
        .clone();
    assert!(
        matches!(
            state,
            TransferState::Failed {
                resumable: true,
                ..
            }
        ),
        "{state:?}"
    );
    assert_eq!(dto.copied, 1);
    for f in &files {
        assert!(
            old_mount.path().join("Arka").join(f.as_str()).is_file(),
            "{f} left the source"
        );
    }
    assert_eq!(
        env.plan(plan.id()).targets().primary().destination(),
        old.id()
    );

    // Plugged in again: "Reanudar" continues and skips what is verified there.
    watcher.mount(
        StaticVolumeWatcher::volume("NEW-2", "NEW-2", new_mount.path(), VolumeKind::External)
            .unwrap(),
    );
    *new_store.unplug_at.lock().unwrap() = None;
    commands
        .dispatch(ResumeDestinationTransfer {
            transfer_id: id.to_string(),
        })
        .await
        .unwrap();
    let dto = run().await.unwrap();
    assert_eq!(
        fakes.transfers.get(id).await.unwrap().unwrap().state(),
        &TransferState::Succeeded
    );
    assert_eq!((dto.copied, dto.already_present, dto.released), (2, 1, 3));
    for f in &files {
        let moved = new_mount.path().join("Arka").join(f.as_str());
        assert!(moved.is_file(), "{f} missing in the new disk");
        assert!(Path::new(&format!("{}.sha256", moved.display())).is_file());
        assert!(
            !old_mount.path().join("Arka").join(f.as_str()).exists(),
            "{f} still in the source"
        );
    }
    let plan = env.plan(plan.id());
    assert_eq!(plan.targets().primary().destination(), new.id());
    for v in env.versions.all() {
        assert!(v.copy(new.id()).unwrap().state().is_available());
        assert!(v.copy(new.id()).unwrap().is_primary());
    }
    // The leftovers of the interrupted copy never stay with a final name.
    let names: Vec<_> = walk(new_mount.path());
    assert!(
        names
            .iter()
            .all(|n| !n.contains(".partial") && !n.contains(".arka-copy")),
        "{names:?}"
    );
}

fn walk(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path.display().to_string());
        }
    }
    out
}

#[tokio::test]
async fn the_volume_store_reads_the_sha256_back_and_renames_its_root() {
    let mount = tempfile::tempdir().unwrap();
    let watcher = Arc::new(StaticVolumeWatcher::new());
    watcher.mount(
        StaticVolumeWatcher::volume("V-1", "V", mount.path(), VolumeKind::External).unwrap(),
    );
    let store = MountedVolumeStore::new(
        VolumeUuid::new("V-1").unwrap(),
        RelativePath::new("Arka").unwrap(),
        watcher.clone(),
    );
    let staged = mount.path().join("staged.zip");
    std::fs::write(&staged, b"version bytes").unwrap();
    let target = RepositoryPath::new("s/db-x/a.zip").unwrap();
    store
        .store(
            &staged,
            &target,
            &sha256(b"version bytes"),
            Delivery::Copy,
            &TransferContext::detached(CancellationToken::new()),
        )
        .await
        .unwrap();
    assert_eq!(
        store.checksum(&target).await.unwrap(),
        Some(sha256(b"version bytes"))
    );
    // A bad disk: the bytes change after the write.
    std::fs::write(mount.path().join("Arka/s/db-x/a.zip"), b"rotten").unwrap();
    assert_eq!(
        store.checksum(&target).await.unwrap(),
        Some(sha256(b"rotten"))
    );
    // MoveDestinationRoot on the same volume is a rename.
    assert!(store.rename_root("Copias/Arka").await.unwrap());
    assert!(mount.path().join("Copias/Arka/s/db-x/a.zip").is_file());
    assert!(!mount.path().join("Arka").exists());
    // A folder that is not empty is never overwritten.
    std::fs::create_dir_all(mount.path().join("Ocupada")).unwrap();
    std::fs::write(mount.path().join("Ocupada/x"), b"x").unwrap();
    let moved = MountedVolumeStore::new(
        VolumeUuid::new("V-1").unwrap(),
        RelativePath::new("Copias/Arka").unwrap(),
        watcher,
    );
    assert!(!moved.rename_root("Ocupada").await.unwrap());
}

#[tokio::test]
async fn transfers_and_quotas_round_trip_through_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let p = Persistence::new(
        db,
        dir.path().join("ArkaBackups"),
        Arc::new(NextFireCalculator::utc()),
        Arc::new(FixedClock::default()),
    );
    // A destination with a maximum space, over it.
    let mut d = volume_destination("Disco", "Q-1");
    d.set_quota(
        Some(
            DestinationQuota::new(ByteSize::new(500_000_000_000), QuotaPolicy::StopAndWarn, 80)
                .unwrap(),
        ),
        Timestamp::now(),
    )
    .unwrap();
    d.observe_quota_usage(ByteSize::new(600_000_000_000), false, Timestamp::now())
        .unwrap();
    let mut saved = d.clone();
    p.destinations.save(&mut saved).await.unwrap();
    let back = DestinationRepository::get(&*p.destinations, d.id())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(back.quota(), d.quota());
    assert!(back.is_quota_exceeded());

    // A transfer through its states.
    let plan = arka_domain::shared::PlanId::new();
    let mut t = DestinationTransfer::start(
        TransferId::new(),
        (d.id(), d.name().clone()),
        (DestinationId::new(), DestinationName::new("Nuevo").unwrap()),
        TransferMode::Move,
        TransferScope::plans([plan]).unwrap(),
        true,
        true,
        Timestamp::now(),
    )
    .unwrap();
    p.transfers.save(&mut t).await.unwrap();
    assert_eq!(p.transfers.active().await.unwrap().len(), 1);
    t.begin().unwrap();
    t.plan_pass(2, ByteSize::new(20)).unwrap();
    t.record_copied(ByteSize::new(10)).unwrap();
    t.fail(d.id(), true, "Disco desconectado", Timestamp::now())
        .unwrap();
    p.transfers.save(&mut t).await.unwrap();
    let back = p.transfers.get(t.id()).await.unwrap().unwrap();
    assert_eq!(back, t);
    assert!(p.transfers.active().await.unwrap().is_empty());
    assert_eq!(p.transfers.recent(5).await.unwrap().len(), 1);
    // A stale copy is refused (optimistic concurrency).
    let mut stale = back.clone();
    let mut fresh = back;
    fresh.resume(Timestamp::now()).unwrap();
    p.transfers.save(&mut fresh).await.unwrap();
    stale.cancel(Timestamp::now()).unwrap();
    assert!(p.transfers.save(&mut stale).await.is_err());

    // Every event reads back from the outbox.
    let events = p.outbox.events_after(0, 1_000).await.unwrap().events;
    let names: Vec<_> = events.iter().map(|e| e.event.name()).collect();
    for wanted in [
        "DestinationQuotaChanged",
        "DestinationQuotaExceeded",
        "DestinationTransferStarted",
        "DestinationTransferFailed",
    ] {
        assert!(names.contains(&wanted), "{wanted} not in {names:?}");
    }
}
