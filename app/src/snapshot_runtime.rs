//! Keeps the snapshots of every destination fresh (SDD §16.2): the configuration (with the
//! passwords of the servers, encrypted, where the destination encrypts) and the catalog of
//! its versions. Refreshed once after start-up and then after the configuration changes or
//! a run succeeds, debounced so a burst of changes writes once.

use std::sync::Arc;
use std::time::Duration;

use arka_application::storage::snapshot::ConfigSnapshots;
use arka_domain::DomainEvent;
use arka_infrastructure::events::EventEnvelope;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// When the snapshots are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotTiming {
    /// The first refresh after start-up.
    pub first: Duration,
    /// Quiet time after the last change before writing.
    pub debounce: Duration,
}

impl Default for SnapshotTiming {
    fn default() -> Self {
        Self {
            first: Duration::from_secs(60),
            debounce: Duration::from_secs(20),
        }
    }
}

/// Changes that alter what the snapshots say.
fn relevant(event: &DomainEvent) -> bool {
    let name = event.name();
    if matches!(
        name,
        "DestinationSpeedMeasured"
            | "DestinationConnected"
            | "DestinationDisconnected"
            | "DestinationError"
            | "DestinationQuotaExceeded"
            | "DestinationQuotaRestored"
    ) || name.starts_with("DestinationTransfer")
    {
        return false;
    }
    name == "RunSucceeded"
        || name.starts_with("Server")
        || name.starts_with("Plan")
        || name.starts_with("Access")
        || name.starts_with("Destination")
        || name == "TargetsChanged"
        || name == "RetentionChanged"
        || name == "VersionDeleted"
        || name == "VersionCopyDeleted"
        || name == "VersionCopyStored"
}

/// Starts the refresher.
pub fn start(
    snapshots: Arc<ConfigSnapshots>,
    mut events: broadcast::Receiver<EventEnvelope>,
    timing: SnapshotTiming,
    cancel: &CancellationToken,
) -> JoinHandle<()> {
    let stop = cancel.clone();
    let SnapshotTiming { first, debounce } = timing;
    tokio::spawn(async move {
        let mut due = Some(tokio::time::Instant::now() + first);
        loop {
            let wait = due.map_or(Duration::from_secs(3600), |d| {
                d.saturating_duration_since(tokio::time::Instant::now())
            });
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                () = tokio::time::sleep(wait), if due.is_some() => {
                    due = None;
                    match snapshots.refresh_all().await {
                        Ok(n) => tracing::debug!(destinations = n, "snapshots refreshed"),
                        Err(e) => tracing::warn!(error = %e, "snapshots not refreshed"),
                    }
                }
                received = events.recv() => match received {
                    Ok(envelope) if relevant(envelope.event.as_ref()) => {
                        due = Some(tokio::time::Instant::now() + debounce);
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        due = Some(tokio::time::Instant::now() + debounce);
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            }
        }
    })
}
