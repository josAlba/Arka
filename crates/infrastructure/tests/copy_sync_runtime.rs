//! The copy synchronizer runtime (SDD §10.6) on the multi-thread runtime: deliveries of
//! pending copies while several backups run at the same time, its own semaphore (2 at a
//! time, 1 per destination) and the back-off of an unreachable destination.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use arka_application::ports::PlanRepository;
use arka_application::storage::ports::SyncTrigger;
use arka_application::storage::testing::StorageFakes;
use arka_application::storage::{CopySynchronizer, NoProgress};
use arka_application::testing::{FakePowerGuard, TestEnv, mysql_access};
use arka_domain::tasks::{PlanTarget, PlanTargets};
use arka_infrastructure::scheduling::{SyncHandle, SyncRuntime};
use tokio_util::sync::CancellationToken;

fn plan_with_copy(
    env: &TestEnv,
    fakes: &StorageFakes,
    server: &arka_domain::inventory::Server,
    name: &str,
    usb: arka_domain::shared::DestinationId,
) -> arka_domain::tasks::BackupPlan {
    let plan = env.seed_db_plan(server, name);
    let mut stored = env.plan(plan.id());
    stored
        .change_targets(
            PlanTargets::new(vec![
                PlanTarget::primary(fakes.this_mac()),
                PlanTarget::copy(usb),
            ])
            .unwrap(),
            env.clock.now(),
        )
        .unwrap();
    futures::executor::block_on(env.plans.save(&mut stored)).unwrap();
    env.plan(plan.id())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pending_copies_are_delivered_while_backups_run() {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    env.secrets.insert("arka/web-01/mysql", "pw");
    let fakes = StorageFakes::new(&env);
    let (usb, usb_store) = fakes.seed_usb(&env, "Pendrive azul", "1234-ABCD");
    usb_store.unplug();
    let plans: Vec<_> = (0..4)
        .map(|i| plan_with_copy(&env, &fakes, &server, &format!("db{i}"), usb.id()))
        .collect();

    // A first round with the pen drive unplugged: every copy waits.
    for plan in &plans {
        let id = env.queue_run(plan);
        env.pipeline()
            .with_storage(fakes.ctx.clone())
            .execute(id, CancellationToken::new())
            .await
            .unwrap();
    }
    assert_eq!(
        env.versions
            .all()
            .iter()
            .filter(|v| v.copy(usb.id()).is_some_and(|c| c.state().is_pending()))
            .count(),
        4
    );

    let (handle, requests) = SyncHandle::channel();
    let power = Arc::new(FakePowerGuard::default());
    let runtime = Arc::new(
        SyncRuntime::new(
            Arc::new(CopySynchronizer::new(
                fakes.ctx.clone(),
                Arc::new(NoProgress),
            )),
            power.clone(),
            env.clock.clone(),
        )
        .with_tick(Duration::from_millis(50)),
    );
    let shutdown = CancellationToken::new();
    let task = tokio::spawn(runtime.clone().run(requests, shutdown.clone()));

    // Plugged in while a second round of backups runs in parallel.
    usb_store.plug();
    handle.deliver_now(Some(usb.id()));
    let mut runs = Vec::new();
    for plan in &plans {
        let id = env.queue_run(plan);
        let pipeline = env.pipeline().with_storage(fakes.ctx.clone());
        runs.push(tokio::spawn(async move {
            pipeline.execute(id, CancellationToken::new()).await
        }));
    }
    for run in runs {
        assert!(matches!(
            run.await.unwrap().unwrap(),
            arka_application::execution::RunOutcome::Succeeded { .. }
        ));
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let pending = env
            .versions
            .all()
            .iter()
            .filter(|v| v.copy(usb.id()).is_some_and(|c| !c.state().is_available()))
            .count();
        if pending == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{pending} copies still pending"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Every version (both rounds) is on the pen drive exactly once.
    assert_eq!(usb_store.zips().len(), 8);
    shutdown.cancel();
    task.await.unwrap();
    assert_eq!(power.active(), 0, "power assertion released");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreachable_destination_backs_off() {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    env.secrets.insert("arka/web-01/mysql", "pw");
    let fakes = StorageFakes::new(&env);
    let (usb, usb_store) = fakes.seed_usb(&env, "Pendrive azul", "1234-ABCD");
    usb_store.unplug();
    let plan = plan_with_copy(&env, &fakes, &server, "shop", usb.id());
    let id = env.queue_run(&plan);
    env.pipeline()
        .with_storage(fakes.ctx.clone())
        .execute(id, CancellationToken::new())
        .await
        .unwrap();
    let runtime = SyncRuntime::new(
        Arc::new(CopySynchronizer::new(
            fakes.ctx.clone(),
            Arc::new(NoProgress),
        )),
        Arc::new(FakePowerGuard::default()),
        env.clock.clone(),
    );
    let report = runtime
        .deliver(usb.id(), &CancellationToken::new())
        .await
        .unwrap();
    assert!(report.unavailable);
    assert_eq!(usb_store.stores(), 0);
}
