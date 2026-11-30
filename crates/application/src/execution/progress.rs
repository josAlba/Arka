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
    /// The bandwidth limit of the current phase.
    limit_bps: Option<u64>,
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
        let now = self.clock.now();
        let mut runs = self.runs.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = runs.get_mut(&self.run) else {
            return;
        };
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
                    throughput_bps: 0,
                    limit_bps: None,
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
        let runs = self.runs.lock().unwrap_or_else(PoisonError::into_inner);
        let mut out: Vec<_> = runs
            .iter()
            .filter_map(|(id, e)| {
                let last = e.last.as_ref()?;
                let eta_s = last.bytes_total.and_then(|total| {
                    crate::ports::eta_seconds(
                        total.saturating_sub(last.bytes_done),
                        e.throughput_bps,
                        e.limit_bps,
                    )
                });
                Some(RunProgressDto {
                    run_id: id.to_string(),
                    plan_id: e.plan.to_string(),
                    server_id: e.server.to_string(),
                    phase: last.phase.into(),
                    bytes_done: last.bytes_done,
                    bytes_total: last.bytes_total,
                    items_done: last.items_done,
                    items_total: last.items_total,
                    throughput_bps: e.throughput_bps,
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
            step: None,
            found_bytes: None,
            found_dirs: None,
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
}
