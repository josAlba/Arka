//! `PointInTimeResolver` (SDD §6.12): "restore the server to a moment". Pure.

use arka_time::{SignedDuration, Timestamp};

use crate::shared::VersionId;

/// A version on the timeline of a resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionPoint {
    pub id: VersionId,
    pub created_at: Timestamp,
    /// Only `Available` versions can be picked (deleted, missing or corrupt ones are drawn
    /// on the timeline but skipped).
    pub restorable: bool,
}

/// The versions of one resource (a lane of the timeline), in any order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lane<K> {
    pub resource: K,
    pub versions: Vec<VersionPoint>,
}

/// The version picked for a resource (`None`: no restorable version at or before `t`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick<K> {
    pub resource: K,
    pub version: Option<VersionPoint>,
}

/// Result of [`PointInTimeResolver::resolve`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution<K> {
    pub at: Timestamp,
    /// One per lane, in the order of the lanes.
    pub picks: Vec<Pick<K>>,
    /// Time between the oldest and the newest picked versions (`None` with fewer than two).
    pub gap: Option<SignedDuration>,
}

impl<K> Resolution<K> {
    /// The picked versions are more than [`PointInTimeResolver::WARN_GAP`] apart: the UI
    /// warns ("La BD es de las 03:15 y los ficheros de las 04:00").
    #[must_use]
    pub fn warns(&self) -> bool {
        self.gap.is_some_and(|g| g > PointInTimeResolver::WARN_GAP)
    }
}

/// Picks, for each resource, the last restorable version created at or before an instant.
#[derive(Debug, Clone, Copy, Default)]
pub struct PointInTimeResolver;

impl PointInTimeResolver {
    /// Above this gap between the picked versions the UI shows a warning.
    pub const WARN_GAP: SignedDuration = SignedDuration::from_hours(1);

    /// For each lane, the restorable version with the greatest `created_at ≤ at` (ties: the
    /// greatest id, i.e. the one recorded last), and the gap between the picks.
    #[must_use]
    pub fn resolve<K: Clone>(at: Timestamp, lanes: &[Lane<K>]) -> Resolution<K> {
        let picks: Vec<Pick<K>> = lanes
            .iter()
            .map(|lane| Pick {
                resource: lane.resource.clone(),
                version: lane
                    .versions
                    .iter()
                    .filter(|v| v.restorable && v.created_at <= at)
                    .max_by_key(|v| (v.created_at, v.id))
                    .copied(),
            })
            .collect();
        let times: Vec<Timestamp> = picks
            .iter()
            .filter_map(|p| p.version.map(|v| v.created_at))
            .collect();
        let gap = match (times.iter().min(), times.iter().max()) {
            (Some(min), Some(max)) if times.len() >= 2 => Some(*max - *min),
            _ => None,
        };
        Resolution { at, picks, gap }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn t(h: u32, m: u32) -> Timestamp {
        arka_time::utc_at(2026, 11, 26, h, m, 0).unwrap()
    }

    fn point(at: Timestamp, restorable: bool) -> VersionPoint {
        VersionPoint {
            id: VersionId::new(),
            created_at: at,
            restorable,
        }
    }

    #[test]
    fn picks_the_last_version_before_the_instant_per_lane() {
        let db = vec![
            point(t(1, 15), true),
            point(t(3, 15), true),
            point(t(5, 15), true),
        ];
        let files = vec![point(t(4, 0), true), point(t(2, 0), true)];
        let lanes = vec![
            Lane {
                resource: "db",
                versions: db.clone(),
            },
            Lane {
                resource: "files",
                versions: files.clone(),
            },
        ];
        let r = PointInTimeResolver::resolve(t(4, 30), &lanes);
        assert_eq!(r.picks[0].version, Some(db[1]));
        assert_eq!(r.picks[1].version, Some(files[0]));
        assert_eq!(r.gap, Some(SignedDuration::from_mins(45)));
        assert!(!r.warns());
        // At exactly a version's time it is included.
        let r = PointInTimeResolver::resolve(t(5, 15), &lanes);
        assert_eq!(r.picks[0].version, Some(db[2]));
        assert_eq!(r.gap, Some(SignedDuration::from_mins(75)));
        assert!(r.warns());
    }

    #[test]
    fn skips_unrestorable_and_future_versions() {
        let good = point(t(1, 0), true);
        let lanes = vec![Lane {
            resource: 1,
            versions: vec![good, point(t(2, 0), false), point(t(9, 0), true)],
        }];
        let r = PointInTimeResolver::resolve(t(3, 0), &lanes);
        assert_eq!(r.picks[0].version, Some(good));
        assert_eq!(r.gap, None, "one pick has no gap");
        let r = PointInTimeResolver::resolve(t(0, 30), &lanes);
        assert_eq!(r.picks[0].version, None);
        assert!(!r.warns());
    }

    proptest! {
        /// The pick is restorable, not after `at`, and no other restorable version of the lane
        /// lies between it and `at`.
        #[test]
        fn pick_is_the_latest_restorable_not_after_t(
            offsets in proptest::collection::vec((0i64..10_000, any::<bool>()), 0..20),
            at in 0i64..10_000,
        ) {
            let base = t(0, 0);
            let versions: Vec<VersionPoint> = offsets
                .iter()
                .map(|(o, r)| point(base + SignedDuration::from_mins(*o), *r))
                .collect();
            let at = base + SignedDuration::from_mins(at);
            let r = PointInTimeResolver::resolve(at, &[Lane { resource: (), versions: versions.clone() }]);
            match r.picks[0].version {
                Some(p) => {
                    prop_assert!(p.restorable && p.created_at <= at);
                    prop_assert!(versions
                        .iter()
                        .filter(|v| v.restorable && v.created_at <= at)
                        .all(|v| v.created_at <= p.created_at));
                }
                None => prop_assert!(versions.iter().all(|v| !v.restorable || v.created_at > at)),
            }
        }

        /// The gap is the spread of the picks and is never negative.
        #[test]
        fn gap_is_the_spread_of_the_picks(
            lanes in proptest::collection::vec(proptest::collection::vec(0i64..5_000, 0..6), 1..5),
            at in 0i64..5_000,
        ) {
            let base = t(0, 0);
            let lanes: Vec<Lane<usize>> = lanes
                .iter()
                .enumerate()
                .map(|(i, l)| Lane {
                    resource: i,
                    versions: l.iter().map(|o| point(base + SignedDuration::from_mins(*o), true)).collect(),
                })
                .collect();
            let r = PointInTimeResolver::resolve(base + SignedDuration::from_mins(at), &lanes);
            prop_assert_eq!(r.picks.len(), lanes.len());
            let picked: Vec<_> = r.picks.iter().filter_map(|p| p.version).collect();
            if picked.len() >= 2 {
                let gap = r.gap.unwrap();
                prop_assert!(gap >= SignedDuration::ZERO);
                let min = picked.iter().map(|v| v.created_at).min().unwrap();
                let max = picked.iter().map(|v| v.created_at).max().unwrap();
                prop_assert_eq!(gap, max - min);
                prop_assert_eq!(r.warns(), gap > SignedDuration::from_hours(1));
            } else {
                prop_assert_eq!(r.gap, None);
            }
        }
    }
}
