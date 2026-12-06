//! Integrity of the registry of copies under concurrency (SDD §6.5, §7.4) and of the copies
//! the synchronizer delivers (SDD §10.6): a pin is never lost to the retention, a delivered
//! copy never goes back to pending, and a damaged copy never spreads.

#![allow(clippy::unwrap_used)]

use arka_time::SignedDuration;
use std::sync::Arc;
use std::sync::Mutex;

use arka_domain::catalog::{BackupVersion, CopyState};
use arka_domain::shared::{DestinationId, PlanId, VersionId};
use arka_domain::tasks::{PlanTarget, PlanTargets, RetentionPolicy, TargetRole};
use async_trait::async_trait;
use futures::executor::block_on;
use secrecy::SecretString;
use tokio_util::sync::CancellationToken;

use super::commands::EnableDestinationEncryption;
use super::support::{PlanRef, apply_retention};
use super::sync::{CopySynchronizer, NoProgress};
use super::testing::StorageFakes;
use crate::execution::RunOutcome;
use crate::ports::{RepoError, VersionRepository};
use crate::testing::{TestEnv, mysql_access};

fn env_with_plan() -> (TestEnv, StorageFakes, arka_domain::tasks::BackupPlan) {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    env.secrets.insert("arka/web-01/mysql", "pw");
    let plan = env.seed_db_plan(&server, "shop");
    let fakes = StorageFakes::new(&env);
    (env, fakes, plan)
}

fn retarget(
    env: &TestEnv,
    plan: &arka_domain::tasks::BackupPlan,
    targets: Vec<PlanTarget>,
) -> arka_domain::tasks::BackupPlan {
    let mut stored = env.plan(plan.id());
    stored
        .change_targets(PlanTargets::new(targets).unwrap(), env.clock.now())
        .unwrap();
    block_on(crate::ports::PlanRepository::save(&*env.plans, &mut stored)).unwrap();
    env.plan(plan.id())
}

fn run(env: &TestEnv, fakes: &StorageFakes, plan: &arka_domain::tasks::BackupPlan) -> VersionId {
    env.clock.advance(SignedDuration::from_hours(1));
    let id = env.queue_run(plan);
    let pipeline = env.pipeline().with_storage(fakes.ctx.clone());
    match block_on(pipeline.execute(id, CancellationToken::new())).unwrap() {
        RunOutcome::Succeeded { version, .. } => version,
        other => panic!("expected success, got {other:?}"),
    }
}

fn keep_one() -> RetentionPolicy {
    RetentionPolicy::keep_last_n(std::num::NonZeroU32::MIN)
}

/// Another component changes the version between the read and the write of the caller:
/// `meanwhile` runs (and is saved) once, on the first `save`, before letting that save
/// through.
type Change = Box<dyn FnOnce(&mut BackupVersion) + Send>;

struct Meanwhile {
    inner: Arc<dyn VersionRepository>,
    target: VersionId,
    meanwhile: Mutex<Option<Change>>,
}

impl Meanwhile {
    fn new(
        inner: Arc<dyn VersionRepository>,
        target: VersionId,
        change: impl FnOnce(&mut BackupVersion) + Send + 'static,
    ) -> Self {
        Self {
            inner,
            target,
            meanwhile: Mutex::new(Some(Box::new(change))),
        }
    }
}

#[async_trait]
impl VersionRepository for Meanwhile {
    async fn get(&self, id: VersionId) -> Result<Option<BackupVersion>, RepoError> {
        self.inner.get(id).await
    }
    async fn list_by_plan(&self, plan: PlanId) -> Result<Vec<BackupVersion>, RepoError> {
        self.inner.list_by_plan(plan).await
    }
    async fn list_by_destination(
        &self,
        destination: arka_domain::shared::DestinationId,
    ) -> Result<Vec<BackupVersion>, RepoError> {
        self.inner.list_by_destination(destination).await
    }
    async fn has_dedup_versions(
        &self,
        destination: arka_domain::shared::DestinationId,
    ) -> Result<bool, RepoError> {
        self.inner.has_dedup_versions(destination).await
    }
    async fn save(&self, version: &mut BackupVersion) -> Result<(), RepoError> {
        let change = self.meanwhile.lock().unwrap().take();
        if let Some(change) = change {
            let mut other = self.inner.get(self.target).await?.unwrap();
            change(&mut other);
            self.inner.save(&mut other).await?;
        }
        self.inner.save(version).await
    }
}

#[test]
fn a_version_pinned_while_the_retention_of_a_destination_decides_is_kept() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, usb_store) = fakes.seed_usb(&env, "Pendrive", "AAAA-1111");
    let plan = retarget(
        &env,
        &plan,
        vec![
            PlanTarget::primary(fakes.this_mac()),
            PlanTarget::copy(usb.id()),
        ],
    );
    let old = run(&env, &fakes, &plan);
    run(&env, &fakes, &plan);
    assert_eq!(usb_store.zips().len(), 2);
    let now = env.clock.now();
    let repo = Meanwhile::new(env.versions.clone(), old, move |v| v.pin(now).unwrap());
    // The retention of the pen drive keeps one copy: it decides on the old version, which is
    // pinned before its decision is recorded.
    let policy = keep_one();
    let outcome = block_on(apply_retention(
        &fakes.ctx,
        &repo,
        PlanRef {
            id: plan.id(),
            targets: plan.targets(),
            retention: &policy,
        },
        usb.id(),
        &*usb_store,
        None,
    ))
    .unwrap();
    assert_eq!(outcome.deleted, 0);
    let v = env.version(old);
    assert!(v.is_pinned(), "the pin is kept");
    assert!(v.copy(usb.id()).unwrap().state().is_available());
    assert_eq!(usb_store.zips().len(), 2, "its file is kept");
}

#[test]
fn a_copy_delivered_while_the_retention_of_another_destination_runs_stays_delivered() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, usb_store) = fakes.seed_usb(&env, "Pendrive", "AAAA-1111");
    let (nas, nas_store) = fakes.seed_usb(&env, "NAS", "BBBB-2222");
    let plan = retarget(
        &env,
        &plan,
        vec![
            PlanTarget::primary(fakes.this_mac()),
            PlanTarget::copy(usb.id()),
            PlanTarget::copy(nas.id()),
        ],
    );
    nas_store.unplug();
    let old = run(&env, &fakes, &plan);
    run(&env, &fakes, &plan);
    assert!(
        env.version(old)
            .copy(nas.id())
            .unwrap()
            .state()
            .is_pending()
    );
    let now = env.clock.now();
    let nas_id: DestinationId = nas.id();
    // The synchronizer records the copy of the NAS meanwhile.
    let repo = Meanwhile::new(env.versions.clone(), old, move |v| {
        let stored = (v.stored_size(), v.sha256().clone());
        v.copy_stored(nas_id, TargetRole::Copy, stored, now)
            .unwrap();
    });
    let policy = keep_one();
    let outcome = block_on(apply_retention(
        &fakes.ctx,
        &repo,
        PlanRef {
            id: plan.id(),
            targets: plan.targets(),
            retention: &policy,
        },
        usb.id(),
        &*usb_store,
        None,
    ))
    .unwrap();
    assert_eq!(outcome.deleted, 1);
    let v = env.version(old);
    assert!(v.copy(usb.id()).unwrap().state().is_deleted());
    assert!(
        v.copy(nas.id()).unwrap().state().is_available(),
        "the delivered copy is not undone"
    );
    assert_eq!(usb_store.zips().len(), 1);
}

/// Damages the copy of *Este Mac* of `version` (bit rot on the disk).
fn damage_primary(env: &TestEnv, version: &BackupVersion) {
    env.store.put_file(version.file().as_str(), b"rotten bytes");
}

#[test]
fn a_damaged_primary_is_never_spread_and_is_marked_corrupt() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, usb_store) = fakes.seed_usb(&env, "Pendrive", "AAAA-1111");
    let plan = retarget(
        &env,
        &plan,
        vec![
            PlanTarget::primary(fakes.this_mac()),
            PlanTarget::copy(usb.id()),
        ],
    );
    usb_store.unplug();
    let id = run(&env, &fakes, &plan);
    damage_primary(&env, &env.version(id));
    usb_store.plug();
    let sync = CopySynchronizer::new(fakes.ctx.clone(), Arc::new(NoProgress));
    let report = block_on(sync.deliver(usb.id(), &CancellationToken::new())).unwrap();
    assert_eq!(report.delivered, 0);
    assert_eq!(report.still_pending, 1);
    let v = env.version(id);
    assert!(v.copy(usb.id()).unwrap().state().is_pending());
    assert!(matches!(
        v.copy(fakes.this_mac()).unwrap().state(),
        CopyState::Corrupt
    ));
    assert_eq!(env.events_named("VersionCorruptDetected"), 1);
    assert!(usb_store.zips().is_empty(), "nothing damaged was delivered");
    assert!(env.store.staging_is_empty());
}

#[test]
fn a_damaged_primary_is_replaced_by_another_sound_copy() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, usb_store) = fakes.seed_usb(&env, "Pendrive", "AAAA-1111");
    let (nas, nas_store) = fakes.seed_usb(&env, "NAS", "BBBB-2222");
    let plan = retarget(
        &env,
        &plan,
        vec![
            PlanTarget::primary(fakes.this_mac()),
            PlanTarget::copy(usb.id()),
            PlanTarget::copy(nas.id()),
        ],
    );
    nas_store.unplug();
    let id = run(&env, &fakes, &plan);
    let version = env.version(id);
    let sound = usb_store.file(version.file().as_str()).unwrap();
    damage_primary(&env, &version);
    nas_store.plug();
    let sync = CopySynchronizer::new(fakes.ctx.clone(), Arc::new(NoProgress));
    let report = block_on(sync.deliver(nas.id(), &CancellationToken::new())).unwrap();
    assert_eq!(report.delivered, 1);
    let v = env.version(id);
    assert!(v.copy(nas.id()).unwrap().state().is_available());
    assert!(matches!(
        v.copy(fakes.this_mac()).unwrap().state(),
        CopyState::Corrupt
    ));
    assert!(v.status().is_available(), "still readable from the copies");
    assert_eq!(nas_store.file(version.file().as_str()).unwrap(), sound);
}

#[test]
fn a_damaged_primary_is_not_sealed_for_an_encrypted_copy() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, usb_store) = fakes.seed_usb(&env, "Pendrive", "AAAA-1111");
    block_on(
        fakes.commands(&env).dispatch(EnableDestinationEncryption {
            destination_id: usb.id().to_string(),
            password: SecretString::from("Tr3s-Tigres-Tristes".to_owned()),
            recovery_key: SecretString::from(
                (1..=24)
                    .map(|i| format!("word{i:02}"))
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            remember: false,
            previous_password: None,
        }),
    )
    .unwrap();
    let plan = retarget(
        &env,
        &plan,
        vec![
            PlanTarget::primary(fakes.this_mac()),
            PlanTarget::copy(usb.id()),
        ],
    );
    usb_store.unplug();
    let id = run(&env, &fakes, &plan);
    let version = env.version(id);
    damage_primary(&env, &version);
    usb_store.plug();
    let sync = CopySynchronizer::new(fakes.ctx.clone(), Arc::new(NoProgress));
    let report = block_on(sync.deliver(usb.id(), &CancellationToken::new())).unwrap();
    assert_eq!(report.delivered, 0);
    let v = env.version(id);
    assert!(v.copy(usb.id()).unwrap().state().is_pending());
    assert!(matches!(
        v.copy(fakes.this_mac()).unwrap().state(),
        CopyState::Corrupt
    ));
    let sealed = version.file().sealed();
    assert!(
        usb_store.file(sealed.as_str()).is_none(),
        "no sealed copy of damaged data"
    );
}

/// The registry of Arka cannot read one destination (a SQLite error).
struct BrokenFor {
    inner: Arc<dyn super::ports::DestinationRepository>,
    broken: DestinationId,
}

#[async_trait]
impl super::ports::DestinationRepository for BrokenFor {
    async fn get(
        &self,
        id: DestinationId,
    ) -> Result<Option<arka_domain::storage::Destination>, RepoError> {
        if id == self.broken {
            return Err(RepoError::Backend("database is locked".into()));
        }
        self.inner.get(id).await
    }
    async fn list(&self) -> Result<Vec<arka_domain::storage::Destination>, RepoError> {
        self.inner.list().await
    }
    async fn find_by_name(
        &self,
        name: &arka_domain::storage::DestinationName,
    ) -> Result<Option<arka_domain::storage::Destination>, RepoError> {
        self.inner.find_by_name(name).await
    }
    async fn save(
        &self,
        destination: &mut arka_domain::storage::Destination,
    ) -> Result<(), RepoError> {
        self.inner.save(destination).await
    }
}

#[test]
fn a_registry_error_on_a_copy_leaves_it_pending_and_the_run_succeeds() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, usb_store) = fakes.seed_usb(&env, "Pendrive", "AAAA-1111");
    let plan = retarget(
        &env,
        &plan,
        vec![
            PlanTarget::primary(fakes.this_mac()),
            PlanTarget::copy(usb.id()),
        ],
    );
    let mut ctx = fakes.ctx.clone();
    ctx.destinations = Arc::new(BrokenFor {
        inner: fakes.ctx.destinations.clone(),
        broken: usb.id(),
    });
    env.clock.advance(SignedDuration::from_hours(1));
    let run_id = env.queue_run(&plan);
    let pipeline = env.pipeline().with_storage(ctx);
    let outcome = block_on(pipeline.execute(run_id, CancellationToken::new())).unwrap();
    let RunOutcome::Succeeded { version, .. } = outcome else {
        panic!("expected success, got {outcome:?}");
    };
    let v = env.version(version);
    assert!(v.copy(fakes.this_mac()).unwrap().state().is_available());
    assert!(v.copy(usb.id()).unwrap().state().is_pending());
    assert!(env.store.has_file(v.file().as_str()), "the primary is kept");
    assert!(usb_store.zips().is_empty());
}
