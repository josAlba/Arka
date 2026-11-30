//! Integrity of the registry of copies under concurrency (SDD §6.5, §7.4): a pin is never
//! lost to the retention and a delivered copy never goes back to pending.

#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::Mutex;

use arka_domain::catalog::BackupVersion;
use arka_domain::shared::{DestinationId, PlanId, VersionId};
use arka_domain::tasks::{PlanTarget, PlanTargets, RetentionPolicy, TargetRole};
use async_trait::async_trait;
use futures::executor::block_on;
use tokio_util::sync::CancellationToken;

use super::support::{PlanRef, apply_retention};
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
    env.clock.advance(chrono::TimeDelta::hours(1));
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
