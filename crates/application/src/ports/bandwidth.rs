//! Bandwidth limits (SDD §10.17, ADR-013 §10): the port the transfer adapters ask for a
//! [`Throttle`] with the scopes of each operation, and the trace a [`super::TransferContext`]
//! keeps of what a throttle did (the speed samples and the progress need it).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use arka_domain::inventory::ServerBandwidth;
use arka_domain::shared::{BandwidthPolicy, DestinationId, ServerId};
use async_trait::async_trait;

/// Who a limit belongs to. Every scope of an operation applies at once (the strictest wins).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BandwidthScope {
    /// The general limit (Ajustes → *Red*): every network transfer of Arka.
    General,
    /// The reads and writes of a destination.
    Destination(DestinationId),
    /// The file transfers of a server (extraction, restores, the file explorer).
    Server(ServerId),
    /// The database dumps and restores of a server: limited only when the server says
    /// "Aplicar también a las bases de datos" (a slower dump keeps its transaction open).
    ServerDatabase(ServerId),
}

/// The direction of a transfer, seen from this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BandwidthDirection {
    /// To a destination or to a server.
    Upload,
    /// From a destination or from a server.
    Download,
}

/// The token buckets of one operation (SDD §10.17).
#[async_trait]
pub trait Throttle: Send + Sync {
    /// Waits until every bucket of the operation has the tokens for `bytes` (they may go
    /// into debt: the next call waits it out). `true` if it had to wait.
    async fn acquire(&self, bytes: u64) -> bool;
    /// The limit in force now (the strictest of its buckets; `None` = none).
    fn limit_bps(&self) -> Option<u64>;
}

/// Gives each operation a [`Throttle`] with the buckets of its scopes, and keeps the policies
/// (set at start and whenever they change). Changes apply to the operations in flight.
pub trait BandwidthGovernor: Send + Sync {
    /// The throttle of an operation with these scopes (`None` when no scope can ever limit
    /// it, e.g. an empty list).
    fn throttle(
        &self,
        scopes: &[BandwidthScope],
        direction: BandwidthDirection,
    ) -> Option<Arc<dyn Throttle>>;
    /// The general limit (`None` = no limit).
    fn set_general(&self, policy: Option<BandwidthPolicy>);
    /// The limit of a destination (`None` = no limit, or the destination is gone).
    fn set_destination(&self, destination: DestinationId, policy: Option<BandwidthPolicy>);
    /// The limit of a server (`None` = no limit, or the server is gone).
    fn set_server(&self, server: ServerId, bandwidth: Option<ServerBandwidth>);
    /// The limits in force now for these scopes (the strictest, in bytes per second).
    fn limit_now(&self, scopes: &[BandwidthScope], direction: BandwidthDirection) -> Option<u64>;
}

/// What the throttles of one operation did (shared by every clone of its
/// [`super::TransferContext`]).
#[derive(Debug, Default)]
pub struct BandwidthTrace {
    throttled: AtomicBool,
    /// 0 = no limit.
    limit_bps: AtomicU64,
}

impl BandwidthTrace {
    /// A limit made the operation wait at least once: its speed says nothing about the
    /// destination (SDD §6.11.1).
    #[must_use]
    pub fn was_throttled(&self) -> bool {
        self.throttled.load(Ordering::Relaxed)
    }

    /// The limit in force at the last chunk (`None` = none).
    #[must_use]
    pub fn limit_bps(&self) -> Option<u64> {
        match self.limit_bps.load(Ordering::Relaxed) {
            0 => None,
            bps => Some(bps),
        }
    }

    /// Records one chunk: the limit in force and whether it had to wait.
    pub fn record(&self, limit_bps: Option<u64>, waited: bool) {
        self.limit_bps
            .store(limit_bps.unwrap_or(0), Ordering::Relaxed);
        if waited {
            self.throttled.store(true, Ordering::Relaxed);
        }
    }
}

/// Two throttles one after the other (a context that already had one gets another).
pub(crate) struct ChainedThrottle {
    pub(crate) first: Arc<dyn Throttle>,
    pub(crate) second: Arc<dyn Throttle>,
}

#[async_trait]
impl Throttle for ChainedThrottle {
    async fn acquire(&self, bytes: u64) -> bool {
        let a = self.first.acquire(bytes).await;
        let b = self.second.acquire(bytes).await;
        a || b
    }

    fn limit_bps(&self) -> Option<u64> {
        match (self.first.limit_bps(), self.second.limit_bps()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

/// The ETA of what is left at the measured speed, or at the limit when it is lower (SDD
/// §10.17).
#[must_use]
pub fn eta_seconds(remaining: u64, measured_bps: u64, limit_bps: Option<u64>) -> Option<u64> {
    let bps = match limit_bps {
        Some(limit) if measured_bps == 0 || limit < measured_bps => limit,
        _ => measured_bps,
    };
    (bps > 0).then(|| remaining / bps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_eta_uses_the_lower_of_the_speed_and_the_limit() {
        assert_eq!(eta_seconds(100, 10, None), Some(10));
        assert_eq!(eta_seconds(100, 10, Some(5)), Some(20));
        assert_eq!(eta_seconds(100, 10, Some(50)), Some(10));
        assert_eq!(eta_seconds(100, 0, Some(4)), Some(25));
        assert_eq!(eta_seconds(100, 0, None), None);
    }

    #[test]
    fn the_trace_remembers_a_wait() {
        let trace = BandwidthTrace::default();
        assert!(!trace.was_throttled());
        trace.record(Some(1_000_000), false);
        assert_eq!(trace.limit_bps(), Some(1_000_000));
        assert!(!trace.was_throttled());
        trace.record(None, true);
        assert!(trace.was_throttled());
        assert_eq!(trace.limit_bps(), None);
        trace.record(None, false);
        assert!(trace.was_throttled(), "once throttled, always throttled");
    }
}
