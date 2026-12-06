use std::sync::{Arc, Mutex};

use arka_domain::ops::space::{SpaceLevel, SpacePath, SpaceReading, SpaceSubject};
use arka_domain::shared::{ByteSize, DestinationId, PlanId, RunId, ServerId, VersionId};
use arka_domain::storage::THIS_MAC_DESTINATION;
use arka_time::{SignedDuration, Timestamp};
use async_trait::async_trait;
use futures::executor::block_on;

use super::dto::StatsRangeDto;
use super::ports::{PlanRunRow, RunEnd, StatsReader, StoredCopyRow};
use super::queries::{
    GetPlanStats, GetPlanStatsHandler, GetStorageGrowth, GetStorageGrowthHandler,
};
use super::{StatsContext, series};
use crate::bus::QueryHandler;
use crate::ports::RepoError;
use crate::space::ports::{SpacePathRow, SpaceReader};
use crate::testing::FixedClock;

const GB: u64 = 1_000_000_000;

fn now() -> Timestamp {
    arka_time::utc_at(2026, 11, 26, 12, 0, 0).unwrap()
}

#[derive(Default)]
struct FakeStats {
    runs: Vec<PlanRunRow>,
    copies: Vec<StoredCopyRow>,
    asked: Mutex<Vec<Timestamp>>,
}

#[async_trait]
impl StatsReader for FakeStats {
    async fn plan_runs(
        &self,
        plan: PlanId,
        since: Timestamp,
    ) -> Result<Vec<PlanRunRow>, RepoError> {
        self.asked.lock().unwrap().push(since);
        Ok(self
            .runs
            .iter()
            .filter(|r| r.plan_id == plan && r.finished_at >= since)
            .cloned()
            .collect())
    }

    async fn stored_copies(
        &self,
        destination: DestinationId,
        since: Timestamp,
    ) -> Result<Vec<StoredCopyRow>, RepoError> {
        Ok(self
            .copies
            .iter()
            .filter(|c| c.destination_id == destination)
            .filter(|c| c.deleted_at.is_none_or(|d| d > since))
            .cloned()
            .collect())
    }
}

struct FakeSpace(Option<SpaceReading>);

#[async_trait]
impl SpaceReader for FakeSpace {
    async fn paths(&self, subject: Option<SpaceSubject>) -> Result<Vec<SpacePathRow>, RepoError> {
        Ok(vec![SpacePathRow {
            subject: subject.unwrap_or(SpaceSubject::ThisMac),
            path: SpacePath::new("/").unwrap(),
            level: SpaceLevel::Ok,
            reading: self.0,
            shortfall: None,
            unavailable: None,
            measured_at: Some(now()),
            observed_at: now(),
        }])
    }
}

fn run(plan: PlanId, days_ago: i64, outcome: RunEnd, original: u64, stored: u64) -> PlanRunRow {
    PlanRunRow {
        run_id: RunId::new(),
        plan_id: plan,
        server_id: ServerId::new(),
        finished_at: now() - SignedDuration::from_hours(24 * (days_ago)),
        outcome,
        trigger: "scheduled".into(),
        duration_ms: 60_000,
        phases: vec![
            ("preparing".into(), 1_000),
            ("extracting".into(), 30_000),
            ("compressing".into(), 10_000),
            ("verifying".into(), 4_000),
        ],
        original_bytes: (outcome == RunEnd::Succeeded).then_some(original),
        stored_bytes: (outcome == RunEnd::Succeeded).then_some(stored),
        warnings: 0,
    }
}

fn ctx(stats: FakeStats, reading: Option<SpaceReading>) -> StatsContext {
    StatsContext {
        reader: Arc::new(stats),
        space: Arc::new(FakeSpace(reading)),
        clock: Arc::new(FixedClock::at(now())),
    }
}

#[test]
fn the_summary_counts_outcomes_and_averages_successful_runs() {
    let plan = PlanId::new();
    let rows = vec![
        run(plan, 5, RunEnd::Succeeded, 4 * GB, GB),
        run(plan, 4, RunEnd::Failed, 0, 0),
        run(plan, 3, RunEnd::Cancelled, 0, 0),
        run(plan, 2, RunEnd::Succeeded, 8 * GB, 2 * GB),
    ];
    let s = series::summary(&rows);
    assert_eq!((s.runs, s.succeeded, s.failed, s.cancelled), (4, 2, 1, 1));
    // Cancelled runs are not failures.
    assert_eq!(s.success_percent, Some(67));
    assert_eq!(s.avg_duration_ms, Some(60_000));
    assert_eq!(s.last_original_bytes, Some(8 * GB));
    assert_eq!(s.savings_percent, Some(75));
    // 8 GB read and compressed in 40 s.
    let p = series::point(&rows[3]);
    assert_eq!(p.throughput_bps, Some(200_000_000));
    assert_eq!(s.avg_throughput_bps, Some(150_000_000));
    let phases: Vec<&str> = s.phase_avg_ms.iter().map(|p| p.phase.as_str()).collect();
    assert_eq!(
        phases,
        ["preparing", "extracting", "compressing", "verifying"]
    );
    let empty = series::summary(&[]);
    assert_eq!((empty.success_percent, empty.avg_duration_ms), (None, None));
}

#[test]
fn plan_stats_read_the_window_of_the_range() {
    let plan = PlanId::new();
    let stats = FakeStats {
        runs: vec![
            run(plan, 200, RunEnd::Succeeded, GB, GB / 2),
            run(plan, 60, RunEnd::Succeeded, GB, GB / 2),
            run(plan, 10, RunEnd::Failed, 0, 0),
            run(PlanId::new(), 1, RunEnd::Succeeded, GB, GB),
        ],
        ..FakeStats::default()
    };
    let handler = GetPlanStatsHandler::new(&ctx(stats, None));
    let ask = |range| GetPlanStats {
        plan_id: plan.to_string(),
        range,
    };
    let month = block_on(handler.handle(ask(StatsRangeDto::Days30))).unwrap();
    assert_eq!(month.runs.len(), 1);
    assert_eq!(month.runs[0].outcome, "failed");
    assert_eq!(month.to, "2026-11-26T12:00:00Z");
    assert_eq!(month.from, "2026-10-27T12:00:00Z");
    assert_eq!(
        block_on(handler.handle(ask(StatsRangeDto::Days90)))
            .unwrap()
            .runs
            .len(),
        2
    );
    let year = block_on(handler.handle(ask(StatsRangeDto::Year))).unwrap();
    assert_eq!(year.runs.len(), 3);
    assert_eq!(year.summary.success_percent, Some(67));
}

fn copy(
    days_ago: i64,
    deleted_days_ago: Option<i64>,
    bytes: u64,
    plan: PlanId,
    server: ServerId,
) -> StoredCopyRow {
    StoredCopyRow {
        destination_id: THIS_MAC_DESTINATION,
        version_id: VersionId::new(),
        plan_id: plan,
        server_id: server,
        bytes,
        stored_at: now() - SignedDuration::from_hours(24 * (days_ago)),
        deleted_at: deleted_days_ago.map(|d| now() - SignedDuration::from_hours(24 * (d))),
    }
}

#[test]
fn the_daily_series_counts_what_was_kept_at_the_end_of_each_day() {
    let (plan, server) = (PlanId::new(), ServerId::new());
    let copies = vec![
        copy(5, Some(2), GB, plan, server),
        copy(3, None, 2 * GB, plan, server),
        copy(0, None, 4 * GB, plan, server),
    ];
    let from = now() - SignedDuration::from_hours(144);
    let points = series::daily(&copies, from, now());
    assert_eq!(points.len(), 7);
    assert_eq!(points[0].day, "2026-11-20");
    let bytes: Vec<u64> = points.iter().map(|p| p.bytes / GB).collect();
    assert_eq!(bytes, [0, 1, 1, 3, 2, 2, 6]);
    assert_eq!(points[6].versions, 2);
    let slices = series::breakdown(&copies, now());
    assert_eq!(slices.len(), 1);
    assert_eq!((slices[0].bytes, slices[0].versions), (6 * GB, 2));
}

#[test]
fn storage_growth_forecasts_when_the_disk_fills_up() {
    let (plan, server) = (PlanId::new(), ServerId::new());
    let other = PlanId::new();
    // One copy of 1 GB a day for the last 29 days, never deleted, and a small other task.
    let mut copies: Vec<StoredCopyRow> = (0..29).map(|d| copy(d, None, GB, plan, server)).collect();
    copies.push(copy(40, None, GB / 10, other, server));
    let stats = FakeStats {
        copies,
        ..FakeStats::default()
    };
    let reading =
        SpaceReading::new(Some(ByteSize::new(500 * GB)), ByteSize::new(120 * GB)).unwrap();
    let handler = GetStorageGrowthHandler::new(&ctx(stats, Some(reading)));
    let dto = block_on(handler.handle(GetStorageGrowth {
        destination_id: None,
        range: StatsRangeDto::Days30,
    }))
    .unwrap();
    assert_eq!(dto.destination_id, THIS_MAC_DESTINATION.to_string());
    assert_eq!(dto.points.len(), 30);
    assert_eq!(dto.used_bytes, 29 * GB + GB / 10);
    assert_eq!(dto.free_bytes, Some(120 * GB));
    assert_eq!(
        dto.bytes_per_day.map(|b| (b as f64 / GB as f64).round()),
        Some(1.0)
    );
    assert_eq!(dto.days_until_full, Some(120));
    assert_eq!(dto.full_at.as_deref(), Some("2027-03-26T12:00:00Z"));
    assert_eq!(dto.breakdown.len(), 2);
    assert_eq!(dto.breakdown[0].plan_id, plan.to_string());
    // Unknown space: the pace without a date.
    let handler = GetStorageGrowthHandler::new(&ctx(FakeStats::default(), None));
    let empty = block_on(handler.handle(GetStorageGrowth {
        destination_id: Some(DestinationId::new().to_string()),
        range: StatsRangeDto::Days90,
    }))
    .unwrap();
    assert_eq!(
        (empty.used_bytes, empty.bytes_per_day, empty.days_until_full),
        (0, None, None)
    );
}
