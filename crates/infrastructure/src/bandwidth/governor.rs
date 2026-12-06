//! [`TokenBucketGovernor`]: one token bucket per (scope, direction), with the rates of the
//! policies at the current local time. The windows are checked again whenever the wall-clock
//! minute changes (so a change of the system time, or of the time zone, also applies), and a
//! changed policy applies to the operations in flight: a [`Throttle`] looks its buckets up on
//! every chunk.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_application::ports::{
    BandwidthDirection, BandwidthGovernor, BandwidthScope, Clock, Throttle,
};
use arka_domain::inventory::ServerBandwidth;
use arka_domain::shared::{BandwidthLimits, BandwidthPolicy, DestinationId, ServerId};
use arka_time::CivilDateTime;
use arka_time::{TimeZone, Timestamp};
use async_trait::async_trait;

use super::bucket::TokenBucket;
use super::clock::MonotonicClock;

/// Converts an instant to the local time the windows are written in.
pub type LocalTime = Arc<dyn Fn(Timestamp) -> CivilDateTime + Send + Sync>;

/// The local time of this computer (its time zone, daylight saving included).
#[must_use]
pub fn system_local_time() -> LocalTime {
    Arc::new(|at: Timestamp| at.to_zoned_datetime(TimeZone::system()).datetime())
}

/// The longest single sleep of a throttled chunk: a changed limit is noticed this fast.
const MAX_SLEEP: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    General,
    Destination(DestinationId),
    Server(ServerId),
}

#[derive(Default)]
struct State {
    general: Option<BandwidthPolicy>,
    destinations: HashMap<DestinationId, BandwidthPolicy>,
    servers: HashMap<ServerId, ServerBandwidth>,
    buckets: HashMap<(Key, BandwidthDirection), Arc<TokenBucket>>,
    /// The wall-clock minute the rates were computed for (`None`: compute them again).
    refreshed: Option<i64>,
}

impl State {
    fn policy(&self, key: Key) -> Option<&BandwidthPolicy> {
        match key {
            Key::General => self.general.as_ref(),
            Key::Destination(id) => self.destinations.get(&id),
            Key::Server(id) => self.servers.get(&id).map(ServerBandwidth::policy),
        }
    }

    /// The buckets a scope uses: a database transfer only when its server asked for it, and
    /// then the general limit too.
    fn keys(&self, scope: BandwidthScope) -> Vec<Key> {
        let keys = match scope {
            BandwidthScope::General => vec![Key::General],
            BandwidthScope::Destination(id) => vec![Key::Destination(id)],
            BandwidthScope::Server(id) => vec![Key::Server(id)],
            BandwidthScope::ServerDatabase(id) => {
                if self
                    .servers
                    .get(&id)
                    .is_some_and(ServerBandwidth::applies_to_databases)
                {
                    vec![Key::General, Key::Server(id)]
                } else {
                    vec![]
                }
            }
        };
        keys.into_iter()
            .filter(|k| self.policy(*k).is_some())
            .collect()
    }
}

struct Inner {
    clock: Arc<dyn Clock>,
    mono: Arc<dyn MonotonicClock>,
    local: LocalTime,
    state: Mutex<State>,
}

fn rate(limits: BandwidthLimits, direction: BandwidthDirection) -> Option<u64> {
    match direction {
        BandwidthDirection::Upload => limits.upload,
        BandwidthDirection::Download => limits.download,
    }
    .map(|r| r.bytes_per_sec())
}

impl Inner {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Recomputes the rates of every bucket when the minute changed (or a policy did).
    fn refresh(&self, state: &mut State) {
        let now = self.clock.now();
        let minute = now.as_second().div_euclid(60);
        if state.refreshed == Some(minute) {
            return;
        }
        let local = (self.local)(now);
        let mono = self.mono.now();
        let keys: Vec<Key> = std::iter::once(Key::General)
            .chain(state.destinations.keys().map(|id| Key::Destination(*id)))
            .chain(state.servers.keys().map(|id| Key::Server(*id)))
            .collect();
        for key in keys {
            let limits = state
                .policy(key)
                .map(|p| p.limits_at(local))
                .unwrap_or_default();
            for direction in [BandwidthDirection::Upload, BandwidthDirection::Download] {
                let r = rate(limits, direction);
                match state.buckets.get(&(key, direction)) {
                    Some(bucket) => bucket.set_rate(r, mono),
                    None => {
                        state
                            .buckets
                            .insert((key, direction), Arc::new(TokenBucket::new(r, mono)));
                    }
                }
            }
        }
        // The buckets of a policy that is gone stop limiting (an operation in the middle of
        // a wait still holds them) and are dropped.
        let live: Vec<Key> = state
            .buckets
            .keys()
            .map(|(k, _)| *k)
            .filter(|k| *k == Key::General || state.policy(*k).is_some())
            .collect();
        state.buckets.retain(|(k, _), bucket| {
            let keep = live.contains(k);
            if !keep {
                bucket.set_rate(None, mono);
            }
            keep
        });
        state.refreshed = Some(minute);
    }

    /// The buckets of these scopes in force now.
    fn buckets(
        &self,
        scopes: &[BandwidthScope],
        direction: BandwidthDirection,
    ) -> Vec<Arc<TokenBucket>> {
        let mut state = self.lock();
        self.refresh(&mut state);
        let mut keys: Vec<Key> = scopes.iter().flat_map(|s| state.keys(*s)).collect();
        keys.sort_by_key(|k| format!("{k:?}"));
        keys.dedup();
        keys.into_iter()
            .filter_map(|k| state.buckets.get(&(k, direction)).cloned())
            .filter(|b| b.rate().is_some())
            .collect()
    }

    fn changed(&self, update: impl FnOnce(&mut State)) {
        let mut state = self.lock();
        update(&mut state);
        state.refreshed = None;
        self.refresh(&mut state);
    }
}

/// See the module docs.
#[derive(Clone)]
pub struct TokenBucketGovernor {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for TokenBucketGovernor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenBucketGovernor")
            .finish_non_exhaustive()
    }
}

impl TokenBucketGovernor {
    /// Without any limit yet (the composition root sets the stored ones).
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>, mono: Arc<dyn MonotonicClock>, local: LocalTime) -> Self {
        Self {
            inner: Arc::new(Inner {
                clock,
                mono,
                local,
                state: Mutex::default(),
            }),
        }
    }
}

struct ScopedThrottle {
    inner: Arc<Inner>,
    scopes: Vec<BandwidthScope>,
    direction: BandwidthDirection,
}

#[async_trait]
impl Throttle for ScopedThrottle {
    async fn acquire(&self, bytes: u64) -> bool {
        let buckets = self.inner.buckets(&self.scopes, self.direction);
        if buckets.is_empty() {
            return false;
        }
        let now = self.inner.mono.now();
        let mut wait = buckets
            .iter()
            .map(|b| b.reserve(bytes, now))
            .max()
            .unwrap_or_default();
        if wait.is_zero() {
            return false;
        }
        while !wait.is_zero() {
            self.inner.mono.sleep(wait.min(MAX_SLEEP)).await;
            // The windows may have moved and the limits changed meanwhile.
            drop(self.inner.buckets(&self.scopes, self.direction));
            let now = self.inner.mono.now();
            wait = buckets
                .iter()
                .map(|b| b.wait(now))
                .max()
                .unwrap_or_default();
        }
        true
    }

    fn limit_bps(&self) -> Option<u64> {
        self.inner
            .buckets(&self.scopes, self.direction)
            .iter()
            .filter_map(|b| b.rate())
            .min()
    }
}

impl BandwidthGovernor for TokenBucketGovernor {
    fn throttle(
        &self,
        scopes: &[BandwidthScope],
        direction: BandwidthDirection,
    ) -> Option<Arc<dyn Throttle>> {
        if scopes.is_empty() {
            return None;
        }
        Some(Arc::new(ScopedThrottle {
            inner: self.inner.clone(),
            scopes: scopes.to_vec(),
            direction,
        }))
    }

    fn set_general(&self, policy: Option<BandwidthPolicy>) {
        self.inner.changed(|s| {
            s.general = policy.filter(|p| !p.is_unlimited());
        });
    }

    fn set_destination(&self, destination: DestinationId, policy: Option<BandwidthPolicy>) {
        self.inner
            .changed(|s| match policy.filter(|p| !p.is_unlimited()) {
                Some(p) => {
                    s.destinations.insert(destination, p);
                }
                None => {
                    s.destinations.remove(&destination);
                }
            });
    }

    fn set_server(&self, server: ServerId, bandwidth: Option<ServerBandwidth>) {
        self.inner
            .changed(|s| match bandwidth.filter(|b| !b.policy().is_unlimited()) {
                Some(b) => {
                    s.servers.insert(server, b);
                }
                None => {
                    s.servers.remove(&server);
                }
            });
    }

    fn limit_now(&self, scopes: &[BandwidthScope], direction: BandwidthDirection) -> Option<u64> {
        self.inner
            .buckets(scopes, direction)
            .iter()
            .filter_map(|b| b.rate())
            .min()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

    use arka_domain::shared::{BandwidthWindow, DaySet, RateLimit};
    use arka_time::civil::Time;
    use arka_time::{Offset, TimeZone};
    use futures::executor::block_on;
    use futures::future::BoxFuture;

    use super::*;

    const MB: u64 = 1_000_000;

    /// Simulated time: sleeping advances both clocks at once.
    #[derive(Default)]
    struct SimTime {
        nanos: AtomicU64,
        /// Seconds since the epoch of the wall clock at mono 0.
        epoch: AtomicI64,
    }

    impl SimTime {
        fn starting_at(at: Timestamp) -> Arc<Self> {
            let t = Self::default();
            t.epoch.store(at.as_second(), Ordering::SeqCst);
            Arc::new(t)
        }

        fn advance(&self, d: Duration) {
            self.nanos
                .fetch_add(u64::try_from(d.as_nanos()).unwrap(), Ordering::SeqCst);
        }

        fn elapsed(&self) -> Duration {
            Duration::from_nanos(self.nanos.load(Ordering::SeqCst))
        }
    }

    impl MonotonicClock for SimTime {
        fn now(&self) -> Duration {
            self.elapsed()
        }

        fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
            self.advance(duration);
            Box::pin(async {})
        }
    }

    impl Clock for SimTime {
        fn now(&self) -> Timestamp {
            let base = arka_time::from_unix_seconds(self.epoch.load(Ordering::SeqCst)).unwrap();
            base + arka_time::signed_from_std(self.elapsed())
        }
    }

    fn governor_at(at: Timestamp, local: LocalTime) -> (TokenBucketGovernor, Arc<SimTime>) {
        let time = SimTime::starting_at(at);
        (
            TokenBucketGovernor::new(time.clone(), time.clone(), local),
            time,
        )
    }

    fn utc_local() -> LocalTime {
        Arc::new(|at: Timestamp| at.to_zoned_datetime(TimeZone::UTC).datetime())
    }

    fn limit(bps: u64) -> RateLimit {
        RateLimit::new(bps).unwrap()
    }

    fn flat(upload: Option<u64>, download: Option<u64>) -> BandwidthPolicy {
        BandwidthPolicy::new(upload.map(limit), download.map(limit), vec![]).unwrap()
    }

    fn t(h: u32, m: u32) -> Time {
        Time::new(i8::try_from(h).unwrap(), i8::try_from(m).unwrap(), 0, 0).unwrap()
    }

    /// Monday 2026-11-30 at `h:m` UTC.
    fn monday(h: u32, m: u32) -> Timestamp {
        arka_time::utc_at(2026, 11, 30, h, m, 0).unwrap()
    }

    /// Sends `total` bytes in chunks of 64 KiB; the simulated seconds it took.
    fn send(throttle: &Arc<dyn Throttle>, time: &SimTime, total: u64) -> f64 {
        let start = time.elapsed();
        let chunk = 64 * 1024;
        let mut sent = 0;
        while sent < total {
            block_on(throttle.acquire(chunk));
            sent += chunk;
        }
        (time.elapsed() - start).as_secs_f64()
    }

    #[test]
    fn no_policy_never_waits() {
        let (g, time) = governor_at(monday(10, 0), utc_local());
        let th = g
            .throttle(&[BandwidthScope::General], BandwidthDirection::Upload)
            .unwrap();
        assert!(!block_on(th.acquire(100 * MB)));
        assert_eq!(th.limit_bps(), None);
        assert_eq!(time.elapsed(), Duration::ZERO);
        assert!(g.throttle(&[], BandwidthDirection::Upload).is_none());
    }

    #[test]
    fn a_burst_then_the_sustained_rate() {
        let (g, time) = governor_at(monday(10, 0), utc_local());
        g.set_general(Some(flat(Some(MB), None)));
        let th = g
            .throttle(&[BandwidthScope::General], BandwidthDirection::Upload)
            .unwrap();
        // The first second of tokens goes at once.
        assert!(!block_on(th.acquire(MB)));
        assert_eq!(time.elapsed(), Duration::ZERO);
        // Then 10 MB take 10 s.
        let secs = send(&th, &time, 10 * MB);
        assert!((secs - 10.0).abs() < 0.2, "{secs}");
        assert_eq!(th.limit_bps(), Some(MB));
        // Downloads are not limited by an upload limit.
        let down = g
            .throttle(&[BandwidthScope::General], BandwidthDirection::Download)
            .unwrap();
        assert!(!block_on(down.acquire(10 * MB)));
    }

    #[test]
    fn the_strictest_limit_wins() {
        let (g, time) = governor_at(monday(10, 0), utc_local());
        let dest = DestinationId::new();
        let server = ServerId::new();
        g.set_general(Some(flat(Some(4 * MB), Some(4 * MB))));
        g.set_destination(dest, Some(flat(Some(MB), None)));
        g.set_server(
            server,
            Some(ServerBandwidth::new(flat(None, Some(2 * MB)), false)),
        );
        let up = g
            .throttle(
                &[BandwidthScope::General, BandwidthScope::Destination(dest)],
                BandwidthDirection::Upload,
            )
            .unwrap();
        assert_eq!(up.limit_bps(), Some(MB));
        block_on(up.acquire(4 * MB)); // empty both buckets
        let secs = send(&up, &time, 5 * MB);
        assert!(
            (secs - 5.0).abs() < 0.2,
            "the destination limit rules: {secs}"
        );
        let down = g
            .throttle(
                &[BandwidthScope::General, BandwidthScope::Server(server)],
                BandwidthDirection::Download,
            )
            .unwrap();
        assert_eq!(down.limit_bps(), Some(2 * MB));
        // A database dump of that server is not limited (it did not ask for it).
        let dump = g
            .throttle(
                &[BandwidthScope::ServerDatabase(server)],
                BandwidthDirection::Download,
            )
            .unwrap();
        assert_eq!(dump.limit_bps(), None);
        g.set_server(
            server,
            Some(ServerBandwidth::new(flat(None, Some(2 * MB)), true)),
        );
        assert_eq!(dump.limit_bps(), Some(2 * MB));
    }

    #[test]
    fn the_limit_of_a_server_does_not_slow_another() {
        let (g, time) = governor_at(monday(10, 0), utc_local());
        let (a, b) = (ServerId::new(), ServerId::new());
        g.set_server(a, Some(ServerBandwidth::new(flat(None, Some(MB)), false)));
        let other = g
            .throttle(
                &[BandwidthScope::General, BandwidthScope::Server(b)],
                BandwidthDirection::Download,
            )
            .unwrap();
        assert!(!block_on(other.acquire(100 * MB)));
        assert_eq!(time.elapsed(), Duration::ZERO);
        assert_eq!(other.limit_bps(), None);
    }

    #[test]
    fn a_shared_scope_shares_its_bucket() {
        let (g, time) = governor_at(monday(10, 0), utc_local());
        g.set_general(Some(flat(Some(MB), None)));
        let a = g
            .throttle(&[BandwidthScope::General], BandwidthDirection::Upload)
            .unwrap();
        let b = g
            .throttle(&[BandwidthScope::General], BandwidthDirection::Upload)
            .unwrap();
        block_on(a.acquire(MB));
        // Two transfers sending 2 MB each share 1 MB/s: 4 s.
        let start = time.elapsed();
        for _ in 0..32 {
            block_on(a.acquire(64 * 1024));
            block_on(b.acquire(64 * 1024));
        }
        let secs = (time.elapsed() - start).as_secs_f64();
        assert!((secs - 4.19).abs() < 0.2, "{secs}");
    }

    #[test]
    fn a_changed_limit_applies_to_a_transfer_in_flight() {
        let (g, time) = governor_at(monday(10, 0), utc_local());
        let dest = DestinationId::new();
        let th = g
            .throttle(
                &[BandwidthScope::Destination(dest)],
                BandwidthDirection::Upload,
            )
            .unwrap();
        // No limit when it started.
        assert!(!block_on(th.acquire(50 * MB)));
        g.set_destination(dest, Some(flat(Some(MB), None)));
        block_on(th.acquire(MB));
        let secs = send(&th, &time, 3 * MB);
        assert!((secs - 3.0).abs() < 0.2, "{secs}");
        // Raised to 3 MB/s: 3 MB now take 1 s.
        g.set_destination(dest, Some(flat(Some(3 * MB), None)));
        block_on(th.acquire(3 * MB));
        let secs = send(&th, &time, 3 * MB);
        assert!((secs - 1.0).abs() < 0.2, "{secs}");
        // Removed: nothing waits.
        g.set_destination(dest, None);
        let start = time.elapsed();
        block_on(th.acquire(100 * MB));
        assert_eq!(time.elapsed(), start);
        assert_eq!(th.limit_bps(), None);
    }

    fn office_hours(rate: u64) -> BandwidthPolicy {
        let window = BandwidthWindow::new(
            DaySet::EVERY_DAY,
            t(8, 0),
            t(20, 0),
            Some(limit(rate)),
            None,
        )
        .unwrap();
        BandwidthPolicy::new(None, None, vec![window]).unwrap()
    }

    #[test]
    fn the_window_starts_and_ends_on_the_minute() {
        let (g, time) = governor_at(monday(7, 59), utc_local());
        g.set_general(Some(office_hours(MB)));
        let th = g
            .throttle(&[BandwidthScope::General], BandwidthDirection::Upload)
            .unwrap();
        assert_eq!(th.limit_bps(), None, "07:59");
        time.advance(Duration::from_secs(59));
        assert_eq!(th.limit_bps(), None, "07:59:59");
        time.advance(Duration::from_secs(1));
        assert_eq!(th.limit_bps(), Some(MB), "08:00");
        time.advance(Duration::from_secs(12 * 3600 - 1));
        assert_eq!(th.limit_bps(), Some(MB), "19:59:59");
        time.advance(Duration::from_secs(1));
        assert_eq!(th.limit_bps(), None, "20:00");
    }

    #[test]
    fn a_window_across_midnight() {
        let night = BandwidthWindow::new(
            DaySet::EVERY_DAY,
            t(22, 0),
            t(6, 0),
            None,
            Some(limit(2 * MB)),
        )
        .unwrap();
        let policy = BandwidthPolicy::new(None, Some(limit(10 * MB)), vec![night]).unwrap();
        let (g, time) = governor_at(monday(21, 59), utc_local());
        g.set_general(Some(policy));
        let th = g
            .throttle(&[BandwidthScope::General], BandwidthDirection::Download)
            .unwrap();
        assert_eq!(th.limit_bps(), Some(10 * MB));
        time.advance(Duration::from_secs(60));
        assert_eq!(th.limit_bps(), Some(2 * MB), "22:00");
        time.advance(Duration::from_secs(2 * 3600));
        assert_eq!(th.limit_bps(), Some(2 * MB), "00:00");
        time.advance(Duration::from_secs(6 * 3600 - 60));
        assert_eq!(th.limit_bps(), Some(2 * MB), "05:59");
        time.advance(Duration::from_secs(60));
        assert_eq!(th.limit_bps(), Some(10 * MB), "06:00");
    }

    /// Europe/Madrid on 2026-03-29: UTC+1 until 01:00 UTC, UTC+2 after (02:00 → 03:00).
    fn madrid() -> LocalTime {
        let switch = arka_time::utc_at(2026, 3, 29, 1, 0, 0).unwrap();
        Arc::new(move |at: Timestamp| {
            let offset = if at < switch { 3600 } else { 7200 };
            at.to_zoned_datetime(TimeZone::fixed(Offset::from_seconds(offset).unwrap()))
                .datetime()
        })
    }

    #[test]
    fn daylight_saving_moves_the_local_clock() {
        // A window 02:30–03:30 local: on the day the clock jumps from 02:00 to 03:00, only
        // 03:00–03:30 exists.
        let window =
            BandwidthWindow::new(DaySet::EVERY_DAY, t(2, 30), t(3, 30), Some(limit(MB)), None)
                .unwrap();
        let policy = BandwidthPolicy::new(None, None, vec![window]).unwrap();
        // 00:59 UTC = 01:59 local (UTC+1).
        let (g, time) = governor_at(arka_time::utc_at(2026, 3, 29, 0, 59, 0).unwrap(), madrid());
        g.set_general(Some(policy));
        let th = g
            .throttle(&[BandwidthScope::General], BandwidthDirection::Upload)
            .unwrap();
        assert_eq!(th.limit_bps(), None, "01:59 local");
        // One minute later it is 03:00 local: inside the window already.
        time.advance(Duration::from_secs(60));
        assert_eq!(th.limit_bps(), Some(MB), "03:00 local (summer time)");
        // 30 real minutes later the window ends: it lasted 30 minutes, not an hour.
        time.advance(Duration::from_secs(29 * 60));
        assert_eq!(th.limit_bps(), Some(MB), "03:29 local");
        time.advance(Duration::from_secs(60));
        assert_eq!(th.limit_bps(), None, "03:30 local");
    }

    #[test]
    fn office_hours_follow_the_local_clock_after_the_change() {
        // 08:00 local is 07:00 UTC in winter and 06:00 UTC in summer.
        let (g, _) = governor_at(arka_time::utc_at(2026, 3, 30, 6, 0, 0).unwrap(), madrid());
        g.set_general(Some(office_hours(MB)));
        assert_eq!(
            g.limit_now(&[BandwidthScope::General], BandwidthDirection::Upload),
            Some(MB)
        );
    }
}
