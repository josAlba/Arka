//! In-memory progress of the restore items being executed (`restore://progress`, SDD §15):
//! the latest sample of each item with a smoothed throughput and an ETA. Ephemeral
//! telemetry, never persisted.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use arka_domain::restore::RestorePhase;
use arka_domain::shared::{PlanId, RestoreId, RestoreItemId, ServerId};
use arka_time::Timestamp;

use crate::dto::RestoreProgressDto;
use crate::ports::Clock;

/// One sample of an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreSample {
    pub phase: RestorePhase,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub items_done: u64,
    pub items_total: Option<u64>,
    pub current_item: Option<String>,
}

impl RestoreSample {
    #[must_use]
    pub const fn phase_start(phase: RestorePhase) -> Self {
        Self {
            phase,
            bytes_done: 0,
            bytes_total: None,
            items_done: 0,
            items_total: None,
            current_item: None,
        }
    }
}

struct Entry {
    restore: RestoreId,
    server: Option<ServerId>,
    plan: Option<PlanId>,
    last: Option<RestoreSample>,
    sampled_at: Option<Timestamp>,
    throughput_bps: u64,
}

type Items = Arc<Mutex<HashMap<RestoreItemId, Entry>>>;

fn lock(items: &Items) -> std::sync::MutexGuard<'_, HashMap<RestoreItemId, Entry>> {
    items.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Progress of every item in flight. Shared by the pipeline (writes) and the UI sampler
/// (reads every 100 ms).
pub struct RestoreProgress {
    clock: Arc<dyn Clock>,
    items: Items,
    /// Called when an item opens, so the sampler can wake only when there is work.
    activity: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl RestoreProgress {
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            items: Arc::default(),
            activity: None,
        }
    }

    /// Calls `notify` when an item is registered (the sampler sleeps until then).
    #[must_use]
    pub fn with_activity_notifier(mut self, notify: impl Fn() + Send + Sync + 'static) -> Self {
        self.activity = Some(Arc::new(notify));
        self
    }

    /// Registers an item and returns its sink (the item is forgotten when the sink drops).
    #[must_use]
    pub fn open(
        &self,
        restore: RestoreId,
        item: RestoreItemId,
        server: Option<ServerId>,
        plan: Option<PlanId>,
    ) -> RestoreSink {
        lock(&self.items).insert(
            item,
            Entry {
                restore,
                server,
                plan,
                last: None,
                sampled_at: None,
                throughput_bps: 0,
            },
        );
        if let Some(notify) = &self.activity {
            notify();
        }
        RestoreSink {
            item,
            clock: self.clock.clone(),
            items: self.items.clone(),
        }
    }

    /// Latest sample of every item in flight, oldest restore first.
    #[must_use]
    pub fn snapshot(&self) -> Vec<RestoreProgressDto> {
        let items = lock(&self.items);
        let mut out: Vec<RestoreProgressDto> = items
            .iter()
            .filter_map(|(id, e)| {
                let last = e.last.as_ref()?;
                let eta_s = match (last.bytes_total, e.throughput_bps) {
                    (Some(total), bps) if bps > 0 => {
                        Some(total.saturating_sub(last.bytes_done) / bps)
                    }
                    _ => None,
                };
                Some(RestoreProgressDto {
                    restore_id: e.restore.to_string(),
                    item_id: id.to_string(),
                    server_id: e.server.map(|s| s.to_string()),
                    plan_id: e.plan.map(|p| p.to_string()),
                    phase: last.phase.into(),
                    bytes_done: last.bytes_done,
                    bytes_total: last.bytes_total,
                    items_done: last.items_done,
                    items_total: last.items_total,
                    throughput_bps: e.throughput_bps,
                    eta_s,
                    current_item: last.current_item.clone(),
                })
            })
            .collect();
        out.sort_by(|a, b| (&a.restore_id, &a.item_id).cmp(&(&b.restore_id, &b.item_id)));
        out
    }

    /// Items in flight.
    #[must_use]
    pub fn active(&self) -> usize {
        lock(&self.items).len()
    }
}

/// Where one item publishes its progress.
pub struct RestoreSink {
    item: RestoreItemId,
    clock: Arc<dyn Clock>,
    items: Items,
}

impl RestoreSink {
    pub fn publish(&self, sample: RestoreSample) {
        let now = self.clock.now();
        let mut items = lock(&self.items);
        let Some(entry) = items.get_mut(&self.item) else {
            return;
        };
        if let (Some(last), Some(at)) = (&entry.last, entry.sampled_at)
            && last.phase == sample.phase
        {
            let ms = u64::try_from((now - at).as_millis()).unwrap_or(0);
            if ms > 0 && sample.bytes_done >= last.bytes_done {
                let instant = (sample.bytes_done - last.bytes_done).saturating_mul(1000) / ms;
                entry.throughput_bps = if entry.throughput_bps == 0 {
                    instant
                } else {
                    (entry.throughput_bps.saturating_mul(7) + instant.saturating_mul(3)) / 10
                };
            }
        } else {
            entry.throughput_bps = 0;
        }
        entry.last = Some(sample);
        entry.sampled_at = Some(now);
    }
}

impl Drop for RestoreSink {
    fn drop(&mut self) {
        lock(&self.items).remove(&self.item);
    }
}

#[cfg(test)]
mod tests {
    use arka_time::SignedDuration;

    use super::*;
    use crate::dto::RestorePhaseDto;
    use crate::testing::FixedClock;

    #[test]
    fn samples_throughput_and_eta_and_forgets_finished_items() {
        let clock = Arc::new(FixedClock::default());
        let progress = RestoreProgress::new(clock.clone());
        let (restore, item, plan) = (RestoreId::new(), RestoreItemId::new(), PlanId::new());
        let sink = progress.open(restore, item, Some(ServerId::new()), Some(plan));
        assert!(progress.snapshot().is_empty(), "no sample yet");
        sink.publish(RestoreSample {
            bytes_total: Some(10_000),
            ..RestoreSample::phase_start(RestorePhase::Restoring)
        });
        clock.advance(SignedDuration::from_secs(1));
        sink.publish(RestoreSample {
            bytes_done: 1_000,
            bytes_total: Some(10_000),
            items_done: 3,
            current_item: Some("orders".into()),
            ..RestoreSample::phase_start(RestorePhase::Restoring)
        });
        let snap = progress.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].phase, RestorePhaseDto::Restoring);
        assert_eq!(snap[0].throughput_bps, 1_000);
        assert_eq!(snap[0].eta_s, Some(9));
        assert_eq!(snap[0].plan_id, Some(plan.to_string()));
        assert_eq!(snap[0].current_item.as_deref(), Some("orders"));
        // A new phase resets the throughput.
        sink.publish(RestoreSample::phase_start(RestorePhase::Validating));
        assert_eq!(progress.snapshot()[0].throughput_bps, 0);
        drop(sink);
        assert_eq!(progress.active(), 0);
    }
}
