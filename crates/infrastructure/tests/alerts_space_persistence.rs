//! The space watch and the alerts over SQLite: the space watch and the alerts round-trip through their tables and
//! the outbox, `rm_space` / `rm_alerts` follow the events, and rebuilding `rm_alerts` from the
//! outbox gives the same list and the same bell.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use arka_application::format::THIS_COMPUTER;
use arka_application::ops::alerts::ports::{AlertFilter, AlertReader, AlertRepository};
use arka_application::ports::{
    ActivityFilter, ActivityPageRequest, ActivityReader, OutboxWriter, PageRequest,
    SettingsRepository,
};
use arka_application::space::ports::{SpaceReader, SpaceWatchRepository};
use arka_application::testing::FixedClock;
use arka_domain::DomainEvent;
use arka_domain::ops::{
    Alert, AlertEvent, AlertKind, AlertParams, AlertSubject, LowSpacePolicy, PathObservation,
    ResolvedBy, Severity, SpaceLevel, SpacePath, SpaceReading, SpaceSubject, SpaceThreshold,
    SpaceUnavailable, SpaceWatch,
};
use arka_domain::services::NextFireCalculator;
use arka_domain::shared::{ByteSize, PlanId, ServerId};
use arka_infrastructure::alerts::{SqliteAlertReader, SqliteAlertRepository};
use arka_infrastructure::persistence::{Database, Persistence};
use arka_infrastructure::space::SqliteSpaceRepository;
use arka_time::SignedDuration;
use pretty_assertions::assert_eq;

const GB: u64 = 1_000_000_000;

async fn persistence() -> (tempfile::TempDir, Persistence) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let p = Persistence::new(
        db,
        dir.path().join("ArkaBackups"),
        Arc::new(NextFireCalculator::utc()),
        Arc::new(FixedClock::default()),
    );
    (dir, p)
}

fn reading(free_gb: u64) -> SpaceReading {
    SpaceReading::new(Some(ByteSize::new(100 * GB)), ByteSize::new(free_gb * GB)).unwrap()
}

#[tokio::test]
async fn the_space_watch_round_trips_and_feeds_rm_space_and_the_activity() {
    let (_dir, p) = persistence().await;
    let repo = SqliteSpaceRepository::new(p.db.clone());
    let subject = SpaceSubject::ThisMac;
    let t = arka_time::utc_at(2026, 11, 27, 9, 0, 0).unwrap();
    let mut watch = SpaceWatch::new(subject);
    watch
        .observe(
            vec![
                PathObservation::measured(SpacePath::new("/Volumes/Backup").unwrap(), reading(4)),
                PathObservation::unavailable(
                    SpacePath::new("~").unwrap(),
                    SpaceUnavailable::Failed("boom".into()),
                ),
            ],
            &LowSpacePolicy::default(),
            t,
        )
        .unwrap();
    repo.save(&mut watch).await.unwrap();
    let stored = repo.get(subject).await.unwrap().unwrap();
    assert_eq!(stored.paths(), watch.paths());
    assert_eq!(stored.version(), 1);
    p.projections.catch_up().await.unwrap();
    let rows = repo.paths(Some(subject)).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].level, SpaceLevel::Critical);
    assert_eq!(rows[0].reading, Some(reading(4)));
    assert_eq!(
        rows[1].unavailable,
        Some(SpaceUnavailable::Failed("boom".into()))
    );
    let activity = p
        .activity
        .list_activity(&ActivityFilter::default(), ActivityPageRequest::first(10))
        .await
        .unwrap();
    assert!(
        activity
            .items
            .iter()
            .any(|a| a.message.starts_with(&format!(
                "{THIS_COMPUTER}: queda un 4 % libre en /Volumes/Backup"
            ))),
        "{:?}",
        activity.items
    );

    // An override and turning it off: the rows go, the alarm resolves.
    let strict = LowSpacePolicy::new(
        SpaceThreshold::new(20, ByteSize::ZERO).unwrap(),
        SpaceThreshold::new(10, ByteSize::ZERO).unwrap(),
    )
    .unwrap();
    let mut watch = repo.get(subject).await.unwrap().unwrap();
    assert!(watch.configure(false, Some(strict), t));
    repo.save(&mut watch).await.unwrap();
    p.projections.catch_up().await.unwrap();
    assert!(repo.paths(Some(subject)).await.unwrap().is_empty());
    let stored = repo.get(subject).await.unwrap().unwrap();
    assert!(!stored.enabled());
    assert_eq!(stored.policy(), Some(strict));

    // The global thresholds live in the settings.
    let mut settings = p.settings.get().await.unwrap();
    assert_eq!(settings.space, LowSpacePolicy::default());
    settings.space = strict;
    p.settings.save(&settings).await.unwrap();
    assert_eq!(p.settings.get().await.unwrap().space, strict);
}

#[tokio::test]
async fn alerts_round_trip_and_rm_alerts_rebuilds_from_the_outbox() {
    let (_dir, p) = persistence().await;
    let repo = SqliteAlertRepository::new(p.db.clone());
    let reader = SqliteAlertReader::new(p.db.clone());
    let t = arka_time::utc_at(2026, 11, 27, 9, 0, 0).unwrap();
    let server = ServerId::new();
    let plan = AlertSubject::Plan {
        plan: PlanId::new(),
        server,
    };
    let params = |message: &str| {
        AlertParams::from([
            ("planName".to_owned(), "shop".to_owned()),
            ("message".to_owned(), message.to_owned()),
        ])
    };
    let mut failed = Alert::raise(
        AlertKind::RunFailed,
        Severity::Critical,
        plan.clone(),
        params("Credenciales"),
        t,
    );
    repo.save(&mut failed).await.unwrap();
    let mut failed = repo
        .find_open(AlertKind::RunFailed, &plan)
        .await
        .unwrap()
        .unwrap();
    failed
        .repeat(
            Severity::Critical,
            params("Timeout"),
            t + SignedDuration::from_hours(1),
        )
        .unwrap();
    repo.save(&mut failed).await.unwrap();
    let space = AlertSubject::Space {
        subject: SpaceSubject::Server(server),
        path: SpacePath::new("/var").unwrap(),
    };
    let mut low = Alert::raise(
        AlertKind::LowSpace,
        Severity::Warning,
        space.clone(),
        AlertParams::new(),
        t + SignedDuration::from_hours(2),
    );
    repo.save(&mut low).await.unwrap();
    low.resolve(ResolvedBy::Auto, t + SignedDuration::from_hours(3))
        .unwrap();
    repo.save(&mut low).await.unwrap();
    // Read one, through the event the handler records.
    p.outbox
        .append(vec![DomainEvent::Alert(AlertEvent::AlertsRead {
            alert_ids: vec![low.id()],
            occurred_at: t + SignedDuration::from_hours(4),
        })])
        .await
        .unwrap();
    p.projections.catch_up().await.unwrap();

    let stored = repo.get(failed.id()).await.unwrap().unwrap();
    assert_eq!(stored.count(), 2);
    assert_eq!(stored.subject(), &plan);
    assert_eq!(stored.params()["message"], "Timeout");
    assert!(
        repo.find_open(AlertKind::LowSpace, &space)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(repo.resolved(None).await.unwrap(), vec![low.id()]);

    let after = t - SignedDuration::from_hours(2160);
    let all = AlertFilter {
        resolved_after: Some(after),
        ..AlertFilter::default()
    };
    let (rows, total) = reader.list(&all, PageRequest::first(10)).await.unwrap();
    assert_eq!(total, 2);
    assert_eq!(rows[0].kind, AlertKind::LowSpace, "newest first");
    assert_eq!(rows[0].server_id, Some(server));
    assert!(rows[0].read_at.is_some());
    assert_eq!(rows[1].count, 2);
    let open = AlertFilter {
        open_only: true,
        search: Some("TIMEOUT".into()),
        ..all.clone()
    };
    assert_eq!(
        reader.list(&open, PageRequest::first(10)).await.unwrap().1,
        1
    );
    let counts = reader.counts(after).await.unwrap();
    assert_eq!(
        (counts.unread, counts.open, counts.open_critical),
        (1, 1, 1)
    );

    // Rebuilding the read model from the outbox gives the same list and bell.
    let before = reader.list(&all, PageRequest::first(10)).await.unwrap();
    p.projections.rebuild().await.unwrap();
    assert_eq!(
        reader.list(&all, PageRequest::first(10)).await.unwrap(),
        before
    );
    assert_eq!(reader.counts(after).await.unwrap(), counts);

    // Clearing the resolved ones (the handler records `AlertsCleared`).
    repo.remove(&[low.id(), failed.id()]).await.unwrap();
    p.outbox
        .append(vec![DomainEvent::Alert(AlertEvent::AlertsCleared {
            alert_ids: vec![low.id()],
            occurred_at: t + SignedDuration::from_hours(5),
        })])
        .await
        .unwrap();
    p.projections.catch_up().await.unwrap();
    assert!(
        repo.get(failed.id()).await.unwrap().is_some(),
        "open ones are never deleted"
    );
    assert_eq!(
        reader.list(&all, PageRequest::first(10)).await.unwrap().1,
        1
    );
}
