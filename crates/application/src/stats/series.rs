//! Pure shaping of the charts: the points and summary of a task, and the daily series and
//! breakdown of a destination. No clock, no I/O: `now` comes from the query.

use std::collections::BTreeMap;

use arka_domain::services::GrowthForecast;
use arka_domain::shared::ByteSize;
use arka_time::Timestamp;
use arka_time::civil::{Date, Time};

use super::dto::{
    GrowthPointDto, PhaseDurationDto, PlanRunPointDto, PlanStatsSummaryDto, StorageSliceDto,
};
use super::ports::{PlanRunRow, RunEnd, StoredCopyRow};
use crate::dto::timestamp;

/// Phases whose time is "reading and compressing" (the throughput of a run).
const TRANSFER_PHASES: [&str; 2] = ["extracting", "compressing"];

fn throughput(row: &PlanRunRow) -> Option<u64> {
    let bytes = row.original_bytes?;
    let ms: u64 = row
        .phases
        .iter()
        .filter(|(p, _)| TRANSFER_PHASES.contains(&p.as_str()))
        .map(|(_, ms)| ms)
        .sum();
    (ms > 0).then(|| bytes.saturating_mul(1000) / ms)
}

/// A run as a point of the charts.
#[must_use]
pub fn point(row: &PlanRunRow) -> PlanRunPointDto {
    PlanRunPointDto {
        run_id: row.run_id.to_string(),
        finished_at: timestamp(row.finished_at),
        outcome: row.outcome.as_str().to_owned(),
        trigger: row.trigger.clone(),
        duration_ms: row.duration_ms,
        phases: row
            .phases
            .iter()
            .map(|(phase, ms)| PhaseDurationDto {
                phase: phase.clone(),
                ms: *ms,
            })
            .collect(),
        original_bytes: row.original_bytes,
        stored_bytes: row.stored_bytes,
        throughput_bps: throughput(row),
        warnings: row.warnings,
    }
}

fn average(values: impl Iterator<Item = u64>) -> Option<u64> {
    let (sum, n) = values.fold((0u128, 0u128), |(s, n), v| (s + u128::from(v), n + 1));
    (n > 0).then(|| u64::try_from(sum / n).unwrap_or(u64::MAX))
}

fn percent(part: u64, whole: u64) -> Option<u32> {
    (whole > 0).then(|| {
        u32::try_from((u128::from(part) * 100 + u128::from(whole) / 2) / u128::from(whole))
            .unwrap_or(100)
    })
}

/// The numbers of a window of runs (oldest first).
#[must_use]
pub fn summary(rows: &[PlanRunRow]) -> PlanStatsSummaryDto {
    let count =
        |end| u32::try_from(rows.iter().filter(|r| r.outcome == end).count()).unwrap_or(u32::MAX);
    let (succeeded, failed, cancelled) = (
        count(RunEnd::Succeeded),
        count(RunEnd::Failed),
        count(RunEnd::Cancelled),
    );
    let ok: Vec<&PlanRunRow> = rows
        .iter()
        .filter(|r| r.outcome == RunEnd::Succeeded)
        .collect();
    let last = ok.iter().rev().find(|r| r.original_bytes.is_some());
    let (last_original, last_stored) = (
        last.and_then(|r| r.original_bytes),
        last.and_then(|r| r.stored_bytes),
    );
    let mut phases: BTreeMap<usize, (String, Vec<u64>)> = BTreeMap::new();
    for row in &ok {
        for (i, (phase, ms)) in row.phases.iter().enumerate() {
            let order = arka_domain::execution::RunPhase::ALL
                .iter()
                .position(|p| p.as_str() == phase)
                .unwrap_or(usize::MAX - i);
            phases
                .entry(order)
                .or_insert_with(|| (phase.clone(), Vec::new()))
                .1
                .push(*ms);
        }
    }
    PlanStatsSummaryDto {
        runs: u32::try_from(rows.len()).unwrap_or(u32::MAX),
        succeeded,
        failed,
        cancelled,
        success_percent: percent(u64::from(succeeded), u64::from(succeeded + failed)),
        avg_duration_ms: average(ok.iter().map(|r| r.duration_ms)),
        avg_throughput_bps: average(ok.iter().filter_map(|r| throughput(r))),
        last_original_bytes: last_original,
        last_stored_bytes: last_stored,
        savings_percent: match (last_original, last_stored) {
            (Some(o), Some(s)) if o > 0 => percent(o.saturating_sub(s), o),
            _ => None,
        },
        phase_avg_ms: phases
            .into_values()
            .filter_map(|(phase, values)| {
                average(values.into_iter()).map(|ms| PhaseDurationDto { phase, ms })
            })
            .collect(),
    }
}

/// The end of the UTC day `day` (the size a day shows is the one at its end).
fn end_of(day: Date) -> Timestamp {
    arka_time::civil_to_timestamp(day.tomorrow().unwrap_or(day).to_datetime(Time::MIN))
        .unwrap_or(Timestamp::UNIX_EPOCH)
}

/// What `copies` kept at the end of every UTC day from `from` to `now` (both included).
#[must_use]
pub fn daily(copies: &[StoredCopyRow], from: Timestamp, now: Timestamp) -> Vec<GrowthPointDto> {
    let mut out = Vec::new();
    let mut day = arka_time::timestamp_to_date(from);
    let last = arka_time::timestamp_to_date(now);
    while day <= last {
        // Today ends now: what is kept at this moment.
        let at = if day == last { now } else { end_of(day) };
        let alive = copies
            .iter()
            .filter(|c| c.stored_at <= at && c.deleted_at.is_none_or(|d| d > at));
        let (bytes, versions) = alive.fold((0u64, 0u32), |(b, n), c| {
            (b.saturating_add(c.bytes), n.saturating_add(1))
        });
        out.push(GrowthPointDto {
            day: day.strftime("%Y-%m-%d").to_string(),
            bytes,
            versions,
        });
        let Ok(next) = day.tomorrow() else {
            break;
        };
        day = next;
    }
    out
}

/// What each task keeps now, biggest first.
#[must_use]
pub fn breakdown(copies: &[StoredCopyRow], now: Timestamp) -> Vec<StorageSliceDto> {
    let mut by_plan: BTreeMap<(String, String), (u64, u32)> = BTreeMap::new();
    for c in copies
        .iter()
        .filter(|c| c.stored_at <= now && c.deleted_at.is_none_or(|d| d > now))
    {
        let entry = by_plan
            .entry((c.server_id.to_string(), c.plan_id.to_string()))
            .or_default();
        entry.0 = entry.0.saturating_add(c.bytes);
        entry.1 = entry.1.saturating_add(1);
    }
    let mut slices: Vec<StorageSliceDto> = by_plan
        .into_iter()
        .map(
            |((server_id, plan_id), (bytes, versions))| StorageSliceDto {
                server_id,
                plan_id,
                bytes,
                versions,
            },
        )
        .collect();
    slices.sort_by(|a, b| {
        b.bytes
            .cmp(&a.bytes)
            .then_with(|| a.plan_id.cmp(&b.plan_id))
    });
    slices
}

/// The pace and the days until full of a daily series.
#[must_use]
pub fn forecast(points: &[GrowthPointDto], free: Option<u64>) -> Option<(i64, Option<u32>)> {
    let series: Vec<(Timestamp, ByteSize)> = points
        .iter()
        .filter_map(|p| {
            Date::strptime("%Y-%m-%d", &p.day)
                .ok()
                .and_then(|d| arka_time::civil_to_timestamp(d.to_datetime(Time::MIN)))
                .map(|at| (at, ByteSize::new(p.bytes)))
        })
        .collect();
    let f = GrowthForecast::estimate(&series, free.map(ByteSize::new))?;
    #[allow(clippy::cast_possible_truncation)]
    Some((f.bytes_per_day.round() as i64, f.days_until_full))
}
