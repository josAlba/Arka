//! Decides which versions retention deletes (SDD §7.2).

use arka_time::{SignedDuration, TimeZone, Timestamp};

use crate::catalog::{BackupVersion, DeletionReason, RetentionRule};
use crate::shared::{ByteSize, VersionId};
use crate::tasks::{Gfs, RetentionPolicy};

/// Result of a retention evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionDecision {
    /// Versions to delete with their reason, oldest first.
    pub delete: Vec<(VersionId, DeletionReason)>,
    /// `max_total_size` is still exceeded after deleting everything allowed
    /// (raise `RetentionQuotaExceeded`).
    pub quota_exceeded: bool,
    /// Total stored size of the available versions that remain.
    pub kept_size: ByteSize,
}

/// Pure retention policy evaluation. Only `Available` versions are considered; the others
/// are neither counted nor deleted.
///
/// Semantics (SDD §7.2):
/// 1. Without `keep_last`, `keep_within` or GFS rules no rule deletes anything.
/// 2. A version is kept if it is pinned, among the `keep_last` newest, younger than
///    `keep_within` days, or the newest of its day / ISO week / month / year within the GFS
///    quotas. Those buckets are calendar periods of a time zone: the Mac's in the app
///    ([`Self::evaluate_in`] with the system zone, the zone the scheduler fires in), UTC in
///    [`Self::evaluate`].
/// 3. The rest is deleted (`Retention{KeepRules}`), except that the newest ones are rescued
///    until at least `min_keep` remain.
/// 4. If the kept versions exceed `max_total_size`, the oldest unprotected ones are deleted
///    (`Retention{MaxTotalSize}`) without going below `min_keep`; if the quota still does not
///    fit, `quota_exceeded` is set. This step also applies when there are no keep rules.
/// 5. Pinned versions, the newest version and `just_created` are never deleted.
#[derive(Debug, Clone, Copy, Default)]
pub struct RetentionEvaluator;

impl RetentionEvaluator {
    /// [`Self::evaluate_in`] with GFS buckets in UTC.
    #[must_use]
    pub fn evaluate(
        policy: &RetentionPolicy,
        versions: &[BackupVersion],
        now: Timestamp,
        just_created: Option<VersionId>,
    ) -> RetentionDecision {
        Self::evaluate_in(&TimeZone::UTC, policy, versions, now, just_created)
    }

    /// Evaluates `policy` with the GFS days, ISO weeks, months and years of `tz`. It never
    /// reads the clock: `now` is a parameter.
    #[must_use]
    pub fn evaluate_in(
        tz: &TimeZone,
        policy: &RetentionPolicy,
        versions: &[BackupVersion],
        now: Timestamp,
        just_created: Option<VersionId>,
    ) -> RetentionDecision {
        let mut available: Vec<&BackupVersion> = versions
            .iter()
            .filter(|v| v.status().is_available())
            .collect();
        // Newest first; ties broken by id for determinism.
        available.sort_by(|a, b| {
            b.created_at()
                .cmp(&a.created_at())
                .then_with(|| b.id().cmp(&a.id()))
        });
        let n = available.len();
        let protected: Vec<bool> = available
            .iter()
            .enumerate()
            .map(|(i, v)| i == 0 || v.is_pinned() || Some(v.id()) == just_created)
            .collect();
        let min_keep = usize::try_from(policy.min_keep().get()).unwrap_or(usize::MAX);

        let mut keep = vec![true; n];
        let mut reason: Vec<Option<RetentionRule>> = vec![None; n];

        if policy.has_keep_rules() {
            keep.clone_from(&protected);
            if let Some(last) = policy.keep_last() {
                let last = usize::try_from(last.get()).unwrap_or(usize::MAX);
                keep.iter_mut().take(last).for_each(|k| *k = true);
            }
            if let Some(days) = policy.keep_within_days() {
                let window = SignedDuration::from_hours(i64::from(days.get()) * 24);
                for (i, v) in available.iter().enumerate() {
                    if now - v.created_at() < window {
                        keep[i] = true;
                    }
                }
            }
            if let Some(gfs) = policy.gfs() {
                apply_gfs(tz, gfs, &available, &mut keep);
            }
            // Safeguard: never fewer than `min_keep` (rescue the newest first).
            let required = min_keep.min(n);
            let mut kept = keep.iter().filter(|k| **k).count();
            for k in &mut keep {
                if kept >= required {
                    break;
                }
                if !*k {
                    *k = true;
                    kept += 1;
                }
            }
            for i in 0..n {
                if !keep[i] {
                    reason[i] = Some(RetentionRule::KeepRules);
                }
            }
        }

        let mut kept_size: ByteSize = available
            .iter()
            .zip(&keep)
            .filter(|(_, k)| **k)
            .map(|(v, _)| v.stored_size())
            .sum();
        let mut quota_exceeded = false;
        if let Some(max) = policy.max_total_size() {
            let mut kept = keep.iter().filter(|k| **k).count();
            for i in (0..n).rev() {
                if kept_size <= max || kept <= min_keep {
                    break;
                }
                if keep[i] && !protected[i] {
                    keep[i] = false;
                    reason[i] = Some(RetentionRule::MaxTotalSize);
                    kept_size = kept_size.saturating_sub(available[i].stored_size());
                    kept -= 1;
                }
            }
            quota_exceeded = kept_size > max;
        }

        let delete = (0..n)
            .rev()
            .filter_map(|i| {
                reason[i].map(|rule| (available[i].id(), DeletionReason::Retention { rule }))
            })
            .collect();
        RetentionDecision {
            delete,
            quota_exceeded,
            kept_size,
        }
    }
}

/// Keeps the newest version of each of the latest `quota` periods (calendar periods of `tz`),
/// for every GFS level.
fn apply_gfs(tz: &TimeZone, gfs: Gfs, newest_first: &[&BackupVersion], keep: &mut [bool]) {
    fn level<K: PartialEq>(
        quota: u32,
        newest_first: &[&BackupVersion],
        keep: &mut [bool],
        key: impl Fn(Timestamp) -> K,
    ) {
        let quota = usize::try_from(quota).unwrap_or(usize::MAX);
        let mut buckets = 0usize;
        let mut last: Option<K> = None;
        for (i, v) in newest_first.iter().enumerate() {
            if buckets >= quota {
                break;
            }
            let k = key(v.created_at());
            if last.as_ref() != Some(&k) {
                keep[i] = true;
                buckets += 1;
                last = Some(k);
            }
        }
    }
    let local = |t: Timestamp| t.to_zoned_datetime(tz.clone()).date();
    level(gfs.daily(), newest_first, keep, local);
    level(gfs.weekly(), newest_first, keep, |t| {
        let week = local(t).iso_week_date();
        (week.year(), week.week())
    });
    level(gfs.monthly(), newest_first, keep, |t| {
        let l = local(t);
        (l.year(), l.month())
    });
    level(gfs.yearly(), newest_first, keep, |t| local(t).year());
}
