//! Keeps the bandwidth governor in step with the stored limits (SDD §10.17): the commands set
//! it at once, and this listener catches every other change of a limit (an imported
//! configuration, a removed server or destination).

use std::sync::Arc;

use arka_application::ports::BandwidthGovernor;
use arka_domain::DomainEvent;
use arka_domain::storage::StorageEvent;
use arka_infrastructure::events::EventEnvelope;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Applies one event to the governor (`true` if it was about a limit).
pub fn apply(governor: &dyn BandwidthGovernor, event: &DomainEvent) -> bool {
    match event {
        DomainEvent::ServerBandwidthChanged { server_id, to, .. } => {
            governor.set_server(*server_id, to.clone());
        }
        DomainEvent::ServerRemoved { server_id, .. } => governor.set_server(*server_id, None),
        DomainEvent::Storage(StorageEvent::DestinationBandwidthChanged {
            destination_id,
            to,
            ..
        }) => governor.set_destination(*destination_id, to.clone()),
        DomainEvent::Storage(StorageEvent::DestinationRemoved { destination_id, .. }) => {
            governor.set_destination(*destination_id, None);
        }
        _ => return false,
    }
    true
}

/// Starts the listener.
pub fn start(
    governor: Arc<dyn BandwidthGovernor>,
    mut events: broadcast::Receiver<EventEnvelope>,
    cancel: &CancellationToken,
) -> JoinHandle<()> {
    let stop = cancel.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                received = events.recv() => match received {
                    Ok(envelope) => {
                        apply(&*governor, envelope.event.as_ref());
                    }
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(missed = n, "bandwidth listener lagged; limits apply after a restart");
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            }
        }
    })
}
