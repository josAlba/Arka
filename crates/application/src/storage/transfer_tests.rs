//! Tests of the transfers between destinations (SDD §6.11.2) and of the maximum space of a
//! destination (SDD §6.11.3).

#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use arka_domain::catalog::{CopyState, DeletionReason, RetentionRule};
use arka_domain::shared::{ByteSize, DestinationId, TransferId};
use arka_domain::storage::{DestinationKind, DestinationQuota, QuotaPolicy, TransferState};
use arka_domain::tasks::{PlanTarget, PlanTargets};
use arka_time::{SignedDuration, Timestamp};
use futures::executor::block_on;
use pretty_assertions::assert_eq;
use tokio_util::sync::CancellationToken;

use super::commands::{
    CancelDestinationTransfer, ResumeDestinationTransfer, SetDestinationQuota, TransferDestination,
};
use super::dto::{DestinationQuotaDto, QuotaPolicyDto, TransferModeDto};
use super::queries::{
    ListDestinationTransfers, PreviewDestinationQuota, PreviewDestinationTransfer,
};
use super::sync::{CopySynchronizer, NoProgress};
use super::testing::{FakeCopyStore, StorageFakes};
use super::transfer::{DestinationTransferService, NoTransferProgress};
use crate::execution::RunOutcome;
use crate::ports::StoreError;
use crate::testing::{TestEnv, mysql_access};

const GB: u64 = 1_000_000_000;

struct World {
    env: TestEnv,
    fakes: StorageFakes,
    plan: arka_domain::tasks::BackupPlan,
}

fn world() -> World {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    env.secrets.insert("arka/web-01/mysql", "pw");
    let plan = env.seed_db_plan(&server, "shop");
    let fakes = StorageFakes::new(&env);
    World { env, fakes, plan }
}

impl World {
    /// A new disk reached like a server (no `local_file`: the transfer downloads first).
    fn disk(
        &self,
        name: &str,
        uuid: &str,
    ) -> (arka_domain::storage::Destination, Arc<FakeCopyStore>) {
        let store = Arc::new(
            FakeCopyStore::new(self.env.store.clone(), &format!("/Volumes/{name}/Arka")).remote(),
        );
        self.fakes
            .seed_with(name, uuid, DestinationKind::ExternalDisk, store)
    }

    fn versions(&self, n: i64, gb: u64) -> Vec<arka_domain::catalog::BackupVersion> {
        let base = Timestamp::now() - SignedDuration::from_hours(720);
        (0..n)
            .map(|i| {
                self.env.seed_version(
                    &self.plan,
                    base + SignedDuration::from_hours(24 * (i)),
                    gb * GB,
                )
            })
            .collect()
    }

    fn transfer(&self, to: DestinationId, mode: TransferModeDto) -> TransferId {
        let id = block_on(
            self.fakes
                .commands(&self.env)
                .dispatch(TransferDestination {
                    from_id: self.fakes.this_mac().to_string(),
                    to_id: to.to_string(),
                    mode,
                    plan_ids: None,
                    // Moving switches the tasks to the new destination; copying keeps them.
                    retarget_plans: mode == TransferModeDto::Move,
                    remove_source: false,
                    allow_decrypt: false,
                }),
        )
        .unwrap();
        id.parse().unwrap()
    }

    fn service(&self) -> DestinationTransferService {
        DestinationTransferService::new(
            self.fakes.ctx.clone(),
            Arc::new(NoTransferProgress),
            Arc::new(NoProgress),
        )
    }

    fn run_transfer(&self, id: TransferId) -> super::dto::DestinationTransferDto {
        block_on(
            self.service()
                .run(id, &CancellationToken::new(), &CancellationToken::new()),
        )
        .unwrap()
    }

    fn state(&self, id: TransferId) -> TransferState {
        self.fakes
            .transfers
            .all()
            .into_iter()
            .find(|t| t.id() == id)
            .unwrap()
            .state()
            .clone()
    }

    /// Nothing left the source without being verified in the new destination.
    fn assert_safe(&self, to: DestinationId, store: &FakeCopyStore) {
        let mac = self.fakes.this_mac();
        for v in self.env.versions.all() {
            let released = v.copy(mac).is_some_and(|c| c.state().is_deleted());
            let in_source = self.env.store.has_file(v.file().as_str());
            if released || !in_source {
                assert!(
                    v.copy(to).is_some_and(|c| c.state().is_available()),
                    "{} released without a verified copy",
                    v.file()
                );
                assert!(
                    store.file(v.file().as_str()).is_some(),
                    "{} missing in the new destination",
                    v.file()
                );
            }
        }
    }
}

#[test]
fn a_move_copies_verifies_retargets_and_releases_the_source() {
    let w = world();
    let versions = w.versions(3, 1);
    let (disk, store) = w.disk("Disco nuevo", "AAAA-0001");
    let id = w.transfer(disk.id(), TransferModeDto::Move);
    assert_eq!(
        *w.fakes.transfer_runtime.submitted.lock().unwrap(),
        vec![id]
    );
    let dto = w.run_transfer(id);
    assert_eq!(w.state(id), TransferState::Succeeded);
    assert_eq!((dto.copied, dto.released), (3, 3));
    // The plan uses the new disk as its primary, with the same role.
    let plan = w.env.plan(w.plan.id());
    assert_eq!(plan.targets().primary().destination(), disk.id());
    assert!(!plan.targets().contains(w.fakes.this_mac()));
    for v in &versions {
        let v = w.env.version(v.id());
        assert!(v.copy(disk.id()).unwrap().state().is_available());
        assert!(v.copy(disk.id()).unwrap().is_primary());
        assert!(matches!(
            v.copy(w.fakes.this_mac()).unwrap().state(),
            CopyState::Deleted { reason: DeletionReason::Transferred { to }, .. } if *to == disk.id()
        ));
        assert!(!w.env.store.has_file(v.file().as_str()));
        assert!(store.file(v.file().as_str()).is_some());
    }
    assert!(w.env.store.staging_is_empty());
    assert_eq!(w.env.events_named("DestinationTransferStarted"), 1);
    assert_eq!(w.env.events_named("DestinationTransferCompleted"), 1);
    // The retention that waited runs now.
    assert!(
        w.fakes
            .sync
            .pokes
            .lock()
            .unwrap()
            .contains(&Some(disk.id()))
    );
}

#[test]
fn a_copy_keeps_the_source_and_skips_what_is_already_there() {
    let w = world();
    w.versions(2, 1);
    let (disk, store) = w.disk("Disco nuevo", "AAAA-0001");
    let id = w.transfer(disk.id(), TransferModeDto::Copy);
    w.run_transfer(id);
    assert_eq!(store.zips().len(), 2);
    assert_eq!(w.env.store.zip_files().len(), 2);
    // A second copy finds everything verified there.
    let again = w.transfer(disk.id(), TransferModeDto::Copy);
    let dto = w.run_transfer(again);
    assert_eq!((dto.copied, dto.already_present), (0, 2));
}

#[test]
fn an_interrupted_transfer_resumes_where_it_stopped() {
    let w = world();
    w.versions(3, 1);
    let (disk, store) = w.disk("Disco nuevo", "AAAA-0001");
    store.fail_after(
        1,
        StoreError::Unavailable("Disco nuevo desconectado".into()),
    );
    let id = w.transfer(disk.id(), TransferModeDto::Move);
    let dto = w.run_transfer(id);
    assert!(matches!(
        w.state(id),
        TransferState::Failed {
            resumable: true,
            ..
        }
    ));
    assert_eq!((dto.copied, dto.released), (1, 0));
    // Nothing was released from the source, and the plan still uses it.
    assert_eq!(w.env.store.zip_files().len(), 3);
    assert_eq!(
        w.env.plan(w.plan.id()).targets().primary().destination(),
        w.fakes.this_mac()
    );
    // The retention of both waited only while it ran.
    assert!(block_on(w.fakes.ctx.transfers.active()).unwrap().is_empty());
    w.assert_safe(disk.id(), &store);

    store.heal();
    block_on(
        w.fakes
            .commands(&w.env)
            .dispatch(ResumeDestinationTransfer {
                transfer_id: id.to_string(),
            }),
    )
    .unwrap();
    let dto = w.run_transfer(id);
    assert_eq!(w.state(id), TransferState::Succeeded);
    assert_eq!((dto.copied, dto.already_present, dto.released), (2, 1, 3));
    assert_eq!(store.zips().len(), 3);
    assert!(w.env.store.zip_files().is_empty());
}

/// SDD §6.11.2: whatever step fails (a store, a bad write), nothing is deleted from the
/// source before it is verified in the new destination; resuming always finishes.
#[test]
fn nothing_leaves_the_source_unverified_whatever_fails() {
    for step in 0..4 {
        for kind in 0..3 {
            let w = world();
            w.versions(3, 1);
            let (disk, store) = w.disk("Disco nuevo", "AAAA-0001");
            match kind {
                0 => store.fail_after(step, StoreError::Unavailable("gone".into())),
                1 => store.fail_after(step, StoreError::Io("write error".into())),
                _ => {
                    if step < 3 {
                        store.fail_after(step, StoreError::DiskFull("full".into()));
                    } else {
                        store.corrupt_next();
                    }
                }
            }
            let id = w.transfer(disk.id(), TransferModeDto::Move);
            w.run_transfer(id);
            w.assert_safe(disk.id(), &store);
            store.heal();
            for _ in 0..3 {
                if let TransferState::Failed {
                    resumable: true, ..
                } = w.state(id)
                {
                    block_on(
                        w.fakes
                            .commands(&w.env)
                            .dispatch(ResumeDestinationTransfer {
                                transfer_id: id.to_string(),
                            }),
                    )
                    .unwrap();
                    w.run_transfer(id);
                    w.assert_safe(disk.id(), &store);
                }
            }
            assert_eq!(
                w.state(id),
                TransferState::Succeeded,
                "step {step} kind {kind}"
            );
            w.assert_safe(disk.id(), &store);
        }
    }
}

#[test]
fn a_bad_write_is_skipped_and_stays_in_the_source() {
    let w = world();
    let versions = w.versions(2, 1);
    let (disk, store) = w.disk("Disco nuevo", "AAAA-0001");
    store.corrupt_next();
    let id = w.transfer(disk.id(), TransferModeDto::Move);
    let dto = w.run_transfer(id);
    assert_eq!(w.state(id), TransferState::Succeeded);
    assert_eq!((dto.copied, dto.failed, dto.released), (1, 1, 1));
    let first = w.env.version(versions[0].id());
    assert!(
        first
            .copy(w.fakes.this_mac())
            .unwrap()
            .state()
            .is_available()
    );
    assert!(w.env.store.has_file(first.file().as_str()));
}

#[test]
fn versions_too_large_for_fat32_are_skipped_and_kept() {
    let w = world();
    w.versions(1, 1);
    let store = Arc::new(
        FakeCopyStore::new(w.env.store.clone(), "/Volumes/USB/Arka")
            .remote()
            .fat32(),
    );
    let (usb, _) = w
        .fakes
        .seed_with("USB", "AAAA-0002", DestinationKind::UsbStick, store);
    // The version file is tiny, but its copy says 5 GB.
    let mut v = w.env.versions.all().pop().unwrap();
    v.copy_stored(
        w.fakes.this_mac(),
        arka_domain::tasks::TargetRole::Primary,
        (ByteSize::new(5 * GB), v.sha256().clone()),
        Timestamp::now(),
    )
    .unwrap();
    block_on(crate::ports::VersionRepository::save(
        &*w.env.versions,
        &mut v,
    ))
    .unwrap();
    let preview = block_on(w.fakes.queries(&w.env).ask(PreviewDestinationTransfer {
        from_id: w.fakes.this_mac().to_string(),
        to_id: usb.id().to_string(),
        mode: TransferModeDto::Move,
        plan_ids: None,
    }))
    .unwrap();
    assert_eq!(preview.too_large.len(), 1);
    assert_eq!(preview.versions, 0);
    let id = w.transfer(usb.id(), TransferModeDto::Move);
    let dto = w.run_transfer(id);
    assert_eq!((dto.too_large, dto.released), (1, 0));
    assert!(w.env.store.has_file(v.file().as_str()));
}

#[test]
fn cancelling_leaves_the_source_untouched() {
    let w = world();
    w.versions(2, 1);
    let (disk, _) = w.disk("Disco nuevo", "AAAA-0001");
    let id = w.transfer(disk.id(), TransferModeDto::Move);
    let cancel = CancellationToken::new();
    cancel.cancel();
    block_on(w.service().run(id, &cancel, &CancellationToken::new())).unwrap();
    assert_eq!(w.state(id), TransferState::Cancelled);
    assert_eq!(w.env.store.zip_files().len(), 2);
    // A queued one is cancelled by the command.
    let (other, _) = w.disk("Otro", "AAAA-0003");
    let queued = w.transfer(other.id(), TransferModeDto::Copy);
    block_on(
        w.fakes
            .commands(&w.env)
            .dispatch(CancelDestinationTransfer {
                transfer_id: queued.to_string(),
            }),
    )
    .unwrap();
    assert_eq!(w.state(queued), TransferState::Cancelled);
}

#[test]
fn two_transfers_at_the_same_time_queue_only_one() {
    let w = world();
    let (disk, _) = w.disk("Disco nuevo", "AAAA-0009");
    let bus = w.fakes.commands(&w.env);
    let command = || TransferDestination {
        from_id: w.fakes.this_mac().to_string(),
        to_id: disk.id().to_string(),
        mode: TransferModeDto::Copy,
        plan_ids: None,
        retarget_plans: false,
        remove_source: false,
        allow_decrypt: false,
    };
    // The same bus (the app's): the handler serialises the check and the save.
    let (first, second) = block_on(futures::future::join(
        bus.dispatch(command()),
        bus.dispatch(command()),
    ));
    let outcomes = [first, second];
    assert_eq!(
        outcomes.iter().filter(|r| r.is_ok()).count(),
        1,
        "only one transfer queues: {outcomes:?}"
    );
    let refused = outcomes.iter().find(|r| r.is_err()).unwrap();
    assert_eq!(refused.as_ref().unwrap_err().code(), "transfer_busy");
    let listed = block_on(
        w.fakes
            .queries(&w.env)
            .ask(ListDestinationTransfers { open_only: true }),
    )
    .unwrap();
    assert_eq!(listed.len(), 1);
}

#[test]
fn a_second_transfer_on_the_same_destination_is_refused() {
    let w = world();
    let (disk, _) = w.disk("Disco nuevo", "AAAA-0001");
    w.transfer(disk.id(), TransferModeDto::Copy);
    let err = block_on(w.fakes.commands(&w.env).dispatch(TransferDestination {
        from_id: w.fakes.this_mac().to_string(),
        to_id: disk.id().to_string(),
        mode: TransferModeDto::Copy,
        plan_ids: None,
        retarget_plans: false,
        remove_source: false,
        allow_decrypt: false,
    }))
    .unwrap_err();
    assert_eq!(err.code(), "transfer_busy");
    let listed = block_on(
        w.fakes
            .queries(&w.env)
            .ask(ListDestinationTransfers { open_only: true }),
    )
    .unwrap();
    assert_eq!(listed.len(), 1);
    // The same place is refused.
    let err = block_on(w.fakes.commands(&w.env).dispatch(TransferDestination {
        from_id: w.fakes.this_mac().to_string(),
        to_id: w.fakes.this_mac().to_string(),
        mode: TransferModeDto::Copy,
        plan_ids: None,
        retarget_plans: false,
        remove_source: false,
        allow_decrypt: false,
    }))
    .unwrap_err();
    assert_eq!(err.code(), "validation");
}

#[test]
fn the_new_copy_destination_becomes_the_primary() {
    let w = world();
    let (disk, store) = w.disk("Disco nuevo", "AAAA-0001");
    // The plan already copied to the disk.
    let mut plan = w.env.plan(w.plan.id());
    plan.change_targets(
        PlanTargets::new(vec![
            PlanTarget::primary(w.fakes.this_mac()),
            PlanTarget::copy(disk.id()),
        ])
        .unwrap(),
        Timestamp::now(),
    )
    .unwrap();
    block_on(crate::ports::PlanRepository::save(&*w.env.plans, &mut plan)).unwrap();
    w.versions(1, 1);
    let preview = block_on(w.fakes.queries(&w.env).ask(PreviewDestinationTransfer {
        from_id: w.fakes.this_mac().to_string(),
        to_id: disk.id().to_string(),
        mode: TransferModeDto::Move,
        plan_ids: None,
    }))
    .unwrap();
    assert_eq!(preview.plans[0].change, "promote");
    let id = w.transfer(disk.id(), TransferModeDto::Move);
    w.run_transfer(id);
    let plan = w.env.plan(w.plan.id());
    assert_eq!(plan.targets().len(), 1);
    assert_eq!(plan.targets().primary().destination(), disk.id());
    assert_eq!(store.zips().len(), 1);
}

// --- Maximum space --------------------------------------------------------------------------

fn quota(gb: u64, policy: QuotaPolicyDto) -> DestinationQuotaDto {
    DestinationQuotaDto {
        max_bytes: gb * GB,
        when_full: policy,
        warn_at_percent: 90,
    }
}

fn set_quota(w: &World, destination: DestinationId, q: Option<DestinationQuotaDto>) {
    block_on(w.fakes.commands(&w.env).dispatch(SetDestinationQuota {
        destination_id: destination.to_string(),
        quota: q,
    }))
    .unwrap();
}

#[test]
fn free_oldest_frees_the_oldest_copies_after_a_run() {
    let w = world();
    let versions = w.versions(4, 3);
    set_quota(
        &w,
        w.fakes.this_mac(),
        Some(quota(10, QuotaPolicyDto::FreeOldest)),
    );
    assert!(
        w.fakes
            .sync
            .pokes
            .lock()
            .unwrap()
            .contains(&Some(w.fakes.this_mac()))
    );
    // 12 GB over a maximum of 10: the synchronizer frees the oldest copy.
    let sync = CopySynchronizer::new(w.fakes.ctx.clone(), Arc::new(NoProgress));
    let report = block_on(sync.deliver(w.fakes.this_mac(), &CancellationToken::new())).unwrap();
    assert_eq!(report.quota_freed, 1);
    let oldest = w.env.version(versions[0].id());
    assert!(matches!(
        oldest.status(),
        arka_domain::catalog::VersionStatus::Deleted {
            reason: DeletionReason::Retention {
                rule: RetentionRule::DestinationQuota
            },
            ..
        }
    ));
    assert!(!w.env.store.has_file(oldest.file().as_str()));
    assert_eq!(w.env.events_named("DestinationQuotaExceeded"), 1);
    assert_eq!(w.env.events_named("DestinationQuotaRestored"), 1);
    assert!(
        !w.fakes
            .destinations
            .get_now(w.fakes.this_mac())
            .is_quota_exceeded()
    );
}

#[test]
fn pinned_and_min_keep_hold_and_the_quota_stays_exceeded() {
    let w = world();
    let versions = w.versions(3, 5);
    for v in &versions[..2] {
        let mut v = w.env.version(v.id());
        v.pin(Timestamp::now()).unwrap();
        block_on(crate::ports::VersionRepository::save(
            &*w.env.versions,
            &mut v,
        ))
        .unwrap();
    }
    set_quota(
        &w,
        w.fakes.this_mac(),
        Some(quota(4, QuotaPolicyDto::FreeOldest)),
    );
    let sync = CopySynchronizer::new(w.fakes.ctx.clone(), Arc::new(NoProgress));
    let report = block_on(sync.deliver(w.fakes.this_mac(), &CancellationToken::new())).unwrap();
    assert_eq!(report.quota_freed, 0);
    assert!(
        w.fakes
            .destinations
            .get_now(w.fakes.this_mac())
            .is_quota_exceeded()
    );
    assert_eq!(w.env.store.zip_files().len(), 3);
}

#[test]
fn stop_and_warn_fails_the_primary_in_preparing() {
    let w = world();
    w.versions(2, 5);
    set_quota(
        &w,
        w.fakes.this_mac(),
        Some(quota(10, QuotaPolicyDto::StopAndWarn)),
    );
    // The next version (~6 GB) does not fit in what is left (0).
    let id = w.env.queue_run(&w.plan);
    let pipeline = w.env.pipeline().with_storage(w.fakes.ctx.clone());
    let outcome = block_on(pipeline.execute(id, CancellationToken::new())).unwrap();
    assert!(matches!(outcome, RunOutcome::Failed { .. }), "{outcome:?}");
    let run = w.env.run(id);
    assert_eq!(run.error().unwrap().code().as_str(), "QuotaReached");
    // Nothing was deleted by the quota.
    assert_eq!(w.env.store.zip_files().len(), 2);
    assert!(
        w.fakes
            .destinations
            .get_now(w.fakes.this_mac())
            .is_quota_exceeded()
    );
}

#[test]
fn stop_and_warn_fails_a_copy_that_does_not_fit() {
    let w = world();
    let (disk, store) = w.disk("Disco", "AAAA-0004");
    let mut plan = w.env.plan(w.plan.id());
    plan.change_targets(
        PlanTargets::new(vec![
            PlanTarget::primary(w.fakes.this_mac()),
            PlanTarget::copy(disk.id()),
        ])
        .unwrap(),
        Timestamp::now(),
    )
    .unwrap();
    block_on(crate::ports::PlanRepository::save(&*w.env.plans, &mut plan)).unwrap();
    // The disk already holds 1 GB of an older version.
    let old = w.versions(1, 1).pop().unwrap();
    let mut old = w.env.version(old.id());
    old.copy_stored(
        disk.id(),
        arka_domain::tasks::TargetRole::Copy,
        (ByteSize::new(GB), old.sha256().clone()),
        Timestamp::now(),
    )
    .unwrap();
    block_on(crate::ports::VersionRepository::save(
        &*w.env.versions,
        &mut old,
    ))
    .unwrap();
    store.put(old.file().as_str(), b"zip".to_vec(), old.sha256().as_str());
    set_quota(&w, disk.id(), Some(quota(1, QuotaPolicyDto::StopAndWarn)));
    let id = w.env.queue_run(&w.plan);
    let pipeline = w.env.pipeline().with_storage(w.fakes.ctx.clone());
    let outcome = block_on(pipeline.execute(id, CancellationToken::new())).unwrap();
    let RunOutcome::Succeeded { version, .. } = outcome else {
        panic!("a copy never fails the run: {outcome:?}");
    };
    let v = w.env.version(version);
    assert!(matches!(
        v.copy(disk.id()).unwrap().state(),
        CopyState::Failed { code, .. } if code == "quota_reached"
    ));
    assert_eq!(store.zips().len(), 1);
}

#[test]
fn the_preview_lists_what_free_oldest_would_free() {
    let w = world();
    let versions = w.versions(3, 4);
    let preview = block_on(w.fakes.queries(&w.env).ask(PreviewDestinationQuota {
        destination_id: w.fakes.this_mac().to_string(),
        quota: quota(8, QuotaPolicyDto::FreeOldest),
    }))
    .unwrap();
    assert_eq!(preview.used_bytes, 12 * GB);
    assert_eq!(preview.would_free.len(), 1);
    assert_eq!(
        preview.would_free[0].version_id,
        versions[0].id().to_string()
    );
    assert_eq!(preview.plans[0].fits_versions, 2);
    let stop = block_on(w.fakes.queries(&w.env).ask(PreviewDestinationQuota {
        destination_id: w.fakes.this_mac().to_string(),
        quota: quota(8, QuotaPolicyDto::StopAndWarn),
    }))
    .unwrap();
    assert!(stop.would_free.is_empty());
    assert_eq!(stop.blocked_plans.len(), 1);
    // Removing the maximum clears it.
    set_quota(
        &w,
        w.fakes.this_mac(),
        Some(quota(8, QuotaPolicyDto::StopAndWarn)),
    );
    set_quota(&w, w.fakes.this_mac(), None);
    assert!(
        w.fakes
            .destinations
            .get_now(w.fakes.this_mac())
            .quota()
            .is_none()
    );
    let _ = DestinationQuota::new(ByteSize::new(GB), QuotaPolicy::FreeOldest, 90).unwrap();
}

#[test]
fn the_retention_waits_while_a_transfer_runs() {
    let w = world();
    // Keep only 1 version, but a transfer from Este Mac is queued.
    w.versions(3, 1);
    let mut plan = w.env.plan(w.plan.id());
    plan.change_retention(
        arka_domain::tasks::RetentionPolicy::new(
            std::num::NonZeroU32::new(1),
            None,
            None,
            None,
            std::num::NonZeroU32::MIN,
        )
        .unwrap(),
        Timestamp::now(),
    )
    .unwrap();
    block_on(crate::ports::PlanRepository::save(&*w.env.plans, &mut plan)).unwrap();
    let (disk, _) = w.disk("Disco nuevo", "AAAA-0001");
    let id = w.transfer(disk.id(), TransferModeDto::Copy);
    let sync = CopySynchronizer::new(w.fakes.ctx.clone(), Arc::new(NoProgress));
    let report = block_on(sync.deliver(w.fakes.this_mac(), &CancellationToken::new())).unwrap();
    assert_eq!(report.retention_deleted, 0);
    assert_eq!(w.env.store.zip_files().len(), 3);
    w.run_transfer(id);
    let report = block_on(sync.deliver(w.fakes.this_mac(), &CancellationToken::new())).unwrap();
    assert_eq!(report.retention_deleted, 2);
}

// --- Deduplicated versions (ADR-013 §6) -------------------------------------------------------

mod dedup {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use arka_domain::catalog::{
        BackupVersion, ContentsSummary, DedupStats, DedupStatsParts, NewVersion, RepositoryPath,
    };
    use arka_domain::shared::{ByteSize, DedupKeyId, DestinationId, RunId, Sha256, VersionId};
    use arka_domain::storage::Destination;
    use arka_domain::tasks::{PlanTarget, PlanTargets, TargetRole};
    use arka_time::{SignedDuration, Timestamp};
    use async_trait::async_trait;
    use futures::executor::block_on;
    use tokio_util::sync::CancellationToken;

    use super::super::dedup::{
        DedupOpenError, DedupRepositories, DedupWriteRequest, DedupWriter, ReplicateError,
        ReplicateRequest, ReplicatedCopy, TreeAdoption,
    };
    use super::super::ports::CompactionReason;
    use super::{
        CopySynchronizer, NoProgress, QuotaPolicyDto, TransferModeDto, World, quota, set_quota,
        world,
    };
    use crate::ops::ports::RepositoryScan;
    use crate::ports::{
        ArchiveEntries, ArchiveError, PlanRepository, StoreError, TransferContext,
        VersionRepository,
    };
    use crate::testing::fake_sha256;

    /// A repository service that copies trees on request: some come back with another
    /// SHA-256 (not verified in the new destination), some cannot be read in the source.
    #[derive(Default)]
    struct Repos {
        wrong: Mutex<HashSet<String>>,
        unreadable: Mutex<HashSet<String>>,
        copied: Mutex<Vec<(DestinationId, DestinationId, String)>>,
        deleted: Mutex<Vec<(DestinationId, String)>>,
        space: Mutex<Option<arka_domain::services::RepositorySpace>>,
        space_reads: AtomicUsize,
    }

    #[async_trait]
    impl DedupRepositories for Repos {
        async fn begin_write(
            &self,
            _destination: &Destination,
            _request: DedupWriteRequest,
        ) -> Result<Box<dyn DedupWriter>, DedupOpenError> {
            Err(DedupOpenError::Format("not in these tests".into()))
        }
        async fn open_version(
            &self,
            _destination: &Destination,
            _tree: &RepositoryPath,
            _sha256: &Sha256,
            _ctx: &TransferContext,
        ) -> Result<Box<dyn ArchiveEntries>, ArchiveError> {
            Err(ArchiveError::Io("not in these tests".into()))
        }
        async fn adopt(
            &self,
            _destination: &Destination,
            _folder: &str,
            _run: RunId,
            _known: &HashSet<String>,
        ) -> Result<TreeAdoption, StoreError> {
            Ok(TreeAdoption::Nothing)
        }
        async fn scan(
            &self,
            _destination: &Destination,
            _folders: &[String],
        ) -> Result<RepositoryScan, StoreError> {
            Ok(RepositoryScan::default())
        }
        async fn delete_tree(
            &self,
            destination: &Destination,
            tree: &RepositoryPath,
        ) -> Result<bool, StoreError> {
            self.deleted
                .lock()
                .unwrap()
                .push((destination.id(), tree.as_str().to_owned()));
            Ok(true)
        }
        async fn space(
            &self,
            _destination: &Destination,
            _trees: &std::collections::HashMap<String, (VersionId, arka_domain::shared::PlanId)>,
        ) -> Result<Option<arka_domain::services::RepositorySpace>, StoreError> {
            self.space_reads.fetch_add(1, Ordering::SeqCst);
            Ok(self.space.lock().unwrap().clone())
        }
        async fn replicate(
            &self,
            from: &Destination,
            to: &Destination,
            request: ReplicateRequest,
            _ctx: &TransferContext,
        ) -> Result<ReplicatedCopy, ReplicateError> {
            let tree = request.tree.as_str().to_owned();
            if self.unreadable.lock().unwrap().contains(&tree) {
                return Err(ReplicateError::Source(StoreError::NotFound(tree)));
            }
            self.copied
                .lock()
                .unwrap()
                .push((from.id(), to.id(), tree.clone()));
            let sha = if self.wrong.lock().unwrap().contains(&tree) {
                fake_sha256(b"another tree")
            } else {
                request.sha256
            };
            Ok(ReplicatedCopy {
                file: request.tree,
                stored_size: ByteSize::new(500),
                stored_sha256: sha,
                key: None,
                chunks_sent: 1,
                chunks_present: 3,
                pack_bytes_sent: 400,
                already_there: false,
            })
        }
    }

    fn dedup_version(w: &World, day: i64, pending_in: Option<DestinationId>) -> BackupVersion {
        let created = Timestamp::now() - SignedDuration::from_hours(24 * (20 - day));
        let file = RepositoryPath::new(format!("web-01/db-shop/v{day}.tree.zst")).unwrap();
        w.env.store.put_file(file.as_str(), b"tree");
        let stats = DedupStats::new(DedupStatsParts {
            logical_bytes: ByteSize::new(4000),
            new_raw_bytes: ByteSize::new(1000),
            new_stored_bytes: ByteSize::new(1000),
            reused_bytes: ByteSize::new(3000),
            files_read: 1,
            files_reused: 0,
            chunks_total: 4,
            chunks_new: 1,
            key: DedupKeyId::from_bytes([4; 8]),
            parent: None,
        })
        .unwrap();
        let mut v = BackupVersion::record(
            NewVersion {
                id: VersionId::new(),
                plan: w.plan.id(),
                server: w.plan.server_id(),
                run: RunId::new(),
                kind: w.plan.source().kind(),
                created_at: created,
                file,
                original_size: ByteSize::new(4000),
                stored_size: ByteSize::new(1000),
                sha256: fake_sha256(format!("tree {day}").as_bytes()),
                contents: ContentsSummary::Files {
                    files: 1,
                    directories: 0,
                    breakdown: vec![],
                },
                warnings: 0,
                dedup: Some(stats),
            },
            created,
        );
        if let Some(d) = pending_in {
            v.copy_pending(d, TargetRole::Copy, created).unwrap();
        }
        v.pull_events();
        block_on(w.env.versions.save(&mut v)).unwrap();
        v
    }

    #[test]
    fn the_quota_starts_from_what_the_planner_can_release() {
        let mut w = world();
        let repos = Arc::new(Repos::default());
        w.fakes.ctx.repositories = repos.clone();
        let versions = [
            dedup_version(&w, 1, None),
            dedup_version(&w, 2, None),
            dedup_version(&w, 3, None),
        ];
        // 3.6 GB of trees plus 1.5 GB of garbage: the garbage is what the compaction frees,
        // and the maximum (4 GB) is exceeded only if it is ignored.
        let chunk = |n: u8| arka_domain::shared::ChunkId::from_bytes([n; 32]);
        let mut space = arka_domain::services::RepositorySpace::new();
        for (i, v) in versions.iter().enumerate() {
            let id = chunk(u8::try_from(i + 1).unwrap());
            space.add_chunk(id, ByteSize::new(1_200_000_000));
            // The trees themselves are tiny; the chunks are what the versions share.
            space.add_tree(v.id(), w.plan.id(), ByteSize::new(10), [id]);
        }
        space.add_chunk(chunk(9), ByteSize::new(1_500_000_000));
        *repos.space.lock().unwrap() = Some(space);
        set_quota(
            &w,
            w.fakes.this_mac(),
            Some(quota(4, QuotaPolicyDto::FreeOldest)),
        );
        let sync = CopySynchronizer::new(w.fakes.ctx.clone(), Arc::new(NoProgress));
        let report = block_on(sync.deliver(w.fakes.this_mac(), &CancellationToken::new())).unwrap();
        assert_eq!(report.quota_freed, 0);
        assert!(
            !w.fakes
                .destinations
                .get_now(w.fakes.this_mac())
                .is_quota_exceeded(),
            "the garbage the compaction frees is not a false alarm"
        );
    }

    #[test]
    fn the_synchronizer_delivers_a_pending_dedup_copy_from_the_primary() {
        let mut w = world();
        let repos = Arc::new(Repos::default());
        w.fakes.ctx.repositories = repos.clone();
        let (usb, _) = w.fakes.seed_usb(&w.env, "Pendrive", "1234-ABCD");
        let mut plan = w.env.plan(w.plan.id());
        plan.change_targets(
            PlanTargets::new(vec![
                PlanTarget::primary(w.fakes.this_mac()),
                PlanTarget::copy(usb.id()),
            ])
            .unwrap(),
            Timestamp::now(),
        )
        .unwrap();
        block_on(PlanRepository::save(&*w.env.plans, &mut plan)).unwrap();
        let delivered = dedup_version(&w, 1, Some(usb.id()));
        let unreadable = dedup_version(&w, 2, Some(usb.id()));
        repos
            .unreadable
            .lock()
            .unwrap()
            .insert(unreadable.file().as_str().to_owned());

        let sync = CopySynchronizer::new(w.fakes.ctx.clone(), Arc::new(NoProgress));
        let report = block_on(sync.deliver(usb.id(), &CancellationToken::new())).unwrap();
        assert_eq!(report.delivered, 1, "{report:?}");
        assert_eq!(report.still_pending, 1, "no source can give it now");
        let v = w.env.version(delivered.id());
        let copy = v.copy(usb.id()).unwrap();
        assert!(copy.state().is_available(), "{copy:?}");
        assert_eq!(copy.stored_size(), Some(ByteSize::new(500)));
        assert_eq!(
            repos.copied.lock().unwrap().as_slice(),
            &[(
                w.fakes.this_mac(),
                usb.id(),
                delivered.file().as_str().to_owned()
            )],
            "read from the primary"
        );
        assert!(
            w.env
                .version(unreadable.id())
                .copy(usb.id())
                .unwrap()
                .state()
                .is_pending()
        );
    }

    #[test]
    fn moving_dedup_versions_never_releases_one_that_is_not_verified() {
        let mut w = world();
        let repos = Arc::new(Repos::default());
        w.fakes.ctx.repositories = repos.clone();
        let (disk, _) = w.disk("Disco nuevo", "NEW-1");
        let good = dedup_version(&w, 1, None);
        let wrong = dedup_version(&w, 2, None);
        let unreadable = dedup_version(&w, 3, None);
        repos
            .wrong
            .lock()
            .unwrap()
            .insert(wrong.file().as_str().to_owned());
        repos
            .unreadable
            .lock()
            .unwrap()
            .insert(unreadable.file().as_str().to_owned());

        let id = w.transfer(disk.id(), TransferModeDto::Move);
        let done = w.run_transfer(id);
        assert_eq!(done.copied, 1, "{done:?}");
        assert_eq!(done.failed, 2, "{done:?}");
        assert_eq!(done.released, 1, "{done:?}");
        let mac = w.fakes.this_mac();
        // The verified one moved: its tree in the source deleted through the repository.
        let v = w.env.version(good.id());
        assert!(v.copy(disk.id()).unwrap().state().is_available());
        assert!(v.copy(mac).unwrap().state().is_deleted());
        assert_eq!(
            repos.deleted.lock().unwrap().as_slice(),
            &[(mac, good.file().as_str().to_owned())],
            "only the verified tree left the source"
        );
        // The others stay in the source.
        for kept in [&wrong, &unreadable] {
            let v = w.env.version(kept.id());
            assert!(
                v.copy(mac).unwrap().state().is_available(),
                "{} kept",
                kept.file()
            );
            assert!(!v.copy(disk.id()).is_some_and(|c| c.state().is_available()));
        }
        // Their packs are freed by a compaction of the source.
        assert!(
            w.fakes
                .compaction
                .requests
                .lock()
                .unwrap()
                .contains(&(mac, CompactionReason::Manual))
        );
    }

    #[test]
    fn the_dedup_repository_shows_physical_against_logical_space() {
        use crate::storage::queries::GetDedupRepository;
        let mut w = world();
        let repos = Arc::new(Repos::default());
        w.fakes.ctx.repositories = repos.clone();
        let mac = w.fakes.this_mac().to_string();
        let ask = |w: &World| {
            block_on(w.fakes.queries(&w.env).ask(GetDedupRepository {
                destination_id: mac.clone(),
            }))
            .unwrap()
        };
        // Zip versions only: nothing to show (and nothing read).
        w.versions(1, 1);
        assert_eq!(ask(&w), None);
        assert_eq!(
            repos.space_reads.load(Ordering::SeqCst),
            0,
            "no repository is listed for a destination without incrementals"
        );
        let a = dedup_version(&w, 1, None);
        let b = dedup_version(&w, 2, None);
        // The repository cannot be read now: the registry still says what it keeps.
        let unread = ask(&w).expect("it keeps incremental versions");
        assert_eq!(unread.versions, 2);
        assert_eq!(unread.logical_bytes, 8000);
        assert_eq!(unread.physical_bytes, None);
        assert_eq!(unread.plans[0].attributed_bytes, None);
        // Two trees sharing a chunk, and a chunk no tree uses (garbage).
        let chunk = |n: u8| arka_domain::shared::ChunkId::from_bytes([n; 32]);
        let mut space = arka_domain::services::RepositorySpace::new();
        for n in 1..=3 {
            space.add_chunk(chunk(n), ByteSize::new(100));
        }
        space.add_tree(a.id(), w.plan.id(), ByteSize::new(10), [chunk(1), chunk(2)]);
        space.add_tree(b.id(), w.plan.id(), ByteSize::new(10), [chunk(1)]);
        *repos.space.lock().unwrap() = Some(space);
        let read = ask(&w).unwrap();
        assert_eq!(read.physical_bytes, Some(320));
        assert_eq!(read.garbage_bytes, Some(100));
        assert_eq!(read.plans.len(), 1);
        assert_eq!(read.plans[0].attributed_bytes, Some(220));
        assert_eq!(read.plans[0].versions, 2);
        assert_eq!(
            repos.space_reads.load(Ordering::SeqCst),
            2,
            "one read for the first query, one for the second (the fake has no cache)"
        );
    }
}
