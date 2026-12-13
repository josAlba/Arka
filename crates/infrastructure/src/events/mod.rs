//! Domain events in motion (SDD §9.4): the in-process [`EventBus`] and the [`OutboxRelay`]
//! that moves the outbox to it.
//!
//! ```text
//! command handler ──tx──▶ aggregate + outbox ──commit──▶ signal
//!                                                          │
//!   OutboxRelay (tokio task): ◀────────────────────────────┘ (or the fallback poll)
//!     1. ProjectionRunner::catch_up()   → rm_* tables (idempotent, projection_offsets)
//!     2. pending events, in id order    → EventBus::publish (tokio::broadcast)
//!     3. outbox.dispatched_at = now
//!                                         EventBus ──▶ UiBridge (app), other subscribers
//! ```
//!
//! Projections run **before** publishing, so a subscriber that reacts to an event (e.g. the
//! UI bridge emitting `readmodel://invalidated`) already finds the read models updated.
//! Delivery to the bus is at-least-once across crashes (an event published right before a
//! crash, and not yet marked, is published again on start-up) and exactly once otherwise.

use std::sync::Arc;
use std::time::Duration;

use arka_application::ports::RepoError;
use arka_domain::DomainEvent;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::persistence::{Database, ProjectionRunner, SqliteOutbox};

/// How soon the relay retries after a failed pass.
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(2);

/// An event as published on the bus: its outbox id (monotonic) and the event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventEnvelope {
    pub id: u64,
    pub event: Arc<DomainEvent>,
}

/// In-process publish/subscribe of domain events (`tokio::sync::broadcast`). Cheap to clone.
///
/// A subscriber that falls more than `capacity` events behind receives
/// `RecvError::Lagged` and should refetch what it shows (the read models are the source of
/// truth; the bus only says "something changed").
#[derive(Debug, Clone)]
pub struct EventBus {
    sender: broadcast::Sender<EventEnvelope>,
}

impl EventBus {
    /// Default capacity of the channel.
    pub const DEFAULT_CAPACITY: usize = 1024;

    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let (sender, _) = broadcast::channel(capacity.max(1));
        Self { sender }
    }

    /// A new subscriber: receives every event published from now on.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.sender.subscribe()
    }

    /// Publishes to every current subscriber. Returns how many received it.
    pub fn publish(&self, envelope: EventEnvelope) -> usize {
        self.sender.send(envelope).unwrap_or(0)
    }

    #[must_use]
    pub fn subscriber_count(&self) -> usize {
        self.sender.receiver_count()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(Self::DEFAULT_CAPACITY)
    }
}

/// Moves the outbox to the projections and the [`EventBus`] (see the module docs).
#[derive(Debug, Clone)]
pub struct OutboxRelay {
    db: Database,
    outbox: SqliteOutbox,
    bus: EventBus,
    projections: Option<ProjectionRunner>,
    poll_interval: Duration,
    batch: u32,
    /// One pass at a time: the shut-down pass and the background loop must not read the same
    /// pending events and publish them twice.
    pass: Arc<tokio::sync::Mutex<()>>,
}

impl OutboxRelay {
    /// Safety net when no commit signal arrives. The relay normally sleeps on
    /// [`crate::persistence::Database::outbox_signal`] and wakes only when there is work; this
    /// slow poll (once a minute) recovers an event if a signal were ever lost.
    pub const DEFAULT_POLL: Duration = Duration::from_secs(60);

    #[must_use]
    pub fn new(db: Database, bus: EventBus) -> Self {
        Self {
            outbox: SqliteOutbox::new(db.clone()),
            db,
            bus,
            projections: None,
            poll_interval: Self::DEFAULT_POLL,
            batch: 256,
            pass: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// Runs these projections before publishing.
    #[must_use]
    pub fn with_projections(mut self, runner: ProjectionRunner) -> Self {
        self.projections = Some(runner);
        self
    }

    #[must_use]
    pub const fn with_poll_interval(mut self, every: Duration) -> Self {
        self.poll_interval = every;
        self
    }

    /// One pass: catch the projections up, then publish and mark every pending event.
    /// Returns the number of events published. A projection error is logged and does not
    /// stop the publication (the projector retries on the next pass).
    pub async fn run_once(&self) -> Result<usize, RepoError> {
        let _pass = self.pass.lock().await;
        if let Some(runner) = &self.projections
            && let Err(e) = runner.catch_up().await
        {
            tracing::error!(error = %e, "projections are behind");
        }
        let mut published = 0;
        loop {
            let batch = self.outbox.pending(self.batch).await?;
            let Some(last) = batch.last_id else {
                return Ok(published);
            };
            for stored in batch.events {
                self.bus.publish(EventEnvelope {
                    id: stored.id,
                    event: Arc::new(stored.event),
                });
                published += 1;
            }
            self.outbox.mark_dispatched(last).await?;
        }
    }

    /// Spawns the relay loop: a first pass recovers whatever was pending at start-up, then
    /// it wakes up after every commit (`Database::outbox_signal`) or every poll interval,
    /// until `cancel` fires.
    pub fn spawn(self, cancel: CancellationToken) -> JoinHandle<()> {
        tokio::spawn(async move { self.run(cancel).await })
    }

    async fn run(self, cancel: CancellationToken) {
        let signal = self.db.outbox_signal();
        loop {
            // After a failure the events already stored would otherwise wait for the next
            // commit or the whole poll interval: retry soon.
            let wait = match self.run_once().await {
                Ok(n) => {
                    if n > 0 {
                        tracing::debug!(events = n, "outbox relayed");
                    }
                    self.poll_interval
                }
                Err(e) => {
                    tracing::warn!(error = %e, "outbox relay failed; retrying");
                    self.poll_interval.min(RETRY_AFTER_FAILURE)
                }
            };
            tokio::select! {
                () = cancel.cancelled() => break,
                () = signal.notified() => {}
                () = tokio::time::sleep(wait) => {}
            }
        }
        tracing::debug!("outbox relay stopped");
    }
}
