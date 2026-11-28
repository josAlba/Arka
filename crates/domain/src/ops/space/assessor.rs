//! `SpaceAssessor` (SDD §10.9): the level of a measured path, pure.
//!
//! - `Low` below the low threshold (percent **or** bytes), `Critical` below the critical one.
//! - **Hysteresis**: to leave a level the free space must clear its threshold by 2 % of the
//!   volume more (2 % of the byte threshold when the protocol does not report the size), so
//!   a measure that oscillates around a threshold changes level once, not in a loop.
//! - **The next copy does not fit**: when the copies due in the next 24 h need more than
//!   what is free, the path is at least `Low`, with the biggest of them named.

use super::{LowSpacePolicy, Shortfall, SpaceLevel, SpaceReading, SpaceThreshold, UpcomingCopy};
use crate::shared::ByteSize;

/// What the assessor decided for one measure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceAssessment {
    pub level: SpaceLevel,
    pub shortfall: Option<Shortfall>,
}

/// See the module docs.
#[derive(Debug, Clone, Copy, Default)]
pub struct SpaceAssessor;

impl SpaceAssessor {
    /// Margin, in percent of the volume, to leave a level.
    pub const HYSTERESIS_PERCENT: u64 = 2;

    /// Whether `reading` is below `threshold` plus `margin_percent` % of the volume.
    fn below(threshold: SpaceThreshold, reading: SpaceReading, margin_percent: u64) -> bool {
        let free = u128::from(reading.free().bytes());
        let limit = u128::from(threshold.bytes().bytes());
        if limit > 0 {
            let margin = reading.total().map_or_else(
                || limit * u128::from(margin_percent) / 100,
                |total| u128::from(total.bytes()) * u128::from(margin_percent) / 100,
            );
            if free < limit + margin {
                return true;
            }
        }
        match reading.total() {
            Some(total) if threshold.percent() > 0 && total.bytes() > 0 => {
                free * 100
                    < u128::from(total.bytes())
                        * (u128::from(threshold.percent()) + u128::from(margin_percent))
            }
            _ => false,
        }
    }

    /// The level of a measure given the previous level of the same path.
    #[must_use]
    pub fn level(
        policy: &LowSpacePolicy,
        previous: SpaceLevel,
        reading: SpaceReading,
    ) -> SpaceLevel {
        let m = Self::HYSTERESIS_PERCENT;
        let critical = |margin| Self::below(policy.critical(), reading, margin);
        let low = |margin| Self::below(policy.low(), reading, margin);
        match previous {
            SpaceLevel::Critical => {
                if critical(m) {
                    SpaceLevel::Critical
                } else if low(m) {
                    SpaceLevel::Low
                } else {
                    SpaceLevel::Ok
                }
            }
            SpaceLevel::Low => {
                if critical(0) {
                    SpaceLevel::Critical
                } else if low(m) {
                    SpaceLevel::Low
                } else {
                    SpaceLevel::Ok
                }
            }
            SpaceLevel::Ok | SpaceLevel::Unknown => {
                if critical(0) {
                    SpaceLevel::Critical
                } else if low(0) {
                    SpaceLevel::Low
                } else {
                    SpaceLevel::Ok
                }
            }
        }
    }

    /// The copies of the next 24 h that do not fit (`None`: they fit, or there are none).
    #[must_use]
    pub fn shortfall(reading: SpaceReading, upcoming: &[UpcomingCopy]) -> Option<Shortfall> {
        let needed: ByteSize = upcoming.iter().map(|c| c.bytes).sum();
        if needed <= reading.free() {
            return None;
        }
        let biggest = upcoming.iter().max_by_key(|c| c.bytes)?;
        Some(Shortfall {
            plan: biggest.plan,
            plan_name: biggest.plan_name.clone(),
            needed,
            free: reading.free(),
        })
    }

    /// The level and, if the next copies do not fit, why (then at least `Low`).
    #[must_use]
    pub fn assess(
        policy: &LowSpacePolicy,
        previous: SpaceLevel,
        reading: SpaceReading,
        upcoming: &[UpcomingCopy],
    ) -> SpaceAssessment {
        let level = Self::level(policy, previous, reading);
        let shortfall = Self::shortfall(reading, upcoming);
        let level = if shortfall.is_some() && level.rank() < SpaceLevel::Low.rank() {
            SpaceLevel::Low
        } else {
            level
        };
        SpaceAssessment { level, shortfall }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::shared::PlanId;

    const GB: u64 = 1_000_000_000;

    fn reading(total_gb: u64, free_bytes: u64) -> SpaceReading {
        SpaceReading::new(
            Some(ByteSize::new(total_gb * GB)),
            ByteSize::new(free_bytes),
        )
        .unwrap()
    }

    fn level(previous: SpaceLevel, r: SpaceReading) -> SpaceLevel {
        SpaceAssessor::level(&LowSpacePolicy::default(), previous, r)
    }

    #[test]
    fn default_thresholds() {
        // 100 GB volume: Low below 10 GB (10 %), Critical below 5 GB (5 %).
        assert_eq!(
            level(SpaceLevel::Unknown, reading(100, 50 * GB)),
            SpaceLevel::Ok
        );
        assert_eq!(level(SpaceLevel::Ok, reading(100, 9 * GB)), SpaceLevel::Low);
        assert_eq!(
            level(SpaceLevel::Ok, reading(100, 4 * GB)),
            SpaceLevel::Critical
        );
        // 1 TB volume: 10 % is 100 GB, so 60 GB free is already Low.
        assert_eq!(
            level(SpaceLevel::Ok, reading(1000, 60 * GB)),
            SpaceLevel::Low
        );
        // 20 GB volume: 4 GB is 20 % but below 5 GB.
        assert_eq!(level(SpaceLevel::Ok, reading(20, 4 * GB)), SpaceLevel::Low);
        // 20 GB volume: 900 MB is below 1 GB: Critical.
        assert_eq!(
            level(SpaceLevel::Ok, reading(20, 900_000_000)),
            SpaceLevel::Critical
        );
    }

    #[test]
    fn without_the_size_only_bytes_count() {
        let r = SpaceReading::new(None, ByteSize::new(3 * GB)).unwrap();
        assert_eq!(level(SpaceLevel::Ok, r), SpaceLevel::Low);
        let r = SpaceReading::new(None, ByteSize::new(500 * GB)).unwrap();
        assert_eq!(level(SpaceLevel::Ok, r), SpaceLevel::Ok);
        // Leaving Low needs 2 % of the byte threshold more (5.1 GB).
        let r = SpaceReading::new(None, ByteSize::new(5_050_000_000)).unwrap();
        assert_eq!(level(SpaceLevel::Low, r), SpaceLevel::Low);
        assert_eq!(level(SpaceLevel::Ok, r), SpaceLevel::Ok);
    }

    #[test]
    fn leaving_a_level_needs_the_margin() {
        // 100 GB: entering Low below 10 GB, leaving it above 12 GB.
        assert_eq!(
            level(SpaceLevel::Low, reading(100, 11 * GB)),
            SpaceLevel::Low
        );
        assert_eq!(level(SpaceLevel::Ok, reading(100, 11 * GB)), SpaceLevel::Ok);
        assert_eq!(
            level(SpaceLevel::Low, reading(100, 13 * GB)),
            SpaceLevel::Ok
        );
        // Critical → Low above 7 GB, → Ok above 12 GB.
        assert_eq!(
            level(SpaceLevel::Critical, reading(100, 6 * GB)),
            SpaceLevel::Critical
        );
        assert_eq!(
            level(SpaceLevel::Critical, reading(100, 8 * GB)),
            SpaceLevel::Low
        );
        assert_eq!(
            level(SpaceLevel::Critical, reading(100, 20 * GB)),
            SpaceLevel::Ok
        );
    }

    #[test]
    fn a_policy_can_disable_a_side() {
        let policy = LowSpacePolicy::new(
            SpaceThreshold::new(0, ByteSize::new(2 * GB)).unwrap(),
            SpaceThreshold::new(0, ByteSize::ZERO).unwrap(),
        )
        .unwrap();
        let r = reading(1000, 3 * GB);
        assert_eq!(
            SpaceAssessor::level(&policy, SpaceLevel::Ok, r),
            SpaceLevel::Ok
        );
        assert!(
            LowSpacePolicy::new(
                SpaceThreshold::new(5, ByteSize::new(GB)).unwrap(),
                SpaceThreshold::new(10, ByteSize::new(GB)).unwrap(),
            )
            .is_err()
        );
        assert!(SpaceThreshold::new(101, ByteSize::ZERO).is_err());
    }

    fn copy(name: &str, gb: u64) -> UpcomingCopy {
        UpcomingCopy {
            plan: PlanId::new(),
            plan_name: name.to_owned(),
            bytes: ByteSize::new(gb * GB),
        }
    }

    #[test]
    fn the_next_copy_does_not_fit() {
        let r = reading(1000, 400 * GB);
        let fits = [copy("shop", 100), copy("crm", 200)];
        let a = SpaceAssessor::assess(&LowSpacePolicy::default(), SpaceLevel::Ok, r, &fits);
        assert_eq!(a.level, SpaceLevel::Ok);
        assert_eq!(a.shortfall, None);
        let too_big = [copy("shop", 100), copy("crm", 350)];
        let a = SpaceAssessor::assess(&LowSpacePolicy::default(), SpaceLevel::Ok, r, &too_big);
        assert_eq!(
            a.level,
            SpaceLevel::Low,
            "above the thresholds, but it does not fit"
        );
        let s = a.shortfall.unwrap();
        assert_eq!(s.plan_name, "crm");
        assert_eq!(s.needed, ByteSize::new(450 * GB));
        assert_eq!(s.free, ByteSize::new(400 * GB));
        // Already Critical: stays Critical.
        let r = reading(1000, 10 * GB);
        let a = SpaceAssessor::assess(&LowSpacePolicy::default(), SpaceLevel::Ok, r, &too_big);
        assert_eq!(a.level, SpaceLevel::Critical);
        assert!(a.shortfall.is_some());
        // No copies: nothing is short.
        assert_eq!(SpaceAssessor::shortfall(r, &[]), None);
    }

    fn any_policy() -> impl Strategy<Value = LowSpacePolicy> {
        (0u8..=50, 0u64..=200, 0u8..=100, 0u64..=100).prop_map(|(cp, cb, lp_extra, lb_extra)| {
            let low_p = cp.saturating_add(lp_extra).min(100);
            LowSpacePolicy::new(
                SpaceThreshold::new(low_p, ByteSize::new((cb + lb_extra) * GB / 10)).unwrap(),
                SpaceThreshold::new(cp, ByteSize::new(cb * GB / 10)).unwrap(),
            )
            .unwrap()
        })
    }

    proptest! {
        /// A measure that oscillates by less than the margin around any value changes level
        /// at most once per threshold it crosses (never back and forth).
        #[test]
        fn hysteresis_never_oscillates(
            policy in any_policy(),
            total_gb in 1u64..=4000,
            center_permille in 0u64..=1000,
            start in prop::sample::select(SpaceLevel::ALL.to_vec()),
            steps in 2usize..40,
        ) {
            let total = total_gb * GB;
            let center = total * center_permille / 1000;
            // Half the hysteresis margin (1 % of the volume), and at most 1 % of the bytes.
            let jitter = (total / 100).min(center).min(policy.low().bytes().bytes() / 100 + 1);
            let mut previous = start;
            let mut changes = Vec::new();
            for i in 0..steps {
                let free = if i % 2 == 0 { center.saturating_sub(jitter) } else { (center + jitter).min(total) };
                let r = SpaceReading::new(Some(ByteSize::new(total)), ByteSize::new(free)).unwrap();
                let next = SpaceAssessor::level(&policy, previous, r);
                if next != previous && i > 0 {
                    changes.push((previous, next));
                }
                previous = next;
            }
            // After the first measure, the level may only move in one direction.
            let worse = changes.iter().filter(|(a, b)| b.rank() > a.rank()).count();
            let better = changes.iter().filter(|(a, b)| b.rank() < a.rank()).count();
            prop_assert!(worse == 0 || better == 0, "oscillated: {changes:?}");
            prop_assert!(changes.len() <= 2, "too many changes: {changes:?}");
        }

        /// The thresholds hold whatever the previous level: below the critical rule is always
        /// Critical, below the low rule never Ok, and clear of every margin always Ok.
        #[test]
        fn threshold_rules(
            policy in any_policy(),
            total_gb in 1u64..=4000,
            free_permille in 0u64..=1000,
            previous in prop::sample::select(SpaceLevel::ALL.to_vec()),
        ) {
            let total = total_gb * GB;
            let free = total * free_permille / 1000;
            let r = SpaceReading::new(Some(ByteSize::new(total)), ByteSize::new(free)).unwrap();
            let level = SpaceAssessor::level(&policy, previous, r);
            prop_assert_ne!(level, SpaceLevel::Unknown);
            if SpaceAssessor::below(policy.critical(), r, 0) {
                prop_assert_eq!(level, SpaceLevel::Critical);
            }
            if SpaceAssessor::below(policy.low(), r, 0) {
                prop_assert!(level.is_alarm());
            }
            if !SpaceAssessor::below(policy.low(), r, SpaceAssessor::HYSTERESIS_PERCENT) {
                prop_assert_eq!(level, SpaceLevel::Ok);
            }
        }

        /// "The next copy does not fit" iff the copies need more than what is free, and then
        /// the level is never Ok.
        #[test]
        fn next_copy_rule(
            free_gb in 0u64..=500,
            sizes in prop::collection::vec(0u64..=300, 0..5),
        ) {
            let r = SpaceReading::new(Some(ByteSize::new(1000 * GB)), ByteSize::new(free_gb * GB)).unwrap();
            let copies: Vec<UpcomingCopy> = sizes.iter().map(|gb| copy("p", *gb)).collect();
            let a = SpaceAssessor::assess(&LowSpacePolicy::default(), SpaceLevel::Ok, r, &copies);
            let needed: u64 = sizes.iter().sum();
            prop_assert_eq!(a.shortfall.is_some(), needed > free_gb);
            if a.shortfall.is_some() {
                prop_assert!(a.level.is_alarm());
            }
        }
    }
}
