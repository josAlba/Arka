//! Payloads of the backend → UI events (SDD §15) besides `run://state` and `run://progress`.

use arka_domain::DomainEvent;
use arka_domain::shared::ServerId;
use chrono::{DateTime, Utc};

use super::{Health, timestamp};

/// `server://health`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ServerHealthEvent {
    pub server_id: String,
    pub health: Health,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub latency_ms: Option<u32>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub offline_since: Option<String>,
}

impl ServerHealthEvent {
    #[must_use]
    pub fn new(
        server: ServerId,
        health: Health,
        latency_ms: Option<u32>,
        offline_since: Option<DateTime<Utc>>,
    ) -> Self {
        Self {
            server_id: server.to_string(),
            health,
            latency_ms,
            offline_since: offline_since.map(timestamp),
        }
    }

    /// From `ServerHealthChanged` (latency comes from the probe report, if known).
    #[must_use]
    pub fn from_event(event: &DomainEvent, latency_ms: Option<u32>) -> Option<Self> {
        match event {
            DomainEvent::ServerHealthChanged {
                server_id,
                current,
                occurred_at,
                ..
            } => {
                let health: Health = (*current).into();
                let offline_since = (health == Health::Offline).then_some(*occurred_at);
                Some(Self::new(*server_id, health, latency_ms, offline_since))
            }
            _ => None,
        }
    }
}

/// `repository://status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RepositoryStatusEvent {
    pub mounted: bool,
    pub free_bytes: u64,
    pub used_by_arka_bytes: u64,
}

/// `readmodel://invalidated`: react-query keys to refetch
/// (see [`crate::projections::invalidated_keys`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ReadModelInvalidatedEvent {
    pub keys: Vec<Vec<String>>,
}
