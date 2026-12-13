//! Outbox → EventBus: order, exactly-once publication (also across restarts), recovery of
//! pending events at start-up and wake-up after a commit.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use arka_application::ports::SchematicReader;
use arka_application::ports::{OutboxWriter, ServerRepository};
use arka_application::testing::mysql_access;
use arka_domain::DomainEvent;
use arka_domain::inventory::{Host, Server, ServerName};
use arka_domain::shared::{PlanId, ServerId};
use arka_infrastructure::events::{EventBus, OutboxRelay};
use arka_infrastructure::persistence::{
    Database, ProjectionRunner, SqliteOutbox, SqliteSchematicReader, SqliteServerRepository,
};
use arka_time::Timestamp;
use pretty_assertions::assert_eq;
use tokio::sync::broadcast::error::TryRecvError;
use tokio_util::sync::CancellationToken;

fn plan_event(n: u32) -> DomainEvent {
    DomainEvent::PlanEnabled {
        plan_id: PlanId::new(),
        server_id: ServerId::new(),
        occurred_at: arka_time::utc_at(2026, 11, 26, 3, n, 0).unwrap(),
    }
}

fn drain(
    rx: &mut tokio::sync::broadcast::Receiver<arka_infrastructure::events::EventEnvelope>,
) -> Vec<(u64, DomainEvent)> {
    let mut out = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(env) => out.push((env.id, (*env.event).clone())),
            Err(TryRecvError::Empty) => return out,
            Err(e) => panic!("{e}"),
        }
    }
}

#[tokio::test]
async fn two_passes_at_once_publish_each_event_once() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("arka.db")).await.unwrap();
    let outbox = SqliteOutbox::new(db.clone());
    outbox
        .append((0..5).map(plan_event).collect())
        .await
        .unwrap();
    let bus = EventBus::default();
    let mut rx = bus.subscribe();
    let relay = OutboxRelay::new(db.clone(), bus.clone());
    let other = relay.clone();
    // The shut-down pass and the background loop racing for the same pending events.
    let (a, b) = tokio::join!(relay.run_once(), other.run_once());
    assert_eq!(
        a.unwrap() + b.unwrap(),
        5,
        "each event is published by one pass"
    );
    let got = drain(&mut rx);
    let ids: std::collections::HashSet<u64> = got.iter().map(|(id, _)| *id).collect();
    assert_eq!(got.len(), 5);
    assert_eq!(ids.len(), 5, "no event published twice");
}

#[tokio::test]
async fn publishes_in_order_exactly_once_also_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("arka.db");
    let events: Vec<_> = (0..5).map(plan_event).collect();
    {
        let db = Database::open(&path).await.unwrap();
        let outbox = SqliteOutbox::new(db.clone());
        outbox.append(events[..3].to_vec()).await.unwrap();
        let bus = EventBus::default();
        let mut rx = bus.subscribe();
        let relay = OutboxRelay::new(db.clone(), bus.clone());
        assert_eq!(relay.run_once().await.unwrap(), 3);
        let got = drain(&mut rx);
        assert_eq!(
            got.iter().map(|(_, e)| e.clone()).collect::<Vec<_>>(),
            events[..3].to_vec()
        );
        assert!(got.windows(2).all(|w| w[0].0 < w[1].0), "ids in order");
        assert_eq!(relay.run_once().await.unwrap(), 0, "nothing twice");
        assert!(drain(&mut rx).is_empty());
        // Written but never relayed before the "crash".
        outbox.append(events[3..].to_vec()).await.unwrap();
        db.close().await;
    }
    // Restart: only the two pending events are published, by the spawned relay itself.
    let db = Database::open(&path).await.unwrap();
    let bus = EventBus::default();
    let mut rx = bus.subscribe();
    let cancel = CancellationToken::new();
    let handle = OutboxRelay::new(db.clone(), bus.clone())
        .with_poll_interval(Duration::from_secs(3600))
        .spawn(cancel.clone());
    let mut got = Vec::new();
    for _ in 0..2 {
        let env = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        got.push((*env.event).clone());
    }
    assert_eq!(got, events[3..].to_vec());
    cancel.cancel();
    handle.await.unwrap();
    assert!(drain(&mut rx).is_empty());
    assert!(
        SqliteOutbox::new(db)
            .pending(10)
            .await
            .unwrap()
            .events
            .is_empty(),
        "all dispatched"
    );
}

#[tokio::test]
async fn a_commit_wakes_the_relay_and_projections_run_before_publishing() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let bus = EventBus::new(16);
    let mut rx = bus.subscribe();
    let cancel = CancellationToken::new();
    // A huge poll interval: only the commit signal can wake it up in time.
    let handle = OutboxRelay::new(db.clone(), bus.clone())
        .with_projections(ProjectionRunner::standard(db.clone()))
        .with_poll_interval(Duration::from_secs(3600))
        .spawn(cancel.clone());
    tokio::time::sleep(Duration::from_millis(50)).await;

    let mut server = Server::register(
        ServerId::new(),
        ServerName::new("web-01").unwrap(),
        Host::parse("10.0.0.12").unwrap(),
        vec![mysql_access()],
        vec![],
        Timestamp::now(),
    )
    .unwrap();
    SqliteServerRepository::new(db.clone())
        .save(&mut server)
        .await
        .unwrap();
    let env = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("woken by the commit")
        .unwrap();
    assert_eq!(env.event.name(), "ServerRegistered");
    // The read model is already there when the event is received.
    let servers = SqliteSchematicReader::new(db.clone())
        .servers()
        .await
        .unwrap();
    assert_eq!(servers.len(), 1);
    assert_eq!(bus.subscriber_count(), 1);
    cancel.cancel();
    handle.await.unwrap();
}
