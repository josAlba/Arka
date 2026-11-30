//! [`ReaderGates`]: the reads of each deduplicated repository in this process, so the
//! compaction never deletes or rewrites a pack a read is using (SDD §10.16).
//!
//! An open version fixes the location of every chunk it needs (pack and offset) when it is
//! opened, and reads them later — during a restore, an export, the data explorer or a
//! restore drill. A compaction that rewrote those packs in between would leave it reading
//! packs that no longer exist. So:
//!
//! - A read registers itself ([`ReaderGates::read`]) **before** it opens the repository and
//!   holds a [`ReadLease`] until the version and every file reader it handed out are
//!   dropped. If a compaction of that destination is running, it asks it to stop (the same
//!   token a write uses) and waits until it has stopped.
//! - A compaction starts ([`ReaderGates::compact`]) only with no reads: otherwise it ends as
//!   interrupted and the next pass goes on later. While it runs, new reads wait.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_domain::shared::DestinationId;
use tokio::sync::Notify;

#[derive(Debug, Default, Clone, Copy)]
struct Gate {
    readers: usize,
    compacting: bool,
}

/// See the module docs.
#[derive(Debug, Default)]
pub(crate) struct ReaderGates {
    gates: Mutex<HashMap<DestinationId, Gate>>,
    changed: Notify,
}

impl ReaderGates {
    fn gates(&self) -> std::sync::MutexGuard<'_, HashMap<DestinationId, Gate>> {
        self.gates.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers a read of `destination` once no compaction of it is running.
    /// `stop_compaction` asks a running one to stop; it is called while waiting.
    pub(crate) async fn read(
        self: &Arc<Self>,
        destination: DestinationId,
        stop_compaction: impl Fn(),
    ) -> ReadLease {
        loop {
            let notified = self.changed.notified();
            {
                let mut gates = self.gates();
                let gate = gates.entry(destination).or_default();
                if !gate.compacting {
                    gate.readers += 1;
                    return ReadLease {
                        gates: self.clone(),
                        destination,
                    };
                }
            }
            stop_compaction();
            // The notification, or a second at most (it is never missed for long).
            let _ = tokio::time::timeout(Duration::from_secs(1), notified).await;
        }
    }

    /// Marks a compaction of `destination` as running; `None` while something reads it.
    pub(crate) fn compact(self: &Arc<Self>, destination: DestinationId) -> Option<CompactLease> {
        let mut gates = self.gates();
        let gate = gates.entry(destination).or_default();
        if gate.readers > 0 || gate.compacting {
            return None;
        }
        gate.compacting = true;
        Some(CompactLease {
            gates: self.clone(),
            destination,
        })
    }

    /// The reads of `destination` going on (tests and logs).
    pub(crate) fn readers(&self, destination: DestinationId) -> usize {
        self.gates().get(&destination).map_or(0, |g| g.readers)
    }

    fn update(&self, destination: DestinationId, change: impl FnOnce(&mut Gate)) {
        {
            let mut gates = self.gates();
            if let Some(gate) = gates.get_mut(&destination) {
                change(gate);
                if gate.readers == 0 && !gate.compacting {
                    gates.remove(&destination);
                }
            }
        }
        self.changed.notify_waiters();
    }
}

/// A read of a repository, until dropped (RAII).
#[derive(Debug)]
#[must_use = "the compaction may rewrite the packs as soon as the lease is dropped"]
pub(crate) struct ReadLease {
    gates: Arc<ReaderGates>,
    destination: DestinationId,
}

impl Drop for ReadLease {
    fn drop(&mut self) {
        self.gates.update(self.destination, |g| {
            g.readers = g.readers.saturating_sub(1);
        });
    }
}

/// A compaction of a repository, until dropped (RAII).
#[derive(Debug)]
#[must_use = "reads may start as soon as the lease is dropped"]
pub(crate) struct CompactLease {
    gates: Arc<ReaderGates>,
    destination: DestinationId,
}

impl Drop for CompactLease {
    fn drop(&mut self) {
        self.gates
            .update(self.destination, |g| g.compacting = false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn id() -> DestinationId {
        DestinationId::from_uuid(uuid::Uuid::now_v7())
    }

    #[tokio::test]
    async fn a_compaction_waits_for_no_reads() {
        let gates = Arc::new(ReaderGates::default());
        let d = id();
        let read = gates.read(d, || {}).await;
        assert_eq!(gates.readers(d), 1);
        assert!(gates.compact(d).is_none(), "never with a read going on");
        drop(read);
        assert_eq!(gates.readers(d), 0);
        let compaction = gates.compact(d).expect("no reads");
        assert!(gates.compact(d).is_none(), "one at a time");
        drop(compaction);
        assert!(gates.compact(d).is_some());
        // Another destination is independent.
        let _other = gates.read(id(), || {}).await;
        assert!(gates.compact(d).is_some());
    }

    #[tokio::test]
    async fn a_read_stops_a_running_compaction_and_waits_for_it() {
        let gates = Arc::new(ReaderGates::default());
        let d = id();
        let compaction = gates.compact(d).unwrap();
        let asked = Arc::new(AtomicUsize::new(0));
        let reader = {
            let (gates, asked) = (gates.clone(), asked.clone());
            tokio::spawn(async move {
                gates
                    .read(d, move || {
                        asked.fetch_add(1, Ordering::SeqCst);
                    })
                    .await
            })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!reader.is_finished(), "it waits while the compaction runs");
        assert!(asked.load(Ordering::SeqCst) >= 1, "and asks it to stop");
        drop(compaction);
        let lease = tokio::time::timeout(Duration::from_secs(2), reader)
            .await
            .expect("the read starts once the compaction stopped")
            .unwrap();
        assert_eq!(gates.readers(d), 1);
        drop(lease);
        assert_eq!(gates.readers(d), 0);
    }
}
