//! `AlertPolicy`: every kind of SDD §10.10 opens with its event and resolves by itself
//! (except the restores, resolved by hand). The destination kinds (`DestinationDisconnected`,
//! `DestinationError`, `CopyFailed`) are fed by the copy synchronizer; `MissedSchedule` has no event yet.

#![allow(clippy::unwrap_used)]

use arka_time::{SignedDuration, Timestamp};
use pretty_assertions::assert_eq;

use super::*;
use crate::DomainEvent;
use crate::containers::{
    ContainerEvent, ContainerHealth, ContainerId, ContainerName, ContainerState, ImageRef,
    UnreachableKind, UnreachableReason,
};
use crate::execution::{ErrorCode, RunError};
use crate::inventory::{MonitoringMode, ServerHealth};
use crate::ops::space::{SpaceEvent, SpaceLevel, SpacePath, SpaceSubject};
use crate::restore::RestoreEvent;
use crate::shared::{ByteSize, DestinationId, PlanId, RestoreId, RunId, ServerId, VersionId};

fn facts() -> EventFacts {
    EventFacts {
        server_name: Some("web-01".into()),
        plan_name: Some("shop".into()),
        containers_always: true,
        ..EventFacts::default()
    }
}

/// `(kind, severity, opened?)` of each signal.
fn summary(signals: &[AlertSignal]) -> Vec<(AlertKind, Option<Severity>)> {
    signals
        .iter()
        .filter_map(|s| match s {
            AlertSignal::Open { kind, severity, .. } => Some((*kind, Some(*severity))),
            AlertSignal::Resolve { kind, .. } => Some((*kind, None)),
            AlertSignal::ResolveServer { .. } => None,
        })
        .collect()
}

fn failed(plan: PlanId, server: ServerId, code: &str) -> DomainEvent {
    DomainEvent::RunFailed {
        run_id: RunId::new(),
        plan_id: plan,
        server_id: server,
        error: RunError::permanent(ErrorCode::new(code).unwrap(), "Credenciales rechazadas"),
        occurred_at: Timestamp::now(),
    }
}

fn succeeded(plan: PlanId, server: ServerId) -> DomainEvent {
    DomainEvent::RunSucceeded {
        run_id: RunId::new(),
        plan_id: plan,
        server_id: server,
        version_id: VersionId::new(),
        occurred_at: Timestamp::now(),
    }
}

#[test]
fn run_failed_opens_with_names_and_the_next_success_resolves() {
    let mut p = AlertPolicy::new();
    let (plan, server) = (PlanId::new(), ServerId::new());
    let out = p.on_event(&failed(plan, server, "AuthFailed"), &facts());
    assert_eq!(
        summary(&out),
        vec![(AlertKind::RunFailed, Some(Severity::Critical))]
    );
    let AlertSignal::Open {
        subject, params, ..
    } = &out[0]
    else {
        unreachable!()
    };
    assert_eq!(subject, &AlertSubject::Plan { plan, server });
    assert_eq!(params["planName"], "shop");
    assert_eq!(params["serverName"], "web-01");
    assert_eq!(params["message"], "Credenciales rechazadas");
    let out = p.on_event(&succeeded(plan, server), &facts());
    assert!(summary(&out).contains(&(AlertKind::RunFailed, None)));
}

#[test]
fn host_key_changed_is_its_own_kind_resolved_by_confirming() {
    let mut p = AlertPolicy::new();
    let (plan, server) = (PlanId::new(), ServerId::new());
    let out = p.on_event(&failed(plan, server, HOST_KEY_MISMATCH), &facts());
    assert_eq!(
        summary(&out),
        vec![(AlertKind::HostKeyChanged, Some(Severity::Critical))]
    );
    let confirmed = DomainEvent::ServerUpdated {
        server_id: server,
        name: crate::inventory::ServerName::new("web-01").unwrap(),
        host: crate::inventory::Host::parse("10.0.0.1").unwrap(),
        occurred_at: Timestamp::now(),
    };
    assert_eq!(
        summary(&p.on_event(&confirmed, &facts())),
        vec![(AlertKind::HostKeyChanged, None)]
    );
}

#[test]
fn restores_open_and_never_resolve_by_themselves() {
    let mut p = AlertPolicy::new();
    let id = RestoreId::new();
    let failed = DomainEvent::Restore(RestoreEvent::RestoreFailed {
        restore_id: id,
        error: None,
        occurred_at: Timestamp::now(),
    });
    assert_eq!(
        summary(&p.on_event(&failed, &facts())),
        vec![(AlertKind::RestoreFailed, Some(Severity::Critical))]
    );
    let partial = DomainEvent::Restore(RestoreEvent::RestorePartiallySucceeded {
        restore_id: id,
        succeeded: 1,
        failed: 1,
        occurred_at: Timestamp::now(),
    });
    assert_eq!(
        summary(&p.on_event(&partial, &facts())),
        vec![(AlertKind::RestoreFailed, Some(Severity::Warning))]
    );
}

fn health(server: ServerId, current: ServerHealth, at: Timestamp) -> DomainEvent {
    DomainEvent::ServerHealthChanged {
        server_id: server,
        previous: ServerHealth::Online,
        current,
        occurred_at: at,
    }
}

#[test]
fn a_server_is_down_only_after_five_minutes() {
    let mut p = AlertPolicy::new();
    let server = ServerId::new();
    let t = Timestamp::now();
    assert!(
        p.on_event(&health(server, ServerHealth::Offline, t), &facts())
            .is_empty()
    );
    assert!(
        p.tick(t + SignedDuration::from_mins(4)).is_empty(),
        "a short cut"
    );
    let out = p.tick(t + SignedDuration::from_mins(5));
    assert_eq!(
        summary(&out),
        vec![(AlertKind::ServerDown, Some(Severity::Critical))]
    );
    assert!(p.tick(t + SignedDuration::from_mins(9)).is_empty(), "once");
    let out = p.on_event(
        &health(
            server,
            ServerHealth::Online,
            t + SignedDuration::from_mins(10),
        ),
        &facts(),
    );
    assert_eq!(summary(&out), vec![(AlertKind::ServerDown, None)]);
    // A cut of seconds: no alert, nothing to resolve.
    p.on_event(&health(server, ServerHealth::Offline, t), &facts());
    let out = p.on_event(
        &health(
            server,
            ServerHealth::Online,
            t + SignedDuration::from_secs(20),
        ),
        &facts(),
    );
    assert!(out.is_empty());
    assert!(p.tick(t + SignedDuration::from_hours(1)).is_empty());
    // Seeded at start-up with its alert already open: no second one.
    p.seed_offline(server, "web-01".into(), t, true);
    assert!(p.tick(t + SignedDuration::from_hours(1)).is_empty());
}

#[test]
fn retention_quota_resolves_with_a_run_that_meets_it() {
    let mut p = AlertPolicy::new();
    let (plan, server) = (PlanId::new(), ServerId::new());
    let started = DomainEvent::RunStarted {
        run_id: RunId::new(),
        plan_id: plan,
        server_id: server,
        attempt: 1,
        occurred_at: Timestamp::now(),
    };
    let quota = DomainEvent::RetentionQuotaExceeded {
        plan_id: plan,
        server_id: server,
        kept_size: ByteSize::new(30),
        limit: ByteSize::new(20),
        occurred_at: Timestamp::now(),
    };
    p.on_event(&started, &facts());
    assert_eq!(
        summary(&p.on_event(&quota, &facts())),
        vec![(AlertKind::RetentionQuota, Some(Severity::Warning))]
    );
    // The same run ends: the quota is still exceeded.
    let out = p.on_event(&succeeded(plan, server), &facts());
    assert!(!summary(&out).contains(&(AlertKind::RetentionQuota, None)));
    // The next run meets it.
    p.on_event(&started, &facts());
    let out = p.on_event(&succeeded(plan, server), &facts());
    assert!(summary(&out).contains(&(AlertKind::RetentionQuota, None)));
}

#[test]
fn damaged_versions_resolve_when_verified_or_deleted() {
    let mut p = AlertPolicy::new();
    let (version, plan) = (VersionId::new(), PlanId::new());
    let corrupt = DomainEvent::VersionCorruptDetected {
        version_id: version,
        plan_id: plan,
        occurred_at: Timestamp::now(),
    };
    let missing = DomainEvent::VersionMissingDetected {
        version_id: version,
        plan_id: plan,
        occurred_at: Timestamp::now(),
    };
    assert_eq!(
        summary(&p.on_event(&corrupt, &facts())),
        vec![(AlertKind::VersionDamaged, Some(Severity::Critical))]
    );
    assert_eq!(
        summary(&p.on_event(&missing, &facts())),
        vec![(AlertKind::VersionDamaged, Some(Severity::Warning))]
    );
    let verified = DomainEvent::VersionVerified {
        version_id: version,
        plan_id: plan,
        occurred_at: Timestamp::now(),
    };
    assert_eq!(
        summary(&p.on_event(&verified, &facts())),
        vec![(AlertKind::VersionDamaged, None)]
    );
}

fn level(to: SpaceLevel) -> DomainEvent {
    DomainEvent::Space(SpaceEvent::SpaceLevelChanged {
        subject: SpaceSubject::ThisMac,
        path: SpacePath::new("/Volumes/Backup").unwrap(),
        from: SpaceLevel::Ok,
        to,
        free: Some(ByteSize::new(3)),
        total: Some(ByteSize::new(100)),
        shortfall: None,
        occurred_at: Timestamp::now(),
    })
}

#[test]
fn low_space_opens_by_level_and_resolves_when_ok_or_forgotten() {
    let mut p = AlertPolicy::new();
    assert_eq!(
        summary(&p.on_event(&level(SpaceLevel::Low), &facts())),
        vec![(AlertKind::LowSpace, Some(Severity::Warning))]
    );
    assert_eq!(
        summary(&p.on_event(&level(SpaceLevel::Critical), &facts())),
        vec![(AlertKind::LowSpace, Some(Severity::Critical))]
    );
    assert_eq!(
        summary(&p.on_event(&level(SpaceLevel::Ok), &facts())),
        vec![(AlertKind::LowSpace, None)]
    );
    assert_eq!(
        summary(&p.on_event(&level(SpaceLevel::Unknown), &facts())),
        vec![(AlertKind::LowSpace, None)]
    );
}

fn container(
    server: ServerId,
    event: impl FnOnce(ServerId, ContainerName) -> ContainerEvent,
) -> DomainEvent {
    DomainEvent::Containers(event(server, ContainerName::new("shop-db").unwrap()))
}

fn state(to: ContainerState) -> impl FnOnce(ServerId, ContainerName) -> ContainerEvent {
    move |server_id, name| ContainerEvent::ContainerStateChanged {
        server_id,
        container_id: ContainerId::new("a".repeat(64)).unwrap(),
        name,
        from: ContainerState::Running,
        to,
        occurred_at: Timestamp::now(),
    }
}

#[test]
fn containers_only_with_always_monitoring() {
    let mut p = AlertPolicy::new();
    let server = ServerId::new();
    let stopped = container(server, state(ContainerState::exited(137, true).unwrap()));
    let on_demand = EventFacts {
        containers_always: false,
        ..facts()
    };
    assert!(p.on_event(&stopped, &on_demand).is_empty());
    assert_eq!(
        summary(&p.on_event(&stopped, &facts())),
        vec![(AlertKind::ContainerProblem, Some(Severity::Critical))]
    );
    assert!(p.on_event(&stopped, &facts()).is_empty(), "same problem");
    let running = container(server, state(ContainerState::Running));
    assert_eq!(
        summary(&p.on_event(&running, &facts())),
        vec![(AlertKind::ContainerProblem, None)]
    );
    // Unhealthy, then healthy again.
    let unhealthy = container(server, |server_id, name| {
        ContainerEvent::ContainerHealthChanged {
            server_id,
            container_id: ContainerId::new("a".repeat(64)).unwrap(),
            name,
            from: ContainerHealth::Healthy,
            to: ContainerHealth::Unhealthy,
            occurred_at: Timestamp::now(),
        }
    });
    assert_eq!(
        summary(&p.on_event(&unhealthy, &facts())),
        vec![(AlertKind::ContainerProblem, Some(Severity::Warning))]
    );
    // Monitoring back to OnDemand: its alerts resolve.
    let mode = DomainEvent::Containers(ContainerEvent::ContainerMonitoringChanged {
        server_id: server,
        from: MonitoringMode::Always,
        to: MonitoringMode::OnDemand,
        occurred_at: Timestamp::now(),
    });
    assert_eq!(
        summary(&p.on_event(&mode, &facts())),
        vec![(AlertKind::ContainerProblem, None)]
    );
}

#[test]
fn restart_loops_calm_down_and_docker_comes_back() {
    let mut p = AlertPolicy::new();
    let server = ServerId::new();
    let t = Timestamp::now();
    let looping = container(server, |server_id, name| {
        ContainerEvent::ContainerRestartLoopDetected {
            server_id,
            container_id: ContainerId::new("b".repeat(64)).unwrap(),
            name,
            restarts: 4,
            occurred_at: t,
        }
    });
    let out = p.on_event(&looping, &facts());
    assert_eq!(
        summary(&out),
        vec![(AlertKind::ContainerProblem, Some(Severity::Warning))]
    );
    let AlertSignal::Open { params, .. } = &out[0] else {
        unreachable!()
    };
    assert_eq!(params["restarts"], "4");
    assert!(p.tick(t + SignedDuration::from_mins(5)).is_empty());
    assert_eq!(
        summary(&p.tick(t + SignedDuration::from_mins(11))),
        vec![(AlertKind::ContainerProblem, None)]
    );
    let unreachable = DomainEvent::Containers(ContainerEvent::DockerUnreachable {
        server_id: server,
        reason: UnreachableReason::new(UnreachableKind::SocketPermission, "denied"),
        occurred_at: t,
    });
    assert_eq!(
        summary(&p.on_event(&unreachable, &facts())),
        vec![(AlertKind::ContainerProblem, Some(Severity::Warning))]
    );
    let reachable = DomainEvent::Containers(ContainerEvent::DockerReachable {
        server_id: server,
        engine_version: "27.3".into(),
        recovered: true,
        occurred_at: t,
    });
    assert_eq!(
        summary(&p.on_event(&reachable, &facts())),
        vec![(AlertKind::ContainerProblem, None)]
    );
    // A container discovered already dead opens; one that vanishes resolves.
    let dead = container(server, |server_id, name| {
        ContainerEvent::ContainerDiscovered {
            server_id,
            container_id: ContainerId::new("c".repeat(64)).unwrap(),
            name,
            image: ImageRef::new("mysql:8.4").unwrap(),
            project: None,
            state: ContainerState::Dead,
            health: ContainerHealth::None,
            initial: true,
            occurred_at: t,
        }
    });
    assert_eq!(
        summary(&p.on_event(&dead, &facts())),
        vec![(AlertKind::ContainerProblem, Some(Severity::Critical))]
    );
    let vanished = container(server, |server_id, name| {
        ContainerEvent::ContainerVanished {
            server_id,
            container_id: ContainerId::new("c".repeat(64)).unwrap(),
            name,
            occurred_at: t,
        }
    });
    assert_eq!(
        summary(&p.on_event(&vanished, &facts())),
        vec![(AlertKind::ContainerProblem, None)]
    );
}

#[test]
fn copies_pending_more_than_three_days() {
    let mut p = AlertPolicy::new();
    let (destination, version) = (DestinationId::new(), VersionId::new());
    let t = Timestamp::now();
    p.copy_pending(destination, version, t);
    assert!(p.tick(t + SignedDuration::from_hours(48)).is_empty());
    let out = p.tick(t + SignedDuration::from_hours(72));
    assert_eq!(
        summary(&out),
        vec![(AlertKind::CopiesPending, Some(Severity::Warning))]
    );
    assert!(
        p.tick(t + SignedDuration::from_hours(96)).is_empty(),
        "same count"
    );
    assert_eq!(
        summary(&p.copy_settled(destination, version, t + SignedDuration::from_hours(96))),
        vec![(AlertKind::CopiesPending, None)]
    );
}

#[test]
fn deleted_plans_and_removed_servers_resolve_their_alerts() {
    let mut p = AlertPolicy::new();
    let (plan, server) = (PlanId::new(), ServerId::new());
    let deleted = DomainEvent::PlanDeleted {
        plan_id: plan,
        server_id: server,
        occurred_at: Timestamp::now(),
    };
    assert_eq!(
        summary(&p.on_event(&deleted, &facts())),
        vec![
            (AlertKind::RunFailed, None),
            (AlertKind::RetentionQuota, None)
        ]
    );
    let removed = DomainEvent::ServerRemoved {
        server_id: server,
        occurred_at: Timestamp::now(),
    };
    assert!(matches!(
        p.on_event(&removed, &facts()).as_slice(),
        [AlertSignal::ResolveServer { .. }]
    ));
    // Events that are not problems.
    let enabled = DomainEvent::PlanEnabled {
        plan_id: plan,
        server_id: server,
        occurred_at: Timestamp::now(),
    };
    assert!(p.on_event(&enabled, &facts()).is_empty());
}

#[test]
fn every_kind_has_a_stable_name() {
    for kind in AlertKind::ALL {
        assert_eq!(kind.as_str().parse::<AlertKind>().unwrap(), kind);
        assert!(kind.title_key().starts_with("alerts.kind."));
    }
    for s in Severity::ALL {
        assert_eq!(s.as_str().parse::<Severity>().unwrap(), s);
    }
}

fn storage(event: crate::storage::StorageEvent) -> DomainEvent {
    DomainEvent::Storage(event)
}

fn destination_facts(strict: bool) -> EventFacts {
    EventFacts {
        destination_name: Some("Pendrive azul".into()),
        destination_strict: strict,
        ..EventFacts::default()
    }
}

#[test]
fn remote_or_primary_destinations_alert_after_five_minutes() {
    use crate::storage::{DestinationKind, DestinationName, StorageEvent as S};
    let mut p = AlertPolicy::new();
    let id = DestinationId::new();
    let t = Timestamp::now();
    let name = DestinationName::new("NAS").unwrap();
    let down = storage(S::DestinationDisconnected {
        destination_id: id,
        name: name.clone(),
        kind: DestinationKind::Sftp,
        occurred_at: t,
    });
    assert!(p.on_event(&down, &destination_facts(true)).is_empty());
    assert!(p.tick(t + SignedDuration::from_mins(4)).is_empty());
    let out = p.tick(t + SignedDuration::from_mins(5));
    assert_eq!(
        summary(&out),
        vec![(AlertKind::DestinationDisconnected, Some(Severity::Warning))]
    );
    let AlertSignal::Open { params, .. } = &out[0] else {
        panic!("expected an open signal");
    };
    assert_eq!(
        params.get("destinationName").map(String::as_str),
        Some("Pendrive azul")
    );
    assert!(
        p.tick(t + SignedDuration::from_mins(6)).is_empty(),
        "opened once"
    );
    let up = storage(S::DestinationConnected {
        destination_id: id,
        name,
        kind: DestinationKind::Sftp,
        occurred_at: t + SignedDuration::from_mins(7),
    });
    assert_eq!(
        summary(&p.on_event(&up, &destination_facts(true))),
        vec![
            (AlertKind::DestinationDisconnected, None),
            (AlertKind::DestinationError, None)
        ]
    );
}

#[test]
fn an_unplugged_pen_drive_only_alerts_with_old_pending_copies() {
    use crate::storage::{DestinationKind, DestinationName, StorageEvent as S};
    let mut p = AlertPolicy::new();
    let (id, version, plan) = (DestinationId::new(), VersionId::new(), PlanId::new());
    let t = Timestamp::now();
    let down = storage(S::DestinationDisconnected {
        destination_id: id,
        name: DestinationName::new("Pendrive azul").unwrap(),
        kind: DestinationKind::UsbStick,
        occurred_at: t,
    });
    p.on_event(&down, &destination_facts(false));
    assert!(p.tick(t + SignedDuration::from_hours(24)).is_empty());
    let pending = storage(S::VersionCopyPending {
        version_id: version,
        plan_id: plan,
        destination_id: id,
        occurred_at: t + SignedDuration::from_hours(24),
    });
    assert!(p.on_event(&pending, &destination_facts(false)).is_empty());
    assert!(p.tick(t + SignedDuration::from_hours(48)).is_empty());
    let kinds = summary(&p.tick(t + SignedDuration::from_hours(96)));
    assert!(kinds.contains(&(AlertKind::CopiesPending, Some(Severity::Warning))));
    assert!(kinds.contains(&(AlertKind::DestinationDisconnected, Some(Severity::Warning))));
    // Delivered when it is plugged in: the pending alert resolves.
    let stored = storage(S::VersionCopyStored {
        version_id: version,
        plan_id: plan,
        destination_id: id,
        stored_size: ByteSize::new(1),
        occurred_at: t + SignedDuration::from_hours(120),
    });
    let kinds = summary(&p.on_event(&stored, &destination_facts(false)));
    assert!(kinds.contains(&(AlertKind::CopiesPending, None)));
    assert!(kinds.contains(&(AlertKind::CopyFailed, None)));
}

#[test]
fn destination_errors_and_failed_copies() {
    use crate::storage::{DestinationKind, DestinationName, StorageEvent as S};
    let mut p = AlertPolicy::new();
    let (id, version, plan) = (DestinationId::new(), VersionId::new(), PlanId::new());
    let error = storage(S::DestinationError {
        destination_id: id,
        name: DestinationName::new("SFTP").unwrap(),
        kind: DestinationKind::Sftp,
        code: "AuthFailed".into(),
        message: "Credenciales rechazadas".into(),
        occurred_at: Timestamp::now(),
    });
    assert_eq!(
        summary(&p.on_event(&error, &destination_facts(true))),
        vec![(AlertKind::DestinationError, Some(Severity::Critical))]
    );
    let failed = storage(S::VersionCopyFailed {
        version_id: version,
        plan_id: plan,
        destination_id: id,
        code: "FileTooLarge".into(),
        message: "FAT32".into(),
        occurred_at: Timestamp::now(),
    });
    assert_eq!(
        summary(&p.on_event(&failed, &destination_facts(false))),
        vec![(AlertKind::CopyFailed, Some(Severity::Warning))]
    );
    // Deleting a task closes its pending copies: nothing failed.
    let closed = storage(S::VersionCopyFailed {
        version_id: version,
        plan_id: plan,
        destination_id: id,
        code: crate::catalog::PLAN_DELETED.into(),
        message: "La tarea se eliminó".into(),
        occurred_at: Timestamp::now(),
    });
    assert!(
        summary(&p.on_event(&closed, &destination_facts(false)))
            .iter()
            .all(|(kind, _)| *kind != AlertKind::CopyFailed)
    );
    let removed = storage(S::DestinationRemoved {
        destination_id: id,
        name: DestinationName::new("SFTP").unwrap(),
        occurred_at: Timestamp::now(),
    });
    assert_eq!(p.on_event(&removed, &destination_facts(false)).len(), 5);
}

#[test]
fn destination_quota_and_failed_transfers() {
    use crate::shared::TransferId;
    use crate::storage::{DestinationName, StorageEvent as S, TransferMode};
    let mut p = AlertPolicy::new();
    let (id, other) = (DestinationId::new(), DestinationId::new());
    let name = || DestinationName::new("Disco").unwrap();
    let exceeded = storage(S::DestinationQuotaExceeded {
        destination_id: id,
        name: name(),
        used: ByteSize::new(12),
        max: ByteSize::new(10),
        occurred_at: Timestamp::now(),
    });
    assert_eq!(
        summary(&p.on_event(&exceeded, &destination_facts(false))),
        vec![(AlertKind::DestinationQuota, Some(Severity::Warning))]
    );
    let restored = storage(S::DestinationQuotaRestored {
        destination_id: id,
        name: name(),
        used: ByteSize::new(8),
        max: ByteSize::new(10),
        occurred_at: Timestamp::now(),
    });
    assert_eq!(
        summary(&p.on_event(&restored, &destination_facts(false))),
        vec![(AlertKind::DestinationQuota, None)]
    );
    let failed = storage(S::DestinationTransferFailed {
        transfer_id: TransferId::new(),
        from: id,
        to: other,
        from_name: name(),
        to_name: DestinationName::new("Nuevo").unwrap(),
        culprit: other,
        resumable: true,
        reason: "Desconectado".into(),
        occurred_at: Timestamp::now(),
    });
    let signals = p.on_event(&failed, &destination_facts(false));
    assert_eq!(
        summary(&signals),
        vec![(AlertKind::DestinationError, Some(Severity::Warning))]
    );
    assert!(matches!(
        &signals[0],
        AlertSignal::Open { subject: AlertSubject::Destination(d), .. } if *d == other
    ));
    let done = storage(S::DestinationTransferCompleted {
        transfer_id: TransferId::new(),
        from: id,
        to: other,
        from_name: name(),
        to_name: DestinationName::new("Nuevo").unwrap(),
        mode: TransferMode::Move,
        copied: 1,
        skipped: 0,
        failed: 0,
        bytes: ByteSize::new(1),
        occurred_at: Timestamp::now(),
    });
    assert_eq!(
        summary(&p.on_event(&done, &destination_facts(false))),
        vec![
            (AlertKind::DestinationError, None),
            (AlertKind::DestinationError, None)
        ]
    );
}

fn drilled(version: VersionId, plan: PlanId, outcome: crate::drill::DrillOutcome) -> DomainEvent {
    DomainEvent::VersionDrilled {
        drill_id: crate::shared::DrillId::new(),
        version_id: version,
        version_created_at: Timestamp::now(),
        plan_id: plan,
        server_id: ServerId::new(),
        trigger: crate::drill::DrillTrigger::Scheduled,
        method: crate::drill::DrillMethod::Sqlite,
        outcome,
        checked: 3,
        total: 3,
        reduced: false,
        duration_ms: 1_000,
        occurred_at: Timestamp::now(),
    }
}

#[test]
fn a_failed_drill_is_critical_a_skipped_one_opens_nothing_and_a_pass_resolves() {
    use crate::drill::{DrillOutcome, DrillSkipReason};
    let mut p = AlertPolicy::new();
    let (version, plan) = (VersionId::new(), PlanId::new());
    let failed = drilled(
        version,
        plan,
        DrillOutcome::Failed {
            reason: "La tabla `orders` tiene 3 filas y la copia tenía 4".into(),
        },
    );
    let signals = p.on_event(&failed, &facts());
    assert_eq!(
        summary(&signals),
        vec![(AlertKind::DrillFailed, Some(Severity::Critical))]
    );
    let AlertSignal::Open { params, .. } = &signals[0] else {
        panic!("not an open signal")
    };
    assert_eq!(params.get("planName").map(String::as_str), Some("shop"));
    assert!(params.contains_key("versionCreatedAt"));
    let skipped = drilled(
        version,
        plan,
        DrillOutcome::Skipped {
            reason: DrillSkipReason::DestinationLocked,
        },
    );
    assert!(p.on_event(&skipped, &facts()).is_empty());
    let passed = drilled(version, plan, DrillOutcome::Passed);
    assert_eq!(
        summary(&p.on_event(&passed, &facts())),
        vec![(AlertKind::DrillFailed, None)]
    );
    let deleted = DomainEvent::VersionDeleted {
        version_id: version,
        plan_id: plan,
        reason: crate::catalog::DeletionReason::Manual,
        occurred_at: Timestamp::now(),
    };
    assert_eq!(
        summary(&p.on_event(&deleted, &facts())),
        vec![
            (AlertKind::VersionDamaged, None),
            (AlertKind::DrillFailed, None)
        ]
    );
}
