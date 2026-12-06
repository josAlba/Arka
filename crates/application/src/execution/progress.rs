//! In-memory [`ProgressRegistry`]: the latest sample of every active run, with throughput
//! (smoothed) and ETA computed from the [`Clock`]. Pure logic, usable as-is by the app.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use arka_domain::execution::RunPhase;
use arka_domain::shared::{PlanId, RunId, ServerId};
use arka_time::Timestamp;

use crate::dto::RunProgressDto;
use crate::ports::{Clock, ProgressRegistry, ProgressSink, ProgressUpdate};

struct Entry {
    plan: PlanId,
    server: ServerId,
    last: Option<ProgressUpdate>,
    sampled_at: Option<Timestamp>,
    speed_sample: Option<(Timestamp, u64, u64)>,
    files_per_second: Option<u64>,
    attempt: u8,
    /// On a revised estimate, distribute the remaining fraction over the remaining bytes.
    anchor: (u64, f64),
    fraction: f64,
    throughput_bps: u64,
    /// The bandwidth limit of the current phase.
    limit_bps: Option<u64>,
}

type Runs = Arc<Mutex<HashMap<RunId, Entry>>>;

/// Default [`ProgressRegistry`].
pub struct MemoryProgressRegistry {
    clock: Arc<dyn Clock>,
    runs: Runs,
    /// Called when a run opens, so the sampler can wake only when there is work.
    activity: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl MemoryProgressRegistry {
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            runs: Arc::default(),
            activity: None,
        }
    }

    /// Calls `notify` when a run is registered (the sampler sleeps until then).
    #[must_use]
    pub fn with_activity_notifier(mut self, notify: impl Fn() + Send + Sync + 'static) -> Self {
        self.activity = Some(Arc::new(notify));
        self
    }
}

struct Sink {
    run: RunId,
    clock: Arc<dyn Clock>,
    runs: Runs,
}

impl ProgressSink for Sink {
    fn begin_attempt(&self, attempt: u8) {
        let mut runs = self.runs.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(e) = runs.get_mut(&self.run) {
            e.attempt = attempt;
            e.last = None;
            e.anchor = (0, 0.0);
            e.fraction = 0.0;
            e.speed_sample = None;
            e.files_per_second = None;
            e.throughput_bps = 0;
            e.limit_bps = None;
        }
    }

    fn publish(&self, update: ProgressUpdate) {
        let now = self.clock.now();
        let mut runs = self.runs.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = runs.get_mut(&self.run) else {
            return;
        };
        if let Some(total) = update.bytes_total.filter(|t| *t > 0) {
            if let Some(last) = &entry.last
                && last.bytes_total.is_some_and(|t| t != total)
            {
                entry.anchor = (last.bytes_done, entry.fraction);
            }
            let (base, fraction) = entry.anchor;
            let remaining = total.saturating_sub(base).max(1) as f64;
            let advance = update.bytes_done.saturating_sub(base) as f64 / remaining;
            entry.fraction = entry
                .fraction
                .max(fraction + advance * (1.0 - fraction))
                .min(0.99);
        }
        let sample = (now, update.bytes_done, update.items_done);
        if entry
            .last
            .as_ref()
            .is_some_and(|last| last.phase != update.phase)
        {
            entry.speed_sample = None;
            entry.files_per_second = None;
        }
        let (at, bytes, items) = *entry.speed_sample.get_or_insert(sample);
        if update.bytes_done < bytes {
            entry.speed_sample = Some(sample);
            entry.throughput_bps = 0;
        } else {
            let ms = u64::try_from((now - at).as_millis()).unwrap_or(0);
            if ms >= 100 {
                let instant = (update.bytes_done - bytes).saturating_mul(1000) / ms;
                entry.speed_sample = Some(sample);
                if update.phase == RunPhase::Extracting && update.items_total.is_some() {
                    entry.files_per_second =
                        Some(update.items_done.saturating_sub(items).saturating_mul(1000) / ms);
                }
                // Exponential moving average (70 % history) to avoid jumpy numbers.
                entry.throughput_bps = if entry.throughput_bps == 0 {
                    instant
                } else {
                    (entry.throughput_bps.saturating_mul(7) + instant.saturating_mul(3)) / 10
                };
            }
        }
        if update.phase >= RunPhase::Retention {
            entry.throughput_bps = 0;
        }
        if entry.last.as_ref().is_some_and(|l| l.phase != update.phase) {
            entry.limit_bps = None;
        }
        entry.last = Some(update);
        entry.sampled_at = Some(now);
    }

    fn limit(&self, limit_bps: Option<u64>) {
        let mut runs = self.runs.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = runs.get_mut(&self.run) {
            entry.limit_bps = limit_bps;
        }
    }
}

impl ProgressRegistry for MemoryProgressRegistry {
    fn open(&self, run: RunId, plan: PlanId, server: ServerId) -> Arc<dyn ProgressSink> {
        self.runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                run,
                Entry {
                    plan,
                    server,
                    last: None,
                    sampled_at: None,
                    speed_sample: None,
                    attempt: 1,
                    files_per_second: None,
                    fraction: 0.0,
                    anchor: (0, 0.0),
                    throughput_bps: 0,
                    limit_bps: None,
                },
            );
        if let Some(notify) = &self.activity {
            notify();
        }
        Arc::new(Sink {
            run,
            clock: self.clock.clone(),
            runs: self.runs.clone(),
        })
    }

    fn close(&self, run: RunId) {
        self.runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&run);
    }

    fn snapshot(&self) -> Vec<RunProgressDto> {
        let now = self.clock.now();
        let runs = self.runs.lock().unwrap_or_else(PoisonError::into_inner);
        let mut out: Vec<_> = runs
            .iter()
            .filter_map(|(id, e)| {
                let last = e.last.as_ref()?;
                let stale = e.sampled_at.is_some_and(|at| (now - at).as_secs() >= 5);
                let throughput_bps = if stale { 0 } else { e.throughput_bps };
                let eta_s = last.bytes_total.filter(|_| !stale).and_then(|total| {
                    crate::ports::eta_seconds(
                        total.saturating_sub(last.bytes_done),
                        throughput_bps,
                        e.limit_bps,
                    )
                });
                Some(RunProgressDto {
                    retry_attempt: (e.attempt > 1).then_some(e.attempt),
                    percent: last
                        .bytes_total
                        .filter(|t| *t > 0)
                        .map(|_| (100.0 * e.fraction).round() as u8),
                    files_per_second: e.files_per_second.map(|rate| if stale { 0 } else { rate }),
                    run_id: id.to_string(),
                    plan_id: e.plan.to_string(),
                    server_id: e.server.to_string(),
                    phase: last.phase.into(),
                    bytes_done: last.bytes_done,
                    bytes_total: last.bytes_total,
                    items_done: last.items_done,
                    items_total: last.items_total,
                    throughput_bps,
                    eta_s,
                    current_item: last.current_item.clone(),
                    limit_bps: e.limit_bps,
                    step: last.step,
                    found_bytes: last.found_bytes,
                    found_dirs: last.found_dirs,
                })
            })
            .collect();
        out.sort_by(|a, b| a.run_id.cmp(&b.run_id));
        out
    }
}

#[cfg(test)]
mod tests {
    use arka_time::SignedDuration;

    use super::*;
    use crate::testing::FixedClock;

    fn update(bytes: u64) -> ProgressUpdate {
        ProgressUpdate {
            phase: RunPhase::Extracting,
            bytes_done: bytes,
            bytes_total: Some(10_000),
            items_done: 1,
            items_total: Some(3),
            current_item: Some("orders".into()),
            step: None,
            found_bytes: None,
            found_dirs: None,
        }
    }

    #[test]
    fn revised_estimate_uses_remaining_work_and_retry_resets_it() {
        let registry = MemoryProgressRegistry::new(Arc::new(FixedClock::default()));
        let sink = registry.open(RunId::new(), PlanId::new(), ServerId::new());
        sink.publish(update(2500));
        assert_eq!(registry.snapshot()[0].percent, Some(25));
        let mut larger = update(2500);
        larger.bytes_total = Some(17500);
        sink.publish(larger.clone());
        assert_eq!(registry.snapshot()[0].percent, Some(25));
        larger.bytes_done = 12500;
        sink.publish(larger.clone());
        assert_eq!(registry.snapshot()[0].percent, Some(75));
        larger.bytes_done = 17500;
        sink.publish(larger);
        assert_eq!(registry.snapshot()[0].percent, Some(99));
        sink.begin_attempt(2);
        sink.publish(update(0));
        let retry = registry.snapshot();
        assert_eq!(retry[0].retry_attempt, Some(2));
        assert_eq!(retry[0].percent, Some(0));
    }

    #[test]
    fn a_smaller_revised_total_never_moves_the_percent_backwards() {
        let registry = MemoryProgressRegistry::new(Arc::new(FixedClock::default()));
        let sink = registry.open(RunId::new(), PlanId::new(), ServerId::new());
        sink.publish(update(5000));
        assert_eq!(registry.snapshot()[0].percent, Some(50));
        let mut smaller = update(5000);
        smaller.bytes_total = Some(8000);
        sink.publish(smaller);
        assert_eq!(registry.snapshot()[0].percent, Some(50));
        // An out-of-order sample within the same attempt never rewinds the bar either.
        sink.publish(update(4000));
        assert_eq!(registry.snapshot()[0].percent, Some(50));
    }

    #[test]
    fn computes_throughput_and_eta() {
        let clock = Arc::new(FixedClock::default());
        let registry = MemoryProgressRegistry::new(clock.clone());
        let run = RunId::new();
        let sink = registry.open(run, PlanId::new(), ServerId::new());
        assert!(registry.snapshot().is_empty(), "no sample yet");
        sink.publish(update(0));
        clock.advance(SignedDuration::from_secs(1));
        sink.publish(update(1000));
        let snap = registry.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].throughput_bps, 1000);
        assert_eq!(snap[0].eta_s, Some(9));
        assert_eq!(snap[0].current_item.as_deref(), Some("orders"));
        clock.advance(SignedDuration::from_secs(5));
        let stale = registry.snapshot();
        assert_eq!(stale[0].throughput_bps, 0);
        assert_eq!(stale[0].eta_s, None);
        registry.close(run);
        sink.publish(update(2000));
        assert!(registry.snapshot().is_empty());
    }
}
