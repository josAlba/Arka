//! Compaction of the telemetry in the outbox (SDD §9.4): only events every projector applied
//! and the relay dispatched are candidates, and only the newest rows of `SpaceObserved`,
//! `ContainerInventoryObserved` and `DestinationSpeedMeasured` are kept, so rebuilding the
//! read models still gives the same state.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use arka_application::ports::OutboxWriter;
use arka_application::space::ports::SpaceReader;
use arka_application::storage::ports::DestinationStatsReader;
use arka_domain::DomainEvent;
use arka_domain::containers::ContainerEvent;
use arka_domain::inventory::ServerHealth;
use arka_domain::ops::{
    SpaceEvent, SpaceLevel, SpacePath, SpaceReading, SpaceSubject, WatchedPath,
};
use arka_domain::shared::{ByteSize, DestinationId, ServerId};
use arka_domain::storage::{SpeedDirection, SpeedOrigin, StorageEvent};
use arka_infrastructure::persistence::{Database, ProjectionRunner, SqliteOutbox, StoredEvent};
use arka_infrastructure::space::{SpaceProjector, SqliteSpaceRepository};
use arka_infrastructure::storage::{DestinationStatsProjector, SqliteDestinationStats};
use arka_time::{SignedDuration, Timestamp};
use pretty_assertions::assert_eq;
use sqlx::{Connection, SqliteConnection};
use tempfile::TempDir;

const GB: u64 = 1_000_000_000;

fn t0() -> Timestamp {
    arka_time::utc_at(2026, 12, 5, 3, 15, 0).unwrap()
}

async fn database() -> (TempDir, Database, SqliteOutbox) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let outbox = SqliteOutbox::new(db.clone());
    (dir, db, outbox)
}

fn space_observed(subject: SpaceSubject, free_gb: u64, at: Timestamp) -> DomainEvent {
    DomainEvent::Space(SpaceEvent::SpaceObserved {
        subject,
        paths: vec![WatchedPath {
            path: SpacePath::new("/Volumes/Backup").unwrap(),
            level: SpaceLevel::Ok,
            reading: Some(
                SpaceReading::new(Some(ByteSize::new(100 * GB)), ByteSize::new(free_gb * GB))
                    .unwrap(),
            ),
            unavailable: None,
            shortfall: None,
            measured_at: Some(at),
        }],
        occurred_at: at,
    })
}

fn inventory_observed(server: ServerId, at: Timestamp) -> DomainEvent {
    DomainEvent::Containers(ContainerEvent::ContainerInventoryObserved {
        server_id: server,
        containers: 2,
        running: 1,
        occurred_at: at,
    })
}

fn speed_measured(destination: DestinationId, at: Timestamp, bytes: u64) -> DomainEvent {
    DomainEvent::Storage(StorageEvent::DestinationSpeedMeasured {
        destination_id: destination,
        direction: SpeedDirection::Write,
        origin: SpeedOrigin::Storing,
        bytes: ByteSize::new(bytes),
        elapsed_ms: 1_000,
        open_ms: Some(10),
        occurred_at: at,
    })
}

fn server_health(id: ServerId, at: Timestamp) -> DomainEvent {
    DomainEvent::ServerHealthChanged {
        server_id: id,
        previous: ServerHealth::Online,
        current: ServerHealth::Offline,
        occurred_at: at,
    }
}

/// The remaining events, in id order (telemetry and everything else).
async fn remaining(outbox: &SqliteOutbox) -> Vec<StoredEvent> {
    outbox.events_after(0, 10_000).await.unwrap().events
}

fn names(events: &[StoredEvent]) -> Vec<&'static str> {
    events.iter().map(|e| e.event.name()).collect()
}

#[tokio::test]
async fn space_observations_keep_the_newest_of_each_subject() {
    let (_dir, _db, outbox) = database().await;
    let a = SpaceSubject::Server(ServerId::new());
    let b = SpaceSubject::Server(ServerId::new());
    let t = t0();
    outbox
        .append(vec![
            space_observed(a, 50, t),
            space_observed(a, 40, t + SignedDuration::from_mins(1)),
            space_observed(b, 60, t),
            space_observed(a, 30, t + SignedDuration::from_mins(2)),
        ])
        .await
        .unwrap();
    let up_to = outbox.last_id().await.unwrap();
    outbox.mark_dispatched(up_to).await.unwrap();

    assert_eq!(outbox.compact(up_to).await.unwrap(), 2);
    let events = remaining(&outbox).await;
    assert_eq!(names(&events), ["SpaceObserved", "SpaceObserved"]);
    // The newest of A (free 30 GB) and the only one of B survive.
    let newest_a = events.iter().find_map(|stored| match &stored.event {
        DomainEvent::Space(SpaceEvent::SpaceObserved { subject, paths, .. }) if *subject == a => {
            Some(paths[0].reading.unwrap().free())
        }
        _ => None,
    });
    assert_eq!(newest_a, Some(ByteSize::new(30 * GB)));
    assert!(events.iter().any(|stored| matches!(
        &stored.event,
        DomainEvent::Space(SpaceEvent::SpaceObserved { subject, .. }) if *subject == b
    )));
    // Compacting again is a no-op.
    assert_eq!(outbox.compact(up_to).await.unwrap(), 0);
}

#[tokio::test]
async fn container_inventories_keep_one_per_server() {
    let (_dir, _db, outbox) = database().await;
    let a = ServerId::new();
    let b = ServerId::new();
    let t = t0();
    outbox
        .append(vec![
            inventory_observed(a, t),
            inventory_observed(a, t + SignedDuration::from_mins(1)),
            inventory_observed(b, t),
            inventory_observed(a, t + SignedDuration::from_mins(2)),
            inventory_observed(b, t + SignedDuration::from_mins(3)),
        ])
        .await
        .unwrap();
    let up_to = outbox.last_id().await.unwrap();
    outbox.mark_dispatched(up_to).await.unwrap();

    assert_eq!(outbox.compact(up_to).await.unwrap(), 3);
    let events = remaining(&outbox).await;
    assert_eq!(names(&events), ["ContainerInventoryObserved"; 2]);
    let mut servers: Vec<ServerId> = events
        .iter()
        .filter_map(|stored| match &stored.event {
            DomainEvent::Containers(ContainerEvent::ContainerInventoryObserved {
                server_id,
                ..
            }) => Some(*server_id),
            _ => None,
        })
        .collect();
    servers.sort();
    assert_eq!(servers, {
        let mut expected = vec![a, b];
        expected.sort();
        expected
    });
}

#[tokio::test]
async fn destination_speed_samples_keep_the_newest_forty_per_destination() {
    let (_dir, _db, outbox) = database().await;
    let a = DestinationId::new();
    let b = DestinationId::new();
    let t = t0();
    let mut events = Vec::new();
    for i in 0u64..45 {
        events.push(speed_measured(
            a,
            t + SignedDuration::from_secs(i64::try_from(i).unwrap()),
            i,
        ));
    }
    for i in 0u64..3 {
        events.push(speed_measured(
            b,
            t + SignedDuration::from_secs(i64::try_from(i).unwrap()),
            i,
        ));
    }
    outbox.append(events).await.unwrap();
    let up_to = outbox.last_id().await.unwrap();
    outbox.mark_dispatched(up_to).await.unwrap();

    assert_eq!(outbox.compact(up_to).await.unwrap(), 5);
    let events = remaining(&outbox).await;
    let kept_a: Vec<u64> = events
        .iter()
        .filter_map(|stored| match &stored.event {
            DomainEvent::Storage(StorageEvent::DestinationSpeedMeasured {
                destination_id, ..
            }) if *destination_id == a => Some(stored.id),
            _ => None,
        })
        .collect();
    assert_eq!(kept_a.len(), 40);
    // The oldest five of A (ids 1..=5) were deleted: the newest 40 survive.
    assert_eq!(kept_a.first(), Some(&6));
    assert_eq!(kept_a.last(), Some(&45));
    let kept_b = events
        .iter()
        .filter(|stored| stored.event.name() == "DestinationSpeedMeasured")
        .count()
        - kept_a.len();
    assert_eq!(kept_b, 3);
}

#[tokio::test]
async fn compaction_skips_newer_undispatched_and_non_telemetry_rows() {
    let (_dir, _db, outbox) = database().await;
    let subject = SpaceSubject::Server(ServerId::new());
    let server = ServerId::new();
    let t = t0();
    outbox
        .append(vec![
            space_observed(subject, 50, t),
            space_observed(subject, 40, t + SignedDuration::from_mins(1)),
            space_observed(subject, 30, t + SignedDuration::from_mins(2)),
            server_health(server, t),
        ])
        .await
        .unwrap();
    outbox.mark_dispatched(4).await.unwrap();
    // A newer observation that the relay has not dispatched yet, and one after `up_to`.
    outbox
        .append(vec![
            space_observed(subject, 20, t + SignedDuration::from_mins(3)),
            space_observed(subject, 10, t + SignedDuration::from_mins(4)),
        ])
        .await
        .unwrap();

    // `up_to` covers the undispatched row but not the last one.
    assert_eq!(outbox.compact(5).await.unwrap(), 2);
    let ids: Vec<u64> = remaining(&outbox)
        .await
        .iter()
        .map(|stored| stored.id)
        .collect();
    assert_eq!(ids, [3, 4, 5, 6]);
    // The non-telemetry event and both rows outside the candidate set survive.
    let events = remaining(&outbox).await;
    assert!(events.iter().any(|stored| {
        matches!(&stored.event, DomainEvent::ServerHealthChanged { server_id, .. } if *server_id == server)
    }));
}

#[tokio::test]
async fn catch_up_compacts_only_after_the_relay_dispatched() {
    let (_dir, db, outbox) = database().await;
    let runner = ProjectionRunner::new(db.clone()).with(Arc::new(SpaceProjector::new(db.clone())));
    let subject = SpaceSubject::ThisMac;
    let t = t0();
    outbox
        .append(vec![
            space_observed(subject, 50, t),
            space_observed(subject, 40, t + SignedDuration::from_mins(1)),
            space_observed(subject, 30, t + SignedDuration::from_mins(2)),
        ])
        .await
        .unwrap();

    // Projected but not dispatched: nothing is deleted.
    runner.catch_up().await.unwrap();
    assert_eq!(remaining(&outbox).await.len(), 3);
    outbox
        .mark_dispatched(outbox.last_id().await.unwrap())
        .await
        .unwrap();
    // The next pass has nothing to project and compacts what was already dispatched.
    runner.catch_up().await.unwrap();
    assert_eq!(remaining(&outbox).await.len(), 1);
}

#[tokio::test]
async fn rebuilding_after_compaction_reproduces_space_and_destination_stats() {
    let (_dir, db, outbox) = database().await;
    let runner = ProjectionRunner::new(db.clone())
        .with(Arc::new(SpaceProjector::new(db.clone())))
        .with(Arc::new(DestinationStatsProjector::new(db.clone())));
    let space = SqliteSpaceRepository::new(db.clone());
    let stats = SqliteDestinationStats::new(db.clone());
    let subject = SpaceSubject::Server(ServerId::new());
    let destination = DestinationId::new();
    let t = t0();
    let mut events = vec![
        space_observed(subject, 50, t),
        space_observed(subject, 40, t + SignedDuration::from_mins(1)),
        space_observed(subject, 30, t + SignedDuration::from_mins(2)),
    ];
    for i in 0u64..45 {
        events.push(speed_measured(
            destination,
            t + SignedDuration::from_secs(i64::try_from(i).unwrap()),
            i,
        ));
    }
    outbox.append(events).await.unwrap();
    outbox
        .mark_dispatched(outbox.last_id().await.unwrap())
        .await
        .unwrap();
    runner.catch_up().await.unwrap();

    // The telemetry was compacted to what the read models need.
    let kept = remaining(&outbox).await;
    assert_eq!(
        kept.iter()
            .filter(|stored| stored.event.name() == "SpaceObserved")
            .count(),
        1
    );
    assert_eq!(
        kept.iter()
            .filter(|stored| stored.event.name() == "DestinationSpeedMeasured")
            .count(),
        40
    );

    let space_before = space.paths(Some(subject)).await.unwrap();
    assert_eq!(space_before.len(), 1);
    assert_eq!(
        space_before[0].reading.unwrap().free(),
        ByteSize::new(30 * GB)
    );
    let stats_before = stats.all().await.unwrap();
    let destination_before = stats_before
        .iter()
        .find(|row| row.destination == destination)
        .unwrap();
    assert_eq!(destination_before.samples.len(), 40);
    assert_eq!(
        destination_before.samples.last().unwrap().bytes,
        ByteSize::new(44)
    );

    runner.rebuild().await.unwrap();
    assert_eq!(space.paths(Some(subject)).await.unwrap(), space_before);
    assert_eq!(stats.all().await.unwrap(), stats_before);
}

/// The activity projector looks up the first `RetentionChanged` of a plan with
/// `json_extract`; the new index must serve that lookup instead of scanning the outbox.
#[tokio::test]
async fn the_activity_retention_lookup_uses_an_outbox_index() {
    let (_dir, db, outbox) = database().await;
    let path = db.path().to_path_buf();
    drop((db, outbox));
    let mut conn = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(path)
            .read_only(true),
    )
    .await
    .unwrap();
    let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(
        "EXPLAIN QUERY PLAN
         SELECT json_extract(payload_json, '$.previous') FROM outbox
         WHERE event_type = 'RetentionChanged' AND json_extract(payload_json, '$.plan_id') = ?
         ORDER BY id LIMIT 1",
    )
    .bind("0193f1f2-0000-7000-8000-000000000001")
    .fetch_all(&mut conn)
    .await
    .unwrap();
    let plan = plan
        .into_iter()
        .map(|(_, _, _, detail)| detail)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        plan.contains("outbox_retention_by_plan") || plan.contains("outbox_by_type"),
        "{plan}"
    );
    assert!(!plan.contains("SCAN outbox"), "{plan}");
}
