//! Speed and reliability of the destinations (SDD §6.11.1): pure services over the measured
//! transfers (`DestinationSpeedMeasured`) and the connection history of each destination.
//! Measured, never declared: the tier, the estimates and the recommendation come from what
//! the destination really did.

use arka_time::{SignedDuration, Timestamp};

use crate::shared::{ByteSize, DestinationId};

/// Transfers smaller than this do not count for the median (their fixed costs dominate).
pub const MIN_SAMPLE_BYTES: u64 = 50_000_000;
/// The rolling median uses the last transfers of each direction.
pub const SAMPLE_WINDOW: usize = 10;
/// Window of the availability.
pub const AVAILABILITY_DAYS: i64 = 30;
/// Below this availability a destination is a poor primary.
pub const MIN_PRIMARY_AVAILABILITY: f64 = 0.9;

/// Way of a measured transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpeedDirection {
    /// Into the destination (a delivery, the quick measure).
    Write,
    /// Out of it (a restore, a verification, the source of a transfer).
    Read,
}

impl SpeedDirection {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Write => "write",
            Self::Read => "read",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "write" => Some(Self::Write),
            "read" => Some(Self::Read),
            _ => None,
        }
    }
}

/// What measured it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpeedOrigin {
    /// `Storing` of a run.
    Storing,
    /// The copy synchronizer.
    Sync,
    /// A transfer between destinations.
    Transfer,
    /// `Fetching` of a restore.
    Restore,
    /// The quick measure of "Probar" (64 MB, or 16 MB on remote destinations).
    Probe,
}

impl SpeedOrigin {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Storing => "storing",
            Self::Sync => "sync",
            Self::Transfer => "transfer",
            Self::Restore => "restore",
            Self::Probe => "probe",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "storing" => Self::Storing,
            "sync" => Self::Sync,
            "transfer" => Self::Transfer,
            "restore" => Self::Restore,
            "probe" => Self::Probe,
            _ => return None,
        })
    }
}

/// Level of the sustained write speed (SDD §6.11.1). Never a state colour: an icon and a
/// line thickness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SpeedTier {
    /// < 5 MB/s.
    Turtle,
    /// 5–25 MB/s.
    Slow,
    /// 25–100 MB/s.
    Normal,
    /// 100–400 MB/s.
    Fast,
    /// > 400 MB/s.
    Lightning,
}

impl SpeedTier {
    /// The tier of a sustained write speed in MB/s (10⁶ bytes per second).
    #[must_use]
    pub fn from_write_mbps(mbps: f64) -> Self {
        if mbps < 5.0 {
            Self::Turtle
        } else if mbps < 25.0 {
            Self::Slow
        } else if mbps < 100.0 {
            Self::Normal
        } else if mbps <= 400.0 {
            Self::Fast
        } else {
            Self::Lightning
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Turtle => "turtle",
            Self::Slow => "slow",
            Self::Normal => "normal",
            Self::Fast => "fast",
            Self::Lightning => "lightning",
        }
    }
}

/// One measured transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeedSample {
    pub at: Timestamp,
    pub direction: SpeedDirection,
    pub origin: SpeedOrigin,
    pub bytes: ByteSize,
    pub elapsed_ms: u64,
    pub open_ms: Option<u64>,
}

impl SpeedSample {
    /// MB/s of the transfer (`None` when it took no measurable time).
    #[must_use]
    pub fn mbps(&self) -> Option<f64> {
        if self.elapsed_ms == 0 {
            return None;
        }
        #[allow(clippy::cast_precision_loss)]
        let mb = self.bytes.bytes() as f64 / 1_000_000.0;
        #[allow(clippy::cast_precision_loss)]
        let secs = self.elapsed_ms as f64 / 1000.0;
        Some(mb / secs)
    }

    /// Big enough to say something about the sustained speed (the quick measure always
    /// counts: it is the first sample of a new destination).
    #[must_use]
    pub fn counts(&self) -> bool {
        self.elapsed_ms > 0
            && (self.bytes.bytes() >= MIN_SAMPLE_BYTES || self.origin == SpeedOrigin::Probe)
    }
}

/// Median of the values (`None` if empty). Outliers do not move it.
#[must_use]
pub fn median(values: &[f64]) -> Option<f64> {
    let mut sorted: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted.get(mid).copied()
    } else {
        Some((sorted.get(mid - 1)? + sorted.get(mid)?) / 2.0)
    }
}

/// What the samples of a destination say.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SpeedSummary {
    pub write_mbps: Option<f64>,
    pub read_mbps: Option<f64>,
    /// Median latency of opening a write.
    pub open_ms: Option<u64>,
    /// Samples behind the write median.
    pub samples: u32,
    pub measured_at: Option<Timestamp>,
    /// The last three writes were under half of the median before them ("Más lento de lo
    /// habitual").
    pub degraded: bool,
}

impl SpeedSummary {
    /// `None`: not measured yet ("Sin medir").
    #[must_use]
    pub fn tier(&self) -> Option<SpeedTier> {
        self.write_mbps.map(SpeedTier::from_write_mbps)
    }
}

fn rates(samples: &[SpeedSample], direction: SpeedDirection) -> Vec<f64> {
    samples
        .iter()
        .filter(|s| s.direction == direction && s.counts())
        .filter_map(SpeedSample::mbps)
        .collect()
}

fn last(values: &[f64], n: usize) -> &[f64] {
    values
        .get(values.len().saturating_sub(n)..)
        .unwrap_or(values)
}

/// Summarises the samples of a destination (oldest first).
#[must_use]
pub fn summarize(samples: &[SpeedSample]) -> SpeedSummary {
    let writes = rates(samples, SpeedDirection::Write);
    let reads = rates(samples, SpeedDirection::Read);
    let opens: Vec<f64> = samples
        .iter()
        .filter(|s| s.direction == SpeedDirection::Write)
        .filter_map(|s| s.open_ms)
        .map(|ms| {
            #[allow(clippy::cast_precision_loss)]
            let v = ms as f64;
            v
        })
        .collect();
    let degraded = writes.len() >= 6 && {
        let (before, recent) = writes.split_at(writes.len() - 3);
        median(last(before, SAMPLE_WINDOW)).is_some_and(|m| recent.iter().all(|r| *r < m / 2.0))
    };
    SpeedSummary {
        write_mbps: median(last(&writes, SAMPLE_WINDOW)),
        read_mbps: median(last(&reads, SAMPLE_WINDOW)),
        open_ms: median(last(&opens, SAMPLE_WINDOW)).map(|v| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let ms = v.max(0.0).round() as u64;
            ms
        }),
        samples: u32::try_from(last(&writes, SAMPLE_WINDOW).len()).unwrap_or(u32::MAX),
        measured_at: samples.iter().filter(|s| s.counts()).map(|s| s.at).max(),
        degraded,
    }
}

/// Share of the last 30 days the destination was connected, from its connection changes
/// (`(when, connected)`, oldest first). The time before the first known change does not
/// count. `None` without history.
#[must_use]
pub fn availability(changes: &[(Timestamp, bool)], now: Timestamp) -> Option<f64> {
    let start = now - SignedDuration::from_hours(AVAILABILITY_DAYS * 24);
    let mut state: Option<bool> = None;
    let mut cursor = start;
    let (mut up, mut total) = (0i64, 0i64);
    for (at, connected) in changes {
        let at = (*at).min(now);
        if at > cursor {
            if let Some(was) = state {
                let span = (at - cursor).as_secs();
                total += span;
                if was {
                    up += span;
                }
            }
            cursor = at;
        }
        state = Some(*connected);
    }
    if let Some(was) = state
        && now > cursor
    {
        let span = (now - cursor).as_secs();
        total += span;
        if was {
            up += span;
        }
    }
    state?;
    if total == 0 {
        return Some(if state == Some(true) { 1.0 } else { 0.0 });
    }
    #[allow(clippy::cast_precision_loss)]
    Some(up as f64 / total as f64)
}

/// Seconds to move `bytes` at `mbps` (rounded up; `None` without a speed).
#[must_use]
pub fn estimate_secs(bytes: ByteSize, mbps: Option<f64>) -> Option<u64> {
    let mbps = mbps.filter(|m| m.is_finite() && *m > 0.0)?;
    #[allow(clippy::cast_precision_loss)]
    let secs = bytes.bytes() as f64 / (mbps * 1_000_000.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some(secs.ceil().max(0.0) as u64)
}

/// A destination as the recommendation sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate {
    pub id: DestinationId,
    pub connected: bool,
    /// `0..=1`; `None`: no history yet.
    pub availability: Option<f64>,
    pub write_mbps: Option<f64>,
    /// Free space for Arka (the disk or what is left of the quota); `None`: unknown.
    pub free: Option<ByteSize>,
    /// A volume of this computer (*Este Mac*, a disk, a pen drive): not "fuera de este
    /// equipo".
    pub local: bool,
}

/// Score of a destination for the next copies, `0..=100` (SDD §6.11.1): availability
/// first (the primary must always be there), then the speed and the room for `next_copy`.
#[must_use]
pub fn score(candidate: &Candidate, next_copy: ByteSize) -> f64 {
    let availability = candidate
        .availability
        .unwrap_or(if candidate.connected { 0.8 } else { 0.5 })
        .clamp(0.0, 1.0);
    // log10: 1 MB/s → 0, 1000 MB/s → 1.
    let speed = candidate
        .write_mbps
        .map_or(0.5, |m| (m.max(1.0).log10() / 3.0).clamp(0.0, 1.0));
    let space = candidate.free.map_or(0.5, |free| {
        let need = next_copy.bytes().max(1);
        if free.bytes() < need {
            0.0
        } else {
            #[allow(clippy::cast_precision_loss)]
            let ratio = free.bytes() as f64 / need as f64;
            (ratio / 10.0).clamp(0.1, 1.0)
        }
    });
    (availability * 50.0 + speed * 30.0 + space * 20.0).clamp(0.0, 100.0)
}

/// What the wizard marks (it never changes anything by itself).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Recommendation {
    /// "Recomendado como principal": the best connected destination.
    pub primary: Option<DestinationId>,
    /// "Recomendado como copia fuera de este equipo": the best that is not a local volume.
    pub offsite: Option<DestinationId>,
}

/// Picks the recommended destinations among `candidates`.
#[must_use]
pub fn recommend(candidates: &[Candidate], next_copy: ByteSize) -> Recommendation {
    let best = |filter: &dyn Fn(&Candidate) -> bool| {
        candidates
            .iter()
            .filter(|c| filter(c))
            .map(|c| (c.id, score(c, next_copy)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    };
    let primary = best(&|c: &Candidate| c.connected);
    let offsite = best(&|c: &Candidate| !c.local && Some(c.id) != primary);
    Recommendation { primary, offsite }
}

/// Why a destination is a poor primary ("mejor como copia").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrimaryWarning {
    pub slow: bool,
    pub unreliable: bool,
}

/// `None` when it is fine as a primary.
#[must_use]
pub fn primary_warning(candidate: &Candidate) -> Option<PrimaryWarning> {
    let slow = candidate
        .write_mbps
        .is_some_and(|m| SpeedTier::from_write_mbps(m) == SpeedTier::Turtle);
    let unreliable = candidate
        .availability
        .is_some_and(|a| a < MIN_PRIMARY_AVAILABILITY);
    (slow || unreliable).then_some(PrimaryWarning { slow, unreliable })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn t0() -> Timestamp {
        arka_time::utc_at(2026, 11, 1, 0, 0, 0).unwrap()
    }

    fn write(mb: u64, secs: u64) -> SpeedSample {
        SpeedSample {
            at: t0(),
            direction: SpeedDirection::Write,
            origin: SpeedOrigin::Storing,
            bytes: ByteSize::new(mb * 1_000_000),
            elapsed_ms: secs * 1000,
            open_ms: Some(20),
        }
    }

    #[test]
    fn tiers_at_their_limits() {
        assert_eq!(SpeedTier::from_write_mbps(0.0), SpeedTier::Turtle);
        assert_eq!(SpeedTier::from_write_mbps(4.99), SpeedTier::Turtle);
        assert_eq!(SpeedTier::from_write_mbps(5.0), SpeedTier::Slow);
        assert_eq!(SpeedTier::from_write_mbps(24.9), SpeedTier::Slow);
        assert_eq!(SpeedTier::from_write_mbps(25.0), SpeedTier::Normal);
        assert_eq!(SpeedTier::from_write_mbps(99.9), SpeedTier::Normal);
        assert_eq!(SpeedTier::from_write_mbps(100.0), SpeedTier::Fast);
        assert_eq!(SpeedTier::from_write_mbps(400.0), SpeedTier::Fast);
        assert_eq!(SpeedTier::from_write_mbps(400.1), SpeedTier::Lightning);
    }

    #[test]
    fn median_ignores_outliers_and_small_transfers() {
        let mut samples: Vec<_> = (0..9).map(|_| write(100, 1)).collect();
        samples.push(write(100, 100)); // 1 MB/s outlier
        samples.push(write(10, 1)); // too small: ignored
        let s = summarize(&samples);
        assert_eq!(s.write_mbps, Some(100.0));
        assert_eq!(s.tier(), Some(SpeedTier::Fast));
        assert_eq!(s.samples, 10);
        assert_eq!(s.open_ms, Some(20));
        assert!(!s.degraded);
        assert_eq!(median(&[1.0, 3.0]), Some(2.0));
        assert_eq!(median(&[]), None);
        assert_eq!(summarize(&[]).tier(), None);
        // The quick measure counts although it is small.
        let probe = SpeedSample {
            origin: SpeedOrigin::Probe,
            ..write(16, 1)
        };
        assert_eq!(summarize(&[probe]).write_mbps, Some(16.0));
    }

    #[test]
    fn degradation_needs_three_slow_writes_in_a_row() {
        let mut samples: Vec<_> = (0..5).map(|_| write(100, 1)).collect();
        samples.extend([write(100, 3), write(100, 3)]);
        assert!(!summarize(&samples).degraded);
        samples.push(write(100, 3));
        assert!(summarize(&samples).degraded);
        samples.push(write(100, 1));
        assert!(!summarize(&samples).degraded);
    }

    #[test]
    fn availability_is_time_weighted() {
        let now = t0() + SignedDuration::from_hours(40 * 24);
        assert_eq!(availability(&[], now), None);
        // Connected since long ago.
        assert_eq!(availability(&[(t0(), true)], now), Some(1.0));
        // 10 days connected, then 20 disconnected (inside the window).
        let changes = [
            (now - SignedDuration::from_hours(30 * 24), true),
            (now - SignedDuration::from_hours(20 * 24), false),
        ];
        let a = availability(&changes, now).unwrap();
        assert!((a - 1.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn estimates_round_up() {
        assert_eq!(
            estimate_secs(ByteSize::new(250_000_000), Some(100.0)),
            Some(3)
        );
        assert_eq!(estimate_secs(ByteSize::new(1), None), None);
        assert_eq!(estimate_secs(ByteSize::new(1), Some(0.0)), None);
    }

    fn cand(id: DestinationId, connected: bool, local: bool) -> Candidate {
        Candidate {
            id,
            connected,
            availability: Some(0.99),
            write_mbps: Some(150.0),
            free: Some(ByteSize::new(500_000_000_000)),
            local,
        }
    }

    #[test]
    fn recommends_and_warns() {
        let (mac, usb, sftp) = (
            DestinationId::new(),
            DestinationId::new(),
            DestinationId::new(),
        );
        let mut slow = cand(sftp, true, false);
        slow.write_mbps = Some(2.0);
        slow.availability = Some(0.7);
        let r = recommend(
            &[cand(mac, true, true), cand(usb, false, true), slow],
            ByteSize::new(1_000_000_000),
        );
        assert_eq!(r.primary, Some(mac));
        assert_eq!(r.offsite, Some(sftp));
        assert_eq!(
            primary_warning(&slow),
            Some(PrimaryWarning {
                slow: true,
                unreliable: true
            })
        );
        assert_eq!(primary_warning(&cand(mac, true, true)), None);
    }

    fn any_candidate() -> impl Strategy<Value = Candidate> {
        (
            any::<bool>(),
            proptest::option::of(0.0f64..=1.0),
            proptest::option::of(0.1f64..2000.0),
            proptest::option::of(0u64..10_000_000_000_000),
            any::<bool>(),
        )
            .prop_map(
                |(connected, availability, write_mbps, free, local)| Candidate {
                    id: DestinationId::new(),
                    connected,
                    availability,
                    write_mbps,
                    free: free.map(ByteSize::new),
                    local,
                },
            )
    }

    proptest! {
        #[test]
        fn a_disconnected_destination_is_never_the_primary(
            cands in proptest::collection::vec(any_candidate(), 0..8),
            next in 0u64..100_000_000_000,
        ) {
            let r = recommend(&cands, ByteSize::new(next));
            if let Some(id) = r.primary {
                let c = cands.iter().find(|c| c.id == id).unwrap();
                prop_assert!(c.connected);
            }
            prop_assert!(r.primary.is_some() == cands.iter().any(|c| c.connected));
        }

        #[test]
        fn more_availability_never_lowers_the_score(
            c in any_candidate(),
            a in 0.0f64..=1.0,
            b in 0.0f64..=1.0,
            next in 0u64..100_000_000_000,
        ) {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            let next = ByteSize::new(next);
            let low = score(&Candidate { availability: Some(lo), ..c }, next);
            let high = score(&Candidate { availability: Some(hi), ..c }, next);
            prop_assert!(high >= low);
        }
    }
}
