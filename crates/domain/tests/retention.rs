//! `RetentionEvaluator` (SDD §7.2): concrete cases and properties.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::collections::HashSet;
use std::num::NonZeroU32;

use arka_domain::catalog::{BackupVersion, DeletionReason, RetentionRule};
use arka_domain::services::{RetentionDecision, RetentionEvaluator};
use arka_domain::shared::{ByteSize, VersionId};
use arka_domain::tasks::{Gfs, RetentionPolicy};
use arka_time::{Offset, SignedDuration, TimeZone, Timestamp};
use common::{at, cet, version};
use pretty_assertions::assert_eq;
use proptest::prelude::*;

fn nz(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).unwrap()
}

fn policy(
    keep_last: Option<u32>,
    keep_within: Option<u32>,
    gfs: Option<Gfs>,
    max: Option<u64>,
    min_keep: u32,
) -> RetentionPolicy {
    RetentionPolicy::new(
        keep_last.map(nz),
        keep_within.map(nz),
        gfs,
        max.map(ByteSize::new),
        nz(min_keep),
    )
    .unwrap()
}

fn now() -> Timestamp {
    at(2026, 11, 26, 12, 0)
}

/// One version per day, `days` days back from `now` (index 0 = today).
fn daily(days: u32, size: u64) -> Vec<BackupVersion> {
    (0..days)
        .map(|d| {
            version(
                now() - SignedDuration::from_hours(i64::from(d) * 24),
                size,
                false,
            )
        })
        .collect()
}

fn deleted_ids(decision: &RetentionDecision) -> Vec<VersionId> {
    decision.delete.iter().map(|(id, _)| *id).collect()
}

fn kept<'a>(versions: &'a [BackupVersion], decision: &RetentionDecision) -> Vec<&'a BackupVersion> {
    let deleted: HashSet<_> = deleted_ids(decision).into_iter().collect();
    versions
        .iter()
        .filter(|v| v.status().is_available() && !deleted.contains(&v.id()))
        .collect()
}

const KEEP_RULES: DeletionReason = DeletionReason::Retention {
    rule: RetentionRule::KeepRules,
};
const MAX_SIZE: DeletionReason = DeletionReason::Retention {
    rule: RetentionRule::MaxTotalSize,
};

#[test]
fn no_rules_keeps_everything() {
    let versions = daily(30, 100);
    let decision =
        RetentionEvaluator::evaluate(&RetentionPolicy::keep_all(), &versions, now(), None);
    assert!(decision.delete.is_empty());
    assert!(!decision.quota_exceeded);
    assert_eq!(decision.kept_size, ByteSize::new(3000));
}

#[test]
fn keep_last() {
    let versions = daily(6, 100);
    let decision = RetentionEvaluator::evaluate(
        &policy(Some(3), None, None, None, 1),
        &versions,
        now(),
        None,
    );
    // Oldest first.
    let expected: Vec<_> = versions[3..]
        .iter()
        .rev()
        .map(|v| (v.id(), KEEP_RULES))
        .collect();
    assert_eq!(decision.delete, expected);
}

#[test]
fn keep_within_days_is_strict() {
    let versions = daily(10, 100);
    let decision = RetentionEvaluator::evaluate(
        &policy(None, Some(7), None, None, 1),
        &versions,
        now(),
        None,
    );
    // Days 0..=6 are younger than 7 days; day 7 is exactly 7 days old and goes.
    let expected: HashSet<_> = versions[7..].iter().map(BackupVersion::id).collect();
    assert_eq!(
        deleted_ids(&decision).into_iter().collect::<HashSet<_>>(),
        expected
    );
}

#[test]
fn keep_last_and_keep_within_combine() {
    let versions = daily(10, 100);
    let decision = RetentionEvaluator::evaluate(
        &policy(Some(5), Some(2), None, None, 1),
        &versions,
        now(),
        None,
    );
    assert_eq!(decision.delete.len(), 5);
}

#[test]
fn gfs_daily_keeps_newest_of_each_day() {
    // Two versions per day (03:00 and 15:00 UTC) on Nov 20..=24.
    let mut versions = Vec::new();
    for day in 20..=24 {
        versions.push(version(at(2026, 11, day, 3, 0), 10, false));
        versions.push(version(at(2026, 11, day, 15, 0), 10, false));
    }
    let gfs = Gfs::new(3, 0, 0, 0).unwrap();
    let decision = RetentionEvaluator::evaluate(
        &policy(None, None, Some(gfs), None, 1),
        &versions,
        now(),
        None,
    );
    let kept: Vec<_> = kept(&versions, &decision)
        .iter()
        .map(|v| v.created_at())
        .collect();
    assert_eq!(
        kept,
        vec![
            at(2026, 11, 22, 15, 0),
            at(2026, 11, 23, 15, 0),
            at(2026, 11, 24, 15, 0)
        ]
    );
    assert!(decision.delete.iter().all(|(_, r)| *r == KEEP_RULES));
}

#[test]
fn gfs_weekly_uses_iso_weeks() {
    // 2026-11-02 is a Monday. One version per day for three ISO weeks (W45..W47).
    let versions: Vec<_> = (0..21)
        .map(|d| {
            version(
                at(2026, 11, 2, 1, 0) + SignedDuration::from_hours(i64::from(d) * 24),
                10,
                false,
            )
        })
        .collect();
    let gfs = Gfs::new(0, 2, 0, 0).unwrap();
    let decision = RetentionEvaluator::evaluate(
        &policy(None, None, Some(gfs), None, 1),
        &versions,
        now(),
        None,
    );
    let kept: Vec<_> = kept(&versions, &decision)
        .iter()
        .map(|v| v.created_at())
        .collect();
    // Sundays of W46 and W47.
    assert_eq!(kept, vec![at(2026, 11, 15, 1, 0), at(2026, 11, 22, 1, 0)]);
}

#[test]
fn gfs_monthly_and_yearly() {
    let versions = vec![
        version(at(2024, 6, 1, 0, 0), 10, false),
        version(at(2024, 12, 31, 0, 0), 10, false),
        version(at(2025, 3, 1, 0, 0), 10, false),
        version(at(2025, 12, 1, 0, 0), 10, false),
        version(at(2026, 9, 10, 0, 0), 10, false),
        version(at(2026, 10, 5, 0, 0), 10, false),
        version(at(2026, 10, 20, 0, 0), 10, false),
        version(at(2026, 11, 1, 0, 0), 10, false),
    ];
    let gfs = Gfs::new(0, 0, 2, 3).unwrap();
    let decision = RetentionEvaluator::evaluate(
        &policy(None, None, Some(gfs), None, 1),
        &versions,
        now(),
        None,
    );
    let kept: Vec<_> = kept(&versions, &decision)
        .iter()
        .map(|v| v.created_at())
        .collect();
    assert_eq!(
        kept,
        vec![
            at(2024, 12, 31, 0, 0), // yearly 2024
            at(2025, 12, 1, 0, 0),  // yearly 2025
            at(2026, 10, 20, 0, 0), // monthly October
            at(2026, 11, 1, 0, 0),  // monthly November + yearly 2026 + newest
        ]
    );
}

#[test]
fn recommended_preset_over_a_year_of_dailies() {
    let versions = daily(365, 10);
    let decision =
        RetentionEvaluator::evaluate(&RetentionPolicy::recommended(), &versions, now(), None);
    let kept = kept(&versions, &decision).len();
    // 7 daily + up to 4 weekly + up to 6 monthly + 1 yearly, with overlaps.
    assert!((10..=18).contains(&kept), "kept {kept}");
}

#[test]
fn max_total_size_deletes_oldest_first() {
    let versions = daily(5, 100);
    let decision = RetentionEvaluator::evaluate(
        &policy(None, None, None, Some(250), 1),
        &versions,
        now(),
        None,
    );
    let expected: Vec<_> = versions[2..]
        .iter()
        .rev()
        .map(|v| (v.id(), MAX_SIZE))
        .collect();
    assert_eq!(decision.delete, expected);
    assert!(!decision.quota_exceeded);
    assert_eq!(decision.kept_size, ByteSize::new(200));
}

#[test]
fn max_total_size_respects_min_keep() {
    let versions = daily(5, 100);
    let decision = RetentionEvaluator::evaluate(
        &policy(None, None, None, Some(250), 4),
        &versions,
        now(),
        None,
    );
    assert_eq!(decision.delete, vec![(versions[4].id(), MAX_SIZE)]);
    assert!(decision.quota_exceeded);
    assert_eq!(decision.kept_size, ByteSize::new(400));
}

#[test]
fn max_total_size_after_keep_rules() {
    let versions = daily(6, 100);
    let decision =
        RetentionEvaluator::evaluate(&RetentionPolicy::limited_space(), &versions, now(), None);
    assert_eq!(decision.delete, vec![(versions[5].id(), KEEP_RULES)]);
    let tight = policy(Some(5), None, None, Some(300), 1);
    let decision = RetentionEvaluator::evaluate(&tight, &versions, now(), None);
    assert_eq!(
        decision.delete,
        vec![
            (versions[5].id(), KEEP_RULES),
            (versions[4].id(), MAX_SIZE),
            (versions[3].id(), MAX_SIZE),
        ]
    );
}

#[test]
fn pinned_versions_survive_rules_and_quota() {
    let mut versions = daily(5, 100);
    versions[4] = version(versions[4].created_at(), 100, true);
    let decision = RetentionEvaluator::evaluate(
        &policy(Some(1), None, None, None, 1),
        &versions,
        now(),
        None,
    );
    assert!(!deleted_ids(&decision).contains(&versions[4].id()));
    assert_eq!(decision.delete.len(), 3);

    let decision = RetentionEvaluator::evaluate(
        &policy(None, None, None, Some(100), 1),
        &versions,
        now(),
        None,
    );
    assert!(!deleted_ids(&decision).contains(&versions[4].id()));
    assert!(!deleted_ids(&decision).contains(&versions[0].id()));
    assert!(decision.quota_exceeded, "newest + pinned = 200 > 100");
}

#[test]
fn min_keep_rescues_newest() {
    let versions: Vec<_> = (10..15)
        .map(|d| {
            version(
                now() - SignedDuration::from_hours(i64::from(d) * 24),
                100,
                false,
            )
        })
        .collect();
    let decision = RetentionEvaluator::evaluate(
        &policy(None, Some(1), None, None, 3),
        &versions,
        now(),
        None,
    );
    let kept: Vec<_> = kept(&versions, &decision).iter().map(|v| v.id()).collect();
    assert_eq!(
        kept,
        versions[..3]
            .iter()
            .map(BackupVersion::id)
            .collect::<Vec<_>>()
    );
}

#[test]
fn just_created_is_never_deleted() {
    // A clock skew makes the just-created version look older than others.
    let versions = daily(5, 100);
    let just = versions[3].id();
    let decision = RetentionEvaluator::evaluate(
        &policy(Some(1), None, None, Some(1), 1),
        &versions,
        now(),
        Some(just),
    );
    assert!(!deleted_ids(&decision).contains(&just));
    assert!(!deleted_ids(&decision).contains(&versions[0].id()));
}

#[test]
fn only_available_versions_are_considered() {
    let mut versions = daily(4, 100);
    versions[0].delete(DeletionReason::Manual, now()).unwrap();
    versions[1].mark_corrupt(now()).unwrap();
    let decision = RetentionEvaluator::evaluate(
        &policy(Some(1), None, None, None, 1),
        &versions,
        now(),
        None,
    );
    // Newest available is versions[2]; only versions[3] goes.
    assert_eq!(decision.delete, vec![(versions[3].id(), KEEP_RULES)]);
}

// --- Properties ----------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Case {
    versions: Vec<(i64, u64, bool, bool)>, // (minutes ago, size, pinned, available)
    keep_last: Option<u32>,
    keep_within: Option<u32>,
    gfs: Option<(u32, u32, u32, u32)>,
    max: Option<u64>,
    min_keep: u32,
    just_created: Option<prop::sample::Index>,
}

fn case() -> impl Strategy<Value = Case> {
    (
        prop::collection::vec(
            (
                0i64..(2 * 365 * 24 * 60),
                1u64..1_000,
                prop::bool::weighted(0.15),
                prop::bool::weighted(0.9),
            ),
            0..40,
        ),
        prop::option::of(1u32..10),
        prop::option::of(1u32..60),
        prop::option::of((0u32..5, 0u32..5, 0u32..5, 0u32..3)),
        prop::option::of(1u64..20_000),
        1u32..6,
        prop::option::of(any::<prop::sample::Index>()),
    )
        .prop_map(
            |(versions, keep_last, keep_within, gfs, max, min_keep, just_created)| Case {
                versions,
                keep_last,
                keep_within,
                gfs,
                max,
                min_keep,
                just_created,
            },
        )
}

fn build(case: &Case) -> (RetentionPolicy, Vec<BackupVersion>, Option<VersionId>) {
    let gfs = case.gfs.and_then(|(d, w, m, y)| Gfs::new(d, w, m, y).ok());
    let policy = policy(
        case.keep_last,
        case.keep_within,
        gfs,
        case.max,
        case.min_keep,
    );
    let versions: Vec<_> = case
        .versions
        .iter()
        .map(|&(ago, size, pinned, available)| {
            let mut v = version(now() - SignedDuration::from_mins(ago), size, pinned);
            if !available {
                v.mark_missing(now()).unwrap();
            }
            v
        })
        .collect();
    let just = case
        .just_created
        .as_ref()
        .filter(|_| !versions.is_empty())
        .map(|i| versions[i.index(versions.len())].id());
    (policy, versions, just)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn retention_properties(case in case()) {
        let (policy, versions, just) = build(&case);
        let decision = RetentionEvaluator::evaluate(&policy, &versions, now(), just);
        let deleted: HashSet<_> = deleted_ids(&decision).into_iter().collect();
        prop_assert_eq!(deleted.len(), decision.delete.len(), "no duplicates");

        let available: Vec<_> = versions.iter().filter(|v| v.status().is_available()).collect();

        // Only available versions are deleted.
        for id in &deleted {
            prop_assert!(available.iter().any(|v| v.id() == *id));
        }
        // Pinned versions are never deleted.
        for v in available.iter().filter(|v| v.is_pinned()) {
            prop_assert!(!deleted.contains(&v.id()));
        }
        // At least min_keep remain (or all of them if there are fewer).
        let remaining = available.len() - deleted.len();
        let min_keep = usize::try_from(policy.min_keep().get()).unwrap();
        prop_assert!(remaining >= min_keep.min(available.len()));
        // The newest version is never deleted.
        if let Some(newest) = available.iter().max_by_key(|v| (v.created_at(), v.id())) {
            prop_assert!(!deleted.contains(&newest.id()));
        }
        // The just-created version is never deleted.
        if let Some(just) = just {
            prop_assert!(!deleted.contains(&just));
        }
        // Without rules nothing is deleted.
        if !policy.may_delete() {
            prop_assert!(decision.delete.is_empty());
        }
        // Size accounting and the quota flag are consistent.
        let kept_size: ByteSize = available
            .iter()
            .filter(|v| !deleted.contains(&v.id()))
            .map(|v| v.stored_size())
            .sum();
        prop_assert_eq!(kept_size, decision.kept_size);
        match policy.max_total_size() {
            Some(max) => prop_assert_eq!(decision.quota_exceeded, kept_size > max),
            None => prop_assert!(!decision.quota_exceeded),
        }
    }
}

// --- GFS buckets in the time zone of the Mac -------------------------------------------------

fn gfs_daily(n: u32) -> RetentionPolicy {
    policy(None, None, Some(Gfs::new(n, 0, 0, 0).unwrap()), None, 1)
}

/// Days are those of the Mac, not UTC: 23:30Z is already tomorrow in Madrid.
#[test]
fn gfs_days_follow_the_local_time_zone() {
    let a = version(at(2026, 11, 24, 12, 0), 10, false);
    let b = version(at(2026, 11, 25, 23, 30), 10, false); // 26th 00:30 local
    let c = version(at(2026, 11, 26, 10, 0), 10, false);
    let versions = vec![a.clone(), b.clone(), c.clone()];
    let local = RetentionEvaluator::evaluate_in(&cet(), &gfs_daily(2), &versions, now(), None);
    assert_eq!(
        deleted_ids(&local),
        vec![b.id()],
        "b and c share the local day"
    );
    let utc = RetentionEvaluator::evaluate(&gfs_daily(2), &versions, now(), None);
    assert_eq!(deleted_ids(&utc), vec![a.id()]);
    let offset = TimeZone::fixed(Offset::from_seconds(3600).unwrap());
    let fixed = RetentionEvaluator::evaluate_in(&offset, &gfs_daily(2), &versions, now(), None);
    assert_eq!(deleted_ids(&fixed), vec![b.id()]);
}

/// Across the fall-back night (2026-10-25, CEST → CET) each version lands in its local day.
#[test]
fn gfs_days_across_a_dst_change() {
    let v1 = version(at(2026, 10, 24, 22, 10), 10, false); // 25th 00:10 CEST
    let v2 = version(at(2026, 10, 25, 10, 0), 10, false); // 25th 11:00 CET
    let v3 = version(at(2026, 10, 25, 23, 30), 10, false); // 26th 00:30 CET
    let versions = vec![v1.clone(), v2.clone(), v3.clone()];
    let now = at(2026, 10, 26, 12, 0);
    let local = RetentionEvaluator::evaluate_in(&cet(), &gfs_daily(2), &versions, now, None);
    assert_eq!(deleted_ids(&local), vec![v1.id()]);
    let utc = RetentionEvaluator::evaluate(&gfs_daily(2), &versions, now, None);
    assert_eq!(deleted_ids(&utc), vec![v2.id()]);
}

/// ISO weeks and months are local too: Sunday 23:30Z is Monday in Madrid.
#[test]
fn gfs_weeks_and_months_follow_the_local_time_zone() {
    let weekly = policy(None, None, Some(Gfs::new(0, 2, 0, 0).unwrap()), None, 1);
    let sun = version(at(2026, 11, 22, 12, 0), 10, false); // Sunday, week 47
    let late_sun = version(at(2026, 11, 22, 23, 30), 10, false); // Monday 00:30 local, week 48
    let mon = version(at(2026, 11, 23, 12, 0), 10, false); // Monday, week 48
    let versions = vec![sun.clone(), late_sun.clone(), mon.clone()];
    let local = RetentionEvaluator::evaluate_in(&cet(), &weekly, &versions, now(), None);
    assert_eq!(deleted_ids(&local), vec![late_sun.id()]);

    let monthly = policy(None, None, Some(Gfs::new(0, 0, 2, 0).unwrap()), None, 1);
    let oct = version(at(2026, 10, 30, 12, 0), 10, false);
    let late_oct = version(at(2026, 10, 31, 23, 30), 10, false); // 1 November local
    let nov = version(at(2026, 11, 2, 12, 0), 10, false);
    let versions = vec![oct.clone(), late_oct.clone(), nov.clone()];
    let local = RetentionEvaluator::evaluate_in(&cet(), &monthly, &versions, now(), None);
    assert_eq!(deleted_ids(&local), vec![late_oct.id()]);
}
