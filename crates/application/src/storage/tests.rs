//! Tests of the Storage context: `Storing` with copies, the primary unavailable, removable
//! sources, the synchronizer and the handlers.

#![allow(clippy::unwrap_used)]

use arka_time::{SignedDuration, Timestamp};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use arka_domain::catalog::CopyState;
use arka_domain::execution::{RunState, SkipReason};
use arka_domain::inventory::Access;
use arka_domain::storage::{DestinationStatus, RelativePath, VolumeUuid};
use arka_domain::tasks::{
    PlanTarget, PlanTargets, RemotePath, RetentionPolicy, Schedule, Source, VolumeRef,
};
use futures::executor::block_on;
use pretty_assertions::assert_eq;
use tokio_util::sync::CancellationToken;

use super::commands::{
    AddDestination, ChangePlanTargets, DeliverPendingCopies, DestinationObservation,
    EjectDestination, ObserveDestination, RemoveDestination, TestDestination,
};
use super::dto::{DestinationKindDto, DestinationLocationInput};
use super::queries::{DetectVolumes, GetDestinationDetail, ListDestinations, LocateVolume};
use super::sync::{CopySynchronizer, NoProgress};
use super::testing::{StorageFakes, usb_volume};
use crate::commands::inputs::{TargetInput, TargetRoleInput};
use crate::dto::LineState;
use crate::execution::RunOutcome;
use crate::ports::StoreError;
use crate::testing::{TestEnv, mysql_access};

fn env_with_plan() -> (TestEnv, StorageFakes, arka_domain::tasks::BackupPlan) {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    env.secrets.insert("arka/web-01/mysql", "pw");
    let plan = env.seed_db_plan(&server, "shop");
    let fakes = StorageFakes::new(&env);
    (env, fakes, plan)
}

fn with_targets(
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

fn run(
    env: &TestEnv,
    fakes: &StorageFakes,
    plan: &arka_domain::tasks::BackupPlan,
) -> (arka_domain::shared::RunId, RunOutcome) {
    let id = env.queue_run(plan);
    let pipeline = env.pipeline().with_storage(fakes.ctx.clone());
    (
        id,
        block_on(pipeline.execute(id, CancellationToken::new())).unwrap(),
    )
}

#[test]
fn storing_delivers_to_the_primary_and_the_copies() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, usb_store) = fakes.seed_usb(&env, "Pendrive azul", "1234-ABCD");
    let plan = with_targets(
        &env,
        &plan,
        vec![
            PlanTarget::primary(fakes.this_mac()),
            PlanTarget::copy(usb.id()),
        ],
    );
    let (_, outcome) = run(&env, &fakes, &plan);
    let RunOutcome::Succeeded { version, .. } = outcome else {
        panic!("expected success, got {outcome:?}");
    };
    let v = env.version(version);
    assert_eq!(v.copies().len(), 2);
    assert!(v.copy(fakes.this_mac()).unwrap().state().is_available());
    assert!(v.copy(usb.id()).unwrap().state().is_available());
    assert_eq!(usb_store.zips(), vec![v.file().to_string()]);
    assert_eq!(env.store.zip_files(), vec![v.file().to_string()]);
    assert!(env.store.staging_is_empty());
    assert_eq!(env.events_named("VersionCopyStored"), 2);
    let delivered = fakes.observer.delivered.lock().unwrap().clone();
    assert_eq!(delivered, vec![fakes.this_mac(), usb.id()]);
}

#[test]
fn an_unplugged_copy_stays_pending_and_the_run_succeeds() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, usb_store) = fakes.seed_usb(&env, "Pendrive azul", "1234-ABCD");
    usb_store.unplug();
    let plan = with_targets(
        &env,
        &plan,
        vec![
            PlanTarget::primary(fakes.this_mac()),
            PlanTarget::copy(usb.id()),
        ],
    );
    let (id, outcome) = run(&env, &fakes, &plan);
    assert!(matches!(outcome, RunOutcome::Succeeded { .. }));
    assert_eq!(env.run(id).state(), RunState::Succeeded);
    let v = env.versions.all().pop().unwrap();
    assert!(v.copy(usb.id()).unwrap().state().is_pending());
    assert!(v.status().is_available());
    assert_eq!(env.events_named("VersionCopyPending"), 1);

    // Plugged in: the synchronizer delivers it from Este Mac.
    usb_store.plug();
    let sync = CopySynchronizer::new(fakes.ctx.clone(), std::sync::Arc::new(NoProgress));
    let report = block_on(sync.deliver(usb.id(), &CancellationToken::new())).unwrap();
    assert_eq!(report.delivered, 1);
    let v = env.version(v.id());
    assert!(v.copy(usb.id()).unwrap().state().is_available());
    assert_eq!(usb_store.zips(), vec![v.file().to_string()]);
    // A second pass has nothing left.
    let again = block_on(sync.deliver(usb.id(), &CancellationToken::new())).unwrap();
    assert_eq!(again.delivered, 0);
}

#[test]
fn a_failed_copy_never_fails_the_run() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, usb_store) = fakes.seed_usb(&env, "Pendrive azul", "1234-ABCD");
    usb_store.fail_next(StoreError::TooLarge("6,2 GB".into()));
    let plan = with_targets(
        &env,
        &plan,
        vec![
            PlanTarget::primary(fakes.this_mac()),
            PlanTarget::copy(usb.id()),
        ],
    );
    let (_, outcome) = run(&env, &fakes, &plan);
    assert!(matches!(outcome, RunOutcome::Succeeded { .. }));
    let v = env.versions.all().pop().unwrap();
    let CopyState::Failed { code, message } = v.copy(usb.id()).unwrap().state().clone() else {
        panic!("expected a failed copy");
    };
    assert_eq!(code, "FileTooLarge");
    assert!(message.contains("FAT32"), "{message}");
    assert_eq!(env.events_named("VersionCopyFailed"), 1);
}

#[test]
fn fat32_refuses_versions_over_4_gb() {
    let store = super::testing::FakeCopyStore::new(
        std::sync::Arc::new(crate::testing::MemoryStorage::default()),
        "/Volumes/USB",
    )
    .fat32();
    assert_eq!(
        crate::ports::DestinationStore::file_system(&store),
        Some(arka_domain::storage::FileSystemKind::Fat32)
    );
    let e = StoreError::TooLarge("x".into());
    assert!(!e.is_transient());
    assert_eq!(e.code(), "FileTooLarge");
}

#[test]
fn an_unavailable_primary_fails_in_preparing() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, usb_store) = fakes.seed_usb(&env, "Disco SSD", "AAAA-BBBB");
    usb_store.unplug();
    let plan = with_targets(&env, &plan, vec![PlanTarget::primary(usb.id())]);
    let (id, outcome) = run(&env, &fakes, &plan);
    let RunOutcome::Failed(error) = outcome else {
        panic!("expected a failure, got {outcome:?}");
    };
    assert_eq!(error.code().as_str(), "DestinationUnavailable");
    assert!(error.message().contains("Disco SSD"));
    assert!(!error.is_transient());
    let run = env.run(id);
    assert_eq!(
        run.phases().first().map(|p| p.phase()),
        Some(arka_domain::execution::RunPhase::Preparing)
    );
    assert!(env.versions.all().is_empty());
    assert!(env.store.staging_is_empty());
}

#[test]
fn an_absent_source_volume_skips_the_run() {
    let env = TestEnv::new();
    let server = env.seed_server("Este Mac", vec![Access::local()]);
    let fakes = StorageFakes::new(&env);
    let source = Source::Files {
        access: arka_domain::inventory::AccessKind::Local,
        root: RemotePath::new("/Volumes/FOTOS/Fotos").unwrap(),
        include: vec![],
        exclude: vec![],
        follow_symlinks: false,
        preserve_metadata: true,
        volume: Some(
            VolumeRef::new(
                VolumeUuid::new("F0705").unwrap(),
                RelativePath::new("Fotos").unwrap(),
                "FOTOS",
            )
            .unwrap(),
        ),
        selection: arka_domain::tasks::FileSelectionOptions::default(),
        docker_volume: None,
    };
    let plan = env.seed_source_plan(&server, "fotos", source);
    let (id, outcome) = run(&env, &fakes, &plan);
    assert_eq!(outcome, RunOutcome::Skipped);
    let run_state = env.run(id);
    assert_eq!(run_state.state(), RunState::Skipped);
    assert_eq!(
        run_state.skip_reason(),
        Some(SkipReason::SourceVolumeAbsent)
    );
    assert_eq!(env.events_named("RunFailed"), 0);
    assert_eq!(env.events_named("VersionDeleted"), 0);

    // Plugged in at another mount point: the run reads it there.
    let mut volume = usb_volume("F0705", "FOTOS 1");
    volume.mount_point = "/Volumes/FOTOS 1".into();
    fakes.volumes.mount(volume);
    env.files.add_file("/Volumes/FOTOS 1/Fotos/a.jpg", b"jpeg");
    let (_, outcome) = run(&env, &fakes, &plan);
    let RunOutcome::Succeeded { version, .. } = outcome else {
        panic!("expected success, got {outcome:?}");
    };
    assert!(matches!(
        env.version(version).contents(),
        arka_domain::catalog::ContentsSummary::Files { files: 1, .. }
    ));
}

#[test]
fn retention_runs_per_destination_and_waits_for_disconnected_ones() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, usb_store) = fakes.seed_usb(&env, "Pendrive azul", "1234-ABCD");
    let keep_one = RetentionPolicy::new(
        std::num::NonZeroU32::new(1),
        None,
        None,
        None,
        std::num::NonZeroU32::MIN,
    )
    .unwrap();
    let plan = with_targets(
        &env,
        &plan,
        vec![
            PlanTarget::primary(fakes.this_mac()),
            PlanTarget::copy(usb.id()).with_retention(Some(keep_one)),
        ],
    );
    for _ in 0..3 {
        env.clock.advance(SignedDuration::from_hours(1));
        let (_, outcome) = run(&env, &fakes, &plan);
        assert!(matches!(outcome, RunOutcome::Succeeded { .. }));
    }
    // Este Mac keeps the plan's policy (basic: 7), the pen drive only one.
    assert_eq!(env.store.zip_files().len(), 3);
    assert_eq!(usb_store.zips().len(), 1);
    let versions = env.versions.all();
    assert!(versions.iter().all(|v| v.status().is_available()));
    assert_eq!(
        versions
            .iter()
            .filter(|v| v.copy(usb.id()).is_some_and(|c| c.state().is_deleted()))
            .count(),
        2
    );
}

#[test]
fn a_working_destination_clears_a_sticky_error() {
    let (env, fakes, _) = env_with_plan();
    let (usb, _) = fakes.seed_usb(&env, "Pendrive azul", "1234-ABCD");
    let bus = fakes.commands(&env);
    let queries = fakes.queries(&env);
    block_on(bus.dispatch(ObserveDestination {
        destination: usb.id(),
        observation: DestinationObservation::Unavailable {
            code: "DestinationUnavailable".into(),
            message: "No se pudo escribir".into(),
        },
    }))
    .unwrap();
    let list = block_on(queries.ask(ListDestinations {})).unwrap();
    assert_eq!(
        list.iter()
            .find(|d| d.id == usb.id().to_string())
            .unwrap()
            .line_state,
        LineState::Error
    );
    // A correct delivery (or a periodic reconcile of the mounted volume) marks it connected
    // again: the error must not stay sticky.
    block_on(bus.dispatch(ObserveDestination {
        destination: usb.id(),
        observation: DestinationObservation::Connected,
    }))
    .unwrap();
    let list = block_on(queries.ask(ListDestinations {})).unwrap();
    assert_eq!(
        list.iter()
            .find(|d| d.id == usb.id().to_string())
            .unwrap()
            .line_state,
        LineState::Healthy
    );
}

#[test]
fn add_list_and_remove_destinations() {
    let (env, fakes, plan) = env_with_plan();
    fakes.volumes.mount(usb_volume("1234-ABCD", "KINGSTON"));
    let bus = fakes.commands(&env);
    let queries = fakes.queries(&env);
    let id = block_on(bus.dispatch(AddDestination {
        name: "Pendrive azul".into(),
        kind: DestinationKindDto::UsbStick,
        location: DestinationLocationInput::Volume {
            volume_uuid: "1234-abcd".into(),
            root: "Arka".into(),
            share: None,
        },
    }))
    .unwrap();
    let added = fakes.destinations.get_now(id.parse().unwrap());
    assert!(added.status().is_connected(), "mounted when added");
    // The name is unique.
    let dup = block_on(bus.dispatch(AddDestination {
        name: "pendrive AZUL".into(),
        kind: DestinationKindDto::UsbStick,
        location: DestinationLocationInput::Volume {
            volume_uuid: "1234-ABCD".into(),
            root: String::new(),
            share: None,
        },
    }))
    .unwrap_err();
    assert_eq!(dup.code(), "name_taken");

    let list = block_on(queries.ask(ListDestinations {})).unwrap();
    assert_eq!(list.len(), 2);
    assert!(list[0].is_default);
    let usb = list.iter().find(|d| d.id == id).unwrap();
    assert_eq!(usb.line_state, LineState::Healthy);
    let volumes = block_on(queries.ask(DetectVolumes {})).unwrap();
    assert_eq!(volumes[0].destination_id.as_deref(), Some(id.as_str()));

    // Used by a plan: it cannot be removed.
    block_on(bus.dispatch(ChangePlanTargets {
        plan_id: plan.id().to_string(),
        targets: vec![
            TargetInput {
                destination_id: fakes.this_mac().to_string(),
                role: TargetRoleInput::Primary,
                retention: None,
            },
            TargetInput {
                destination_id: id.clone(),
                role: TargetRoleInput::Copy,
                retention: None,
            },
        ],
    }))
    .unwrap();
    assert_eq!(env.events_named("TargetsChanged"), 1);
    let err = block_on(bus.dispatch(RemoveDestination {
        destination_id: id.clone(),
    }))
    .unwrap_err();
    assert_eq!(err.message_key(), "errors.validation.destinationInUse");
    // The default destination cannot be removed either.
    let err = block_on(bus.dispatch(RemoveDestination {
        destination_id: fakes.this_mac().to_string(),
    }))
    .unwrap_err();
    assert_eq!(err.message_key(), "errors.validation.defaultDestination");

    // Unplugged: the line goes offline.
    fakes
        .volumes
        .unmount(&VolumeUuid::new("1234-ABCD").unwrap());
    let list = block_on(queries.ask(ListDestinations {})).unwrap();
    assert_eq!(
        list.iter().find(|d| d.id == id).unwrap().line_state,
        LineState::Offline
    );
}

#[test]
fn targets_are_validated() {
    let (env, fakes, plan) = env_with_plan();
    let bus = fakes.commands(&env);
    let target = |id: String, role| TargetInput {
        destination_id: id,
        role,
        retention: None,
    };
    let no_primary = block_on(bus.dispatch(ChangePlanTargets {
        plan_id: plan.id().to_string(),
        targets: vec![target(fakes.this_mac().to_string(), TargetRoleInput::Copy)],
    }))
    .unwrap_err();
    assert_eq!(no_primary.code(), "validation");
    let unknown = block_on(bus.dispatch(ChangePlanTargets {
        plan_id: plan.id().to_string(),
        targets: vec![target(
            arka_domain::shared::DestinationId::new().to_string(),
            TargetRoleInput::Primary,
        )],
    }))
    .unwrap_err();
    assert_eq!(unknown.message_key(), "errors.validation.invalidTargets");
}

#[test]
fn a_source_volume_cannot_be_a_destination_of_its_plan() {
    let env = TestEnv::new();
    let server = env.seed_server("Este Mac", vec![Access::local()]);
    let fakes = StorageFakes::new(&env);
    let (usb, _) = fakes.seed_usb(&env, "FOTOS", "F0705");
    let source = Source::Files {
        access: arka_domain::inventory::AccessKind::Local,
        root: RemotePath::new("/Volumes/FOTOS/Fotos").unwrap(),
        include: vec![],
        exclude: vec![],
        follow_symlinks: false,
        preserve_metadata: true,
        volume: Some(
            VolumeRef::new(
                VolumeUuid::new("F0705").unwrap(),
                RelativePath::new("Fotos").unwrap(),
                "FOTOS",
            )
            .unwrap(),
        ),
        selection: arka_domain::tasks::FileSelectionOptions::default(),
        docker_volume: None,
    };
    let plan = env.seed_source_plan(&server, "fotos", source);
    let err = block_on(fakes.commands(&env).dispatch(ChangePlanTargets {
        plan_id: plan.id().to_string(),
        targets: vec![TargetInput {
            destination_id: usb.id().to_string(),
            role: TargetRoleInput::Primary,
            retention: None,
        }],
    }))
    .unwrap_err();
    assert_eq!(
        err.message_key(),
        "errors.validation.sourceVolumeIsDestination"
    );
    // «Al conectarlo» needs a removable source; this one has it.
    let mut stored = env.plan(plan.id());
    stored
        .reschedule(
            Schedule::when_connected(),
            arka_domain::tasks::MisfirePolicy::RunOnce,
            env.clock.now(),
        )
        .unwrap();
    assert!(!stored.is_scheduled(), "fired by the mount, not by time");
}

#[test]
fn eject_waits_for_the_writes_and_unmounts() {
    let (env, fakes, _) = env_with_plan();
    let (usb, _) = fakes.seed_usb(&env, "Pendrive azul", "1234-ABCD");
    let report = block_on(fakes.commands(&env).dispatch(EjectDestination {
        destination_id: usb.id().to_string(),
    }))
    .unwrap();
    assert!(report.ejected);
    assert_eq!(fakes.stores.idle_waits.load(Ordering::SeqCst), 1);
    assert_eq!(fakes.volumes.ejected.lock().unwrap().len(), 1);
    assert!(super::ports::VolumeWatcher::mounted(&*fakes.volumes).is_empty());
    // Este Mac has no volume of its own to eject.
    let err = block_on(fakes.commands(&env).dispatch(EjectDestination {
        destination_id: fakes.this_mac().to_string(),
    }))
    .unwrap_err();
    assert_eq!(err.code(), "unavailable");
}

#[test]
fn deliver_now_test_and_detail() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, usb_store) = fakes.seed_usb(&env, "Pendrive azul", "1234-ABCD");
    usb_store.unplug();
    let plan = with_targets(
        &env,
        &plan,
        vec![
            PlanTarget::primary(fakes.this_mac()),
            PlanTarget::copy(usb.id()),
        ],
    );
    run(&env, &fakes, &plan);
    let bus = fakes.commands(&env);
    let request = block_on(bus.dispatch(DeliverPendingCopies {
        destination_id: Some(usb.id().to_string()),
    }))
    .unwrap();
    assert_eq!(request.pending, 1);
    assert_eq!(
        fakes.sync.pokes.lock().unwrap().clone(),
        vec![Some(usb.id())]
    );

    let detail = block_on(fakes.queries(&env).ask(GetDestinationDetail {
        destination_id: usb.id().to_string(),
    }))
    .unwrap();
    assert_eq!(detail.pending.len(), 1);
    assert_eq!(detail.plans.len(), 1);
    assert_eq!(detail.plans[0].role, "copy");
    assert_eq!(detail.destination.pending, 1);

    // "Probar" with the pen drive unplugged: disconnected.
    let test = block_on(bus.dispatch(TestDestination {
        destination_id: Some(usb.id().to_string()),
        draft: None,
        measure: false,
    }))
    .unwrap();
    assert!(!test.ok);
    assert!(matches!(
        fakes.destinations.get_now(usb.id()).status(),
        DestinationStatus::Disconnected { .. }
    ));
    usb_store.plug();
    let test = block_on(bus.dispatch(TestDestination {
        destination_id: Some(usb.id().to_string()),
        draft: None,
        measure: false,
    }))
    .unwrap();
    assert!(test.ok);
    assert!(fakes.destinations.get_now(usb.id()).status().is_connected());
}

#[test]
fn locate_volume_for_removable_sources() {
    let (env, fakes, _) = env_with_plan();
    fakes.volumes.mount(usb_volume("F0705", "FOTOS"));
    let q = fakes.queries(&env);
    let found = block_on(q.ask(LocateVolume {
        path: "/Volumes/FOTOS/Fotos/2026".into(),
    }))
    .unwrap();
    assert!(found.removable);
    assert_eq!(found.relative_root, "Fotos/2026");
    assert_eq!(found.volume.unwrap().uuid, "F0705");
    let none = block_on(q.ask(LocateVolume {
        path: "/Users/ana/Documents".into(),
    }))
    .unwrap();
    assert!(none.volume.is_none());
}

#[test]
fn deleted_while_away_and_orphans_are_cleaned_on_return() {
    let (env, fakes, plan) = env_with_plan();
    let (usb, usb_store) = fakes.seed_usb(&env, "Pendrive azul", "1234-ABCD");
    let plan = with_targets(
        &env,
        &plan,
        vec![
            PlanTarget::primary(fakes.this_mac()),
            PlanTarget::copy(usb.id()),
        ],
    );
    let (_, outcome) = run(&env, &fakes, &plan);
    let RunOutcome::Succeeded { version, .. } = outcome else {
        panic!("expected success");
    };
    // Deleted by hand while the pen drive was unplugged: the file stays there.
    usb_store.unplug();
    let mut v = env.version(version);
    v.delete(
        arka_domain::catalog::DeletionReason::Manual,
        env.clock.now(),
    )
    .unwrap();
    block_on(crate::ports::VersionRepository::save(
        &*env.versions,
        &mut v,
    ))
    .unwrap();
    // A kill -9 left a `.partial`.
    usb_store.put_orphan(&format!("{}/x.zip.partial", plan.repo_subdir()));
    usb_store.plug();
    let sync = CopySynchronizer::new(fakes.ctx.clone(), std::sync::Arc::new(NoProgress));
    let report = block_on(sync.deliver(usb.id(), &CancellationToken::new())).unwrap();
    assert_eq!(report.purged, 1);
    assert_eq!(report.orphans, 1);
    assert!(usb_store.zips().is_empty());
    assert_eq!(usb_store.orphans(), 0);
}

#[test]
fn a_remote_destination_asks_to_trust_its_host_key_first() {
    use arka_domain::inventory::Host;
    use arka_domain::storage::{
        Destination, DestinationKind, DestinationLocation, DestinationName,
    };

    use super::commands::TrustDestinationHostKey;
    use crate::ports::AccessTestReport;
    use crate::testing::{FINGERPRINT, sftp_access};

    let (env, fakes, _) = env_with_plan();
    env.secrets.insert("arka/web-01/sftp", "pw");
    let mut nas = Destination::add(
        arka_domain::shared::DestinationId::new(),
        DestinationName::new("NAS oficina").unwrap(),
        DestinationKind::Sftp,
        DestinationLocation::Remote {
            host: Host::parse("nas.local").unwrap(),
            access: sftp_access(None),
            root: RemotePath::new("/backups").unwrap(),
        },
        env.clock.now(),
    )
    .unwrap();
    nas.pull_events();
    fakes.destinations.insert(nas.clone());
    fakes.stores.add(
        nas.id(),
        Arc::new(super::testing::FakeCopyStore::new(env.store.clone(), "/backups").remote()),
    );
    env.tester.respond(Ok(AccessTestReport {
        latency_ms: 3,
        server_version: None,
        host_key: Some(arka_domain::inventory::HostKeyFingerprint::new(FINGERPRINT).unwrap()),
        authenticated: true,
        jump: false,
    }));
    let bus = fakes.commands(&env);
    let test = || {
        block_on(bus.dispatch(TestDestination {
            destination_id: Some(nas.id().to_string()),
            draft: None,
            measure: false,
        }))
        .unwrap()
    };
    let first = test();
    assert!(!first.ok);
    assert_eq!(first.code.as_deref(), Some("hostKeyUnknown"));
    assert_eq!(first.host_key.as_deref(), Some(FINGERPRINT));
    block_on(bus.dispatch(TrustDestinationHostKey {
        destination_id: nas.id().to_string(),
        fingerprint: FINGERPRINT.into(),
    }))
    .unwrap();
    let trusted = fakes.destinations.get_now(nas.id());
    assert!(matches!(
        trusted.location(),
        DestinationLocation::Remote {
            access: Access::Sftp {
                host_key: Some(_),
                ..
            },
            ..
        }
    ));
    let second = test();
    assert!(second.ok, "{second:?}");
    assert_eq!(
        fakes.sync.pokes.lock().unwrap().len(),
        2,
        "trust and test deliver"
    );
}

#[test]
fn cloud_destinations_keep_their_secrets_in_the_keychain() {
    use super::commands::UpdateDestination;
    use super::dto::{DestinationGroupDto, S3ProviderDto};
    use secrecy::SecretString;
    let (env, fakes, _plan) = env_with_plan();
    let bus = fakes.commands(&env);
    let queries = fakes.queries(&env);
    let s3 = |secret: Option<&str>| DestinationLocationInput::S3 {
        provider: S3ProviderDto::CloudflareR2,
        endpoint: Some("https://acc123.r2.cloudflarestorage.com".into()),
        region: "auto".into(),
        bucket: "arka-offsite".into(),
        prefix: "copias/arka".into(),
        path_style: false,
        access_key: "AKR2".into(),
        secret_key: secret.map(|s| SecretString::from(s.to_owned())),
    };
    // A new destination needs its secret key.
    let err = block_on(bus.dispatch(AddDestination {
        name: "R2 · offsite".into(),
        kind: DestinationKindDto::S3Compatible,
        location: s3(None),
    }))
    .unwrap_err();
    assert_eq!(err.code(), "validation");
    let id = block_on(bus.dispatch(AddDestination {
        name: "R2 · offsite".into(),
        kind: DestinationKindDto::S3Compatible,
        location: s3(Some("r2-secret")),
    }))
    .unwrap();
    let reference = format!("arka/{id}/s3/secret");
    assert_eq!(
        env.secrets.get_sync(&reference).as_deref(),
        Some("r2-secret")
    );
    let list = block_on(queries.ask(ListDestinations {})).unwrap();
    let r2 = list.iter().find(|d| d.id == id).unwrap();
    assert_eq!(r2.kind, DestinationKindDto::S3Compatible);
    assert_eq!(r2.group, DestinationGroupDto::Cloud);
    assert_eq!(r2.location.provider, Some(S3ProviderDto::CloudflareR2));
    assert_eq!(r2.location.bucket.as_deref(), Some("arka-offsite"));
    assert_eq!(r2.location.user.as_deref(), Some("AKR2"));
    assert_eq!(r2.location.describe(), "s3://arka-offsite/copias/arka");
    // Editing without a secret keeps the stored one; a new one replaces it.
    block_on(bus.dispatch(UpdateDestination {
        destination_id: id.clone(),
        name: "R2".into(),
        kind: DestinationKindDto::S3Compatible,
        location: Some(s3(None)),
    }))
    .unwrap();
    assert_eq!(
        env.secrets.get_sync(&reference).as_deref(),
        Some("r2-secret")
    );
    block_on(bus.dispatch(UpdateDestination {
        destination_id: id.clone(),
        name: "R2".into(),
        kind: DestinationKindDto::S3Compatible,
        location: Some(s3(Some("rotated"))),
    }))
    .unwrap();
    assert_eq!(env.secrets.get_sync(&reference).as_deref(), Some("rotated"));
    // A provider other than Amazon needs its endpoint; TLS is required off this computer.
    let mut no_endpoint = s3(Some("x"));
    if let DestinationLocationInput::S3 { endpoint, .. } = &mut no_endpoint {
        *endpoint = None;
    }
    assert!(
        block_on(bus.dispatch(AddDestination {
            name: "Sin endpoint".into(),
            kind: DestinationKindDto::S3Compatible,
            location: no_endpoint,
        }))
        .is_err()
    );
    let dav = |url: &str| DestinationLocationInput::WebDav {
        url: url.into(),
        root: "Arka".into(),
        user: "jose".into(),
        password: Some(SecretString::from("app-password".to_owned())),
    };
    assert!(
        block_on(bus.dispatch(AddDestination {
            name: "Nube en claro".into(),
            kind: DestinationKindDto::WebDav,
            location: dav("http://cloud.example.com/remote.php/dav/files/jose"),
        }))
        .is_err(),
        "plain http to another computer is refused"
    );
    let dav_id = block_on(bus.dispatch(AddDestination {
        name: "Nextcloud".into(),
        kind: DestinationKindDto::WebDav,
        location: dav("https://cloud.example.com/remote.php/dav/files/jose/"),
    }))
    .unwrap();
    let list = block_on(queries.ask(ListDestinations {})).unwrap();
    let nc = list.iter().find(|d| d.id == dav_id).unwrap();
    assert_eq!(nc.group, DestinationGroupDto::Network);
    assert_eq!(
        nc.location.describe(),
        "https://cloud.example.com/remote.php/dav/files/jose/Arka"
    );
    assert_eq!(
        env.secrets
            .get_sync(&format!("arka/{dav_id}/webdav/password"))
            .as_deref(),
        Some("app-password")
    );
    // Removed: its secret leaves the keychain.
    block_on(bus.dispatch(RemoveDestination {
        destination_id: dav_id.clone(),
    }))
    .unwrap();
    assert_eq!(
        env.secrets
            .get_sync(&format!("arka/{dav_id}/webdav/password")),
        None
    );
}

/// Issue #56: `GetDedupRepository` has its own query key. Only a change of the repository
/// (a new copy, a deletion, a compaction, encryption) invalidates it; a status change does
/// not.
#[test]
fn only_repository_changes_invalidate_the_dedup_card() {
    use arka_domain::shared::{ByteSize, DestinationId, PlanId, VersionId};
    use arka_domain::storage::{DestinationKind, DestinationName, StorageEvent};

    let id = DestinationId::new();
    let at = Timestamp::now();
    let connected = StorageEvent::DestinationConnected {
        destination_id: id,
        name: DestinationName::new("USB").unwrap(),
        kind: DestinationKind::UsbStick,
        occurred_at: at,
    };
    let keys = super::invalidated_keys(&connected);
    assert!(
        !keys
            .iter()
            .any(|k| k.first().is_some_and(|p| p == "dedupRepository")),
        "a connection does not change the repository: {keys:?}"
    );

    let stored = StorageEvent::VersionCopyStored {
        version_id: VersionId::new(),
        plan_id: PlanId::new(),
        destination_id: id,
        stored_size: ByteSize::new(10),
        occurred_at: at,
    };
    let keys = super::invalidated_keys(&stored);
    assert!(
        keys.contains(&vec!["dedupRepository".to_owned(), id.to_string()]),
        "a new copy changes the repository: {keys:?}"
    );

    let pruned = StorageEvent::DedupRepositoryPruned {
        destination_id: id,
        name: DestinationName::new("USB").unwrap(),
        packs_deleted: 1,
        packs_repacked: 0,
        bytes_freed: ByteSize::new(10),
        bytes_rewritten: ByteSize::ZERO,
        occurred_at: at,
    };
    assert!(
        super::invalidated_keys(&pruned)
            .contains(&vec!["dedupRepository".to_owned(), id.to_string()])
    );
}
