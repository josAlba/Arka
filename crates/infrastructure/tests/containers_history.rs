//! The aggregated history of the container metrics (SDD §10.5, phase 3) over SQLite, with a
//! fixed clock: minutes from the samples, their merge into hours, and the purge (24 h of
//! minutes, 30 days of hours).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use arka_application::containers::dto::ContainerMetricsDto;
use arka_application::containers::ports::{HistoryResolution, MetricsHistoryReader};
use arka_domain::shared::ServerId;
use arka_infrastructure::containers::SqliteMetricsHistory;
use arka_infrastructure::persistence::Database;
use arka_time::{SignedDuration, Timestamp};

fn sample(cpu: f64, mem: u64) -> ContainerMetricsDto {
    ContainerMetricsDto {
        id: "a".repeat(64),
        cpu_percent: cpu,
        memory_bytes: mem,
        memory_limit_bytes: Some(1 << 30),
        net_rx_bps: 100.0,
        net_tx_bps: 50.0,
        block_read_bps: 10.0,
        block_write_bps: 5.0,
    }
}

/// 2026-11-27 10:00:00 UTC.
fn t0() -> Timestamp {
    arka_time::from_unix(1_795_773_600, 0).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn minutes_merge_into_hours_and_old_points_are_purged() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let history = SqliteMetricsHistory::new(db);
    let server = ServerId::new();
    let other = ServerId::new();
    let name = "shop-db".to_owned();
    // Minute 0: 10 % and 30 %; minute 1: 50 % (two samples of 2 s, one of the next minute).
    let at = |s: i64| t0() + SignedDuration::from_secs(s);
    history
        .add(server, &[(name.clone(), sample(10.0, 100))], at(0))
        .await
        .unwrap();
    history
        .add(server, &[(name.clone(), sample(30.0, 300))], at(2))
        .await
        .unwrap();
    history
        .add(server, &[(name.clone(), sample(50.0, 500))], at(61))
        .await
        .unwrap();
    // Another server and container never mix.
    history
        .add(other, &[(name.clone(), sample(99.0, 9))], at(0))
        .await
        .unwrap();
    // The next hour (minute 60).
    history
        .add(server, &[(name.clone(), sample(70.0, 700))], at(3_600))
        .await
        .unwrap();
    history.close_minutes(None, at(3_700)).await.unwrap();

    let minutes = history
        .points(
            server,
            &name,
            HistoryResolution::Minute,
            t0() - SignedDuration::from_hours(1),
        )
        .await
        .unwrap();
    assert_eq!(minutes.len(), 3);
    assert_eq!(minutes[0].at, t0());
    assert_eq!(minutes[0].samples, 2);
    assert!((minutes[0].cpu_avg - 20.0).abs() < 1e-9);
    assert!((minutes[0].cpu_max - 30.0).abs() < 1e-9);
    assert!((minutes[0].memory_max - 300.0).abs() < 1e-9);
    assert_eq!(minutes[0].memory_limit, Some(1 << 30));
    let hours = history
        .points(
            server,
            &name,
            HistoryResolution::Hour,
            t0() - SignedDuration::from_hours(1),
        )
        .await
        .unwrap();
    assert_eq!(hours.len(), 2);
    // Weighted by samples: (10 + 30 + 50) / 3.
    assert_eq!(hours[0].samples, 3);
    assert!((hours[0].cpu_avg - 30.0).abs() < 1e-9);
    assert!((hours[0].cpu_max - 50.0).abs() < 1e-9);
    assert!((hours[0].net_rx - 100.0).abs() < 1e-9);
    assert_eq!(hours[1].samples, 1);
    let theirs = history
        .points(
            other,
            &name,
            HistoryResolution::Minute,
            t0() - SignedDuration::from_hours(1),
        )
        .await
        .unwrap();
    assert_eq!(theirs.len(), 1);

    // 25 h later the minutes are gone; the hours stay.
    let deleted = history
        .purge(t0() + SignedDuration::from_hours(25) + SignedDuration::from_mins(2))
        .await
        .unwrap();
    assert!(deleted >= 3);
    assert!(
        history
            .points(
                server,
                &name,
                HistoryResolution::Minute,
                t0() - SignedDuration::from_hours(960)
            )
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        history
            .points(
                server,
                &name,
                HistoryResolution::Hour,
                t0() - SignedDuration::from_hours(960)
            )
            .await
            .unwrap()
            .len(),
        2
    );
    // After 30 days, only what is newer than 30 days stays.
    history
        .purge(t0() + SignedDuration::from_hours(720) + SignedDuration::from_mins(90))
        .await
        .unwrap();
    let left = history
        .points(
            server,
            &name,
            HistoryResolution::Hour,
            t0() - SignedDuration::from_hours(960),
        )
        .await
        .unwrap();
    assert_eq!(left.len(), 1, "10:00 is older than 30 days; 11:00 is not");
    history
        .purge(t0() + SignedDuration::from_hours(744))
        .await
        .unwrap();
    assert!(
        history
            .points(
                server,
                &name,
                HistoryResolution::Hour,
                t0() - SignedDuration::from_hours(960)
            )
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_minute_written_twice_merges_instead_of_duplicating() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let history = SqliteMetricsHistory::new(db);
    let server = ServerId::new();
    let name = "api".to_owned();
    history
        .add(server, &[(name.clone(), sample(10.0, 100))], t0())
        .await
        .unwrap();
    history
        .close_minutes(Some(server), t0() + SignedDuration::from_mins(1))
        .await
        .unwrap();
    // The monitor reconnected inside the same minute.
    history
        .add(
            server,
            &[(name.clone(), sample(30.0, 100))],
            t0() + SignedDuration::from_secs(30),
        )
        .await
        .unwrap();
    history
        .close_minutes(Some(server), t0() + SignedDuration::from_mins(2))
        .await
        .unwrap();
    let minutes = history
        .points(
            server,
            &name,
            HistoryResolution::Minute,
            t0() - SignedDuration::from_hours(1),
        )
        .await
        .unwrap();
    assert_eq!(minutes.len(), 1);
    assert_eq!(minutes[0].samples, 2);
    assert!((minutes[0].cpu_avg - 20.0).abs() < 1e-9);
}
