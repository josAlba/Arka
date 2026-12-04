//! In-memory [`ProgressRegistry`]: the latest sample of every active run, with throughput
//! (smoothed) and ETA computed from the [`Clock`]. Pure logic, usable as-is by the app.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use arka_domain::execution::RunPhase;
use arka_domain::shared::{PlanId, RunId, ServerId};
use chrono::{DateTime, Utc};

use crate::dto::RunProgressDto;
use crate::ports::{Clock, ProgressRegistry, ProgressSink, ProgressUpdate};

struct Entry {
    plan: PlanId,
    server: ServerId,
    last: Option<ProgressUpdate>,
    sampled_at: Option<DateTime<Utc>>,
    throughput_bps: u64,
    completion: Option<u16>,
}

type Runs = Arc<Mutex<HashMap<RunId, Entry>>>;

/// Default [`ProgressRegistry`].
pub struct MemoryProgressRegistry {
    clock: Arc<dyn Clock>,
    runs: Runs,
}

impl MemoryProgressRegistry {
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            runs: Arc::default(),
        }
    }
}

struct Sink {
    run: RunId,
    clock: Arc<dyn Clock>,
    runs: Runs,
}

impl ProgressSink for Sink {
    fn publish(&self, update: ProgressUpdate) {
        self.record(update, None);
    }

    fn publish_completion(&self, update: ProgressUpdate, completion: u16) {
        self.record(update, Some(completion));
    }
}

impl Sink {
    fn record(&self, update: ProgressUpdate, completion: Option<u16>) {
        let now = self.clock.now();
        let mut runs = self.runs.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = runs.get_mut(&self.run) else {
            return;
        };
        // Preparing after another phase is a new attempt, not a backwards estimate.
        if update.phase == RunPhase::Preparing
            && entry
                .last
                .as_ref()
                .is_some_and(|last| last.phase != RunPhase::Preparing)
        {
            entry.completion = None;
            entry.throughput_bps = 0;
            entry.sampled_at = None;
        }
        if let Some(completion) = completion {
            entry.completion = Some(entry.completion.unwrap_or(0).max(completion.min(10_000)));
        }
        if let (Some(last), Some(at)) = (&entry.last, entry.sampled_at) {
            let ms = u64::try_from((now - at).num_milliseconds()).unwrap_or(0);
            if ms > 0 && update.bytes_done >= last.bytes_done {
                let instant = (update.bytes_done - last.bytes_done).saturating_mul(1000) / ms;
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
        entry.last = Some(update);
        entry.sampled_at = Some(now);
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
                    throughput_bps: 0,
                    completion: None,
                },
            );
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
                let throughput_bps = if e.sampled_at.is_some_and(|at| (now - at).num_seconds() < 3)
                {
                    e.throughput_bps
                } else {
                    0
                };
                let eta_s = match (last.bytes_total, throughput_bps) {
                    (Some(total), bps) if bps > 0 => {
                        Some(total.saturating_sub(last.bytes_done) / bps)
                    }
                    _ => None,
                };
                Some(RunProgressDto {
                    run_id: id.to_string(),
                    plan_id: e.plan.to_string(),
                    server_id: e.server.to_string(),
                    phase: last.phase.into(),
                    completion: e.completion,
                    bytes_done: last.bytes_done,
                    bytes_total: last.bytes_total,
                    items_done: last.items_done,
                    items_total: last.items_total,
                    throughput_bps,
                    eta_s,
                    current_item: last.current_item.clone(),
                })
            })
            .collect();
        out.sort_by(|a, b| a.run_id.cmp(&b.run_id));
        out
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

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
        }
    }

    #[test]
    fn computes_throughput_and_eta() {
        let clock = Arc::new(FixedClock::default());
        let registry = MemoryProgressRegistry::new(clock.clone());
        let run = RunId::new();
        let sink = registry.open(run, PlanId::new(), ServerId::new());
        assert!(registry.snapshot().is_empty(), "no sample yet");
        sink.publish(update(0));
        clock.advance(TimeDelta::seconds(1));
        sink.publish(update(1000));
        let snap = registry.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].throughput_bps, 1000);
        assert_eq!(snap[0].eta_s, Some(9));
        assert_eq!(snap[0].current_item.as_deref(), Some("orders"));
        registry.close(run);
        sink.publish(update(2000));
        assert!(registry.snapshot().is_empty());
    }

    #[test]
    fn stale_samples_do_not_keep_a_positive_speed_and_eta() {
        let clock = Arc::new(FixedClock::default());
        let registry = MemoryProgressRegistry::new(clock.clone());
        let sink = registry.open(RunId::new(), PlanId::new(), ServerId::new());
        sink.publish(update(0));
        clock.advance(TimeDelta::seconds(1));
        sink.publish(update(1000));
        assert!(registry.snapshot()[0].throughput_bps > 0);
        clock.advance(TimeDelta::seconds(5));
        let sample = &registry.snapshot()[0];
        assert_eq!(sample.throughput_bps, 0);
        assert_eq!(sample.eta_s, None);
    }

    #[test]
    fn completion_is_monotone_within_an_attempt_and_resets_on_retry() {
        let registry = MemoryProgressRegistry::new(Arc::new(FixedClock::default()));
        let sink = registry.open(RunId::new(), PlanId::new(), ServerId::new());
        sink.publish_completion(update(100), 2000);
        sink.publish_completion(update(50), 1000);
        assert_eq!(registry.snapshot()[0].completion, Some(2000));
        sink.publish_completion(ProgressUpdate::phase_start(RunPhase::Preparing), 0);
        assert_eq!(registry.snapshot()[0].completion, Some(0));
    }
}
