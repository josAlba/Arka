//! The maximum space of a destination (SDD §6.11.3): which copies `FreeOldest` frees and
//! whether a new version fits.

use std::collections::{BTreeMap, HashMap};

use crate::catalog::{BackupVersion, CopyState};
use crate::shared::{ByteSize, DestinationId, PlanId, VersionId};
use crate::storage::{DestinationQuota, QuotaPolicy};

/// What the quota decided for a destination.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuotaDecision {
    /// The copies to free (oldest first) and the bytes of each.
    pub delete: Vec<(VersionId, PlanId, ByteSize)>,
    /// What the copies of Arka use now.
    pub used: ByteSize,
    /// What they would use after freeing.
    pub used_after: ByteSize,
    /// Still over the maximum after freeing everything the safeguards allow
    /// (`DestinationQuotaExceeded`).
    pub exceeded: bool,
}

/// Whether a new version of `incoming` bytes fits in the quota.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaFit {
    /// It fits in what is left.
    Fits,
    /// It fits once `FreeOldest` frees `free` bytes after storing it.
    FitsAfterFreeing { free: ByteSize },
    /// It does not fit: `left` is what is left (or could be freed) and `needed` the size.
    DoesNotFit { needed: ByteSize, left: ByteSize },
}

impl QuotaFit {
    #[must_use]
    pub const fn fits(self) -> bool {
        !matches!(self, Self::DoesNotFit { .. })
    }
}

/// Pure. Applies the maximum space of one destination to the copies of **every** plan in
/// it (`min_keep` = the `min_keep` of the retention of each plan in that destination; plans
/// not listed keep at least one copy). Never frees: a pinned version, the newest available
/// copy of a plan, a copy that would leave its plan under its `min_keep` there, nor the copy
/// of the primary while other copies of the version are pending (SDD §7.4). With
/// `StopAndWarn` it never frees anything.
#[derive(Debug, Clone, Copy, Default)]
pub struct DestinationQuotaEvaluator;

/// A copy that holds a file in the destination.
struct Held<'a> {
    version: &'a BackupVersion,
    size: ByteSize,
    available: bool,
}

impl DestinationQuotaEvaluator {
    /// What the copies of Arka use in `destination`: the available and corrupt copies of the
    /// versions not deleted.
    #[must_use]
    pub fn usage(versions: &[BackupVersion], destination: DestinationId) -> ByteSize {
        Self::held(versions, destination)
            .iter()
            .map(|h| h.size)
            .sum()
    }

    fn held(versions: &[BackupVersion], destination: DestinationId) -> Vec<Held<'_>> {
        versions
            .iter()
            .filter(|v| !v.status().is_deleted())
            .filter_map(|v| {
                let copy = v.copy(destination)?;
                let available = match copy.state() {
                    CopyState::Available => true,
                    CopyState::Corrupt => false,
                    _ => return None,
                };
                Some(Held {
                    version: v,
                    size: copy.stored_size().unwrap_or_else(|| v.stored_size()),
                    available,
                })
            })
            .collect()
    }

    /// The copies `FreeOldest` frees to get under the maximum.
    #[must_use]
    pub fn evaluate(
        quota: &DestinationQuota,
        versions: &[BackupVersion],
        destination: DestinationId,
        min_keep: &BTreeMap<PlanId, u32>,
    ) -> QuotaDecision {
        let target = quota.max();
        let mut decision =
            Self::free_to(quota.when_full(), target, versions, destination, min_keep);
        decision.exceeded = decision.used_after > quota.max();
        decision
    }

    /// What the copies would use once `FreeOldest` freed everything the safeguards allow
    /// (the room a maximum can really give, SDD §10.9).
    #[must_use]
    pub fn floor(
        versions: &[BackupVersion],
        destination: DestinationId,
        min_keep: &BTreeMap<PlanId, u32>,
    ) -> ByteSize {
        Self::free_to(
            QuotaPolicy::FreeOldest,
            ByteSize::ZERO,
            versions,
            destination,
            min_keep,
        )
        .used_after
    }

    /// Whether a new version of `incoming` bytes fits (the `Preparing` check of the primary
    /// and the check of a copy with `StopAndWarn`).
    #[must_use]
    pub fn fits(
        quota: &DestinationQuota,
        versions: &[BackupVersion],
        destination: DestinationId,
        min_keep: &BTreeMap<PlanId, u32>,
        incoming: ByteSize,
    ) -> QuotaFit {
        let used = Self::usage(versions, destination);
        if used.saturating_add(incoming) <= quota.max() {
            return QuotaFit::Fits;
        }
        if incoming > quota.max() || quota.when_full() == QuotaPolicy::StopAndWarn {
            return QuotaFit::DoesNotFit {
                needed: incoming,
                left: quota.left(used),
            };
        }
        let target = quota.max().saturating_sub(incoming);
        let decision = Self::free_to(
            QuotaPolicy::FreeOldest,
            target,
            versions,
            destination,
            min_keep,
        );
        if decision.used_after <= target {
            QuotaFit::FitsAfterFreeing {
                free: used.saturating_sub(decision.used_after),
            }
        } else {
            QuotaFit::DoesNotFit {
                needed: incoming,
                left: quota.max().saturating_sub(decision.used_after),
            }
        }
    }

    fn free_to(
        policy: QuotaPolicy,
        target: ByteSize,
        versions: &[BackupVersion],
        destination: DestinationId,
        min_keep: &BTreeMap<PlanId, u32>,
    ) -> QuotaDecision {
        let mut held = Self::held(versions, destination);
        let used: ByteSize = held.iter().map(|h| h.size).sum();
        let mut decision = QuotaDecision {
            delete: Vec::new(),
            used,
            used_after: used,
            exceeded: false,
        };
        if policy == QuotaPolicy::StopAndWarn || used <= target {
            return decision;
        }
        // Available copies of each plan, and its newest one.
        let mut count: HashMap<PlanId, u32> = HashMap::new();
        let mut newest: HashMap<PlanId, (chrono::DateTime<chrono::Utc>, VersionId)> =
            HashMap::new();
        for h in held.iter().filter(|h| h.available) {
            let plan = h.version.plan_id();
            *count.entry(plan).or_default() += 1;
            let key = (h.version.created_at(), h.version.id());
            newest
                .entry(plan)
                .and_modify(|n| {
                    if key > *n {
                        *n = key;
                    }
                })
                .or_insert(key);
        }
        held.sort_by_key(|h| (h.version.created_at(), h.version.id()));
        let mut used_after = used;
        for h in held.iter().filter(|h| h.available) {
            if used_after <= target {
                break;
            }
            let v = h.version;
            let plan = v.plan_id();
            let keep = min_keep.get(&plan).copied().unwrap_or(1).max(1);
            let is_newest = newest.get(&plan).is_some_and(|n| n.1 == v.id());
            let left = count.get(&plan).copied().unwrap_or(0);
            let source_of_pending = v
                .copy(destination)
                .is_some_and(crate::catalog::VersionCopy::is_primary)
                && v.has_pending_copies();
            if v.is_pinned() || is_newest || left <= keep || source_of_pending {
                continue;
            }
            decision.delete.push((v.id(), plan, h.size));
            used_after = used_after.saturating_sub(h.size);
            count.insert(plan, left - 1);
        }
        decision.used_after = used_after;
        decision
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use chrono::{DateTime, TimeDelta, TimeZone, Utc};
    use proptest::prelude::*;

    use super::*;
    use crate::catalog::{ContentsSummary, NewVersion, RepositoryPath};
    use crate::shared::{RunId, ServerId, Sha256};
    use crate::tasks::{SourceKind, TargetRole};

    const GB: u64 = 1_000_000_000;

    fn base() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, 3, 0, 0).unwrap()
    }

    fn version(plan: PlanId, i: i64, gb: u64, primary: bool, dest: DestinationId) -> BackupVersion {
        let created = base() + TimeDelta::hours(i);
        let other = DestinationId::from_uuid(uuid::Uuid::from_u128(7));
        let mut v = BackupVersion::record_delivered(
            NewVersion {
                id: VersionId::new(),
                plan,
                server: ServerId::from_uuid(uuid::Uuid::nil()),
                run: RunId::new(),
                kind: SourceKind::Files,
                created_at: created,
                file: RepositoryPath::new(format!("s/files-x/{i}.zip")).unwrap(),
                original_size: ByteSize::new(gb * GB),
                stored_size: ByteSize::new(gb * GB),
                sha256: Sha256::new("a".repeat(64)).unwrap(),
                contents: ContentsSummary::Files {
                    files: 1,
                    directories: 0,
                    breakdown: vec![],
                },
                warnings: 0,
            },
            if primary { dest } else { other },
            (ByteSize::new(gb * GB), Sha256::new("a".repeat(64)).unwrap()),
            created,
        );
        if !primary {
            v.copy_stored(
                dest,
                TargetRole::Copy,
                (ByteSize::new(gb * GB), Sha256::new("a".repeat(64)).unwrap()),
                created,
            )
            .unwrap();
        }
        v.pull_events();
        v
    }

    fn quota(gb: u64, policy: QuotaPolicy) -> DestinationQuota {
        DestinationQuota::new(ByteSize::new(gb * GB), policy, 90).unwrap()
    }

    #[test]
    fn frees_the_oldest_copies_of_any_plan() {
        let dest = DestinationId::new();
        let (a, b) = (PlanId::new(), PlanId::new());
        let versions = vec![
            version(a, 0, 10, false, dest),
            version(b, 1, 10, false, dest),
            version(a, 2, 10, false, dest),
            version(b, 3, 10, false, dest),
            version(a, 4, 10, false, dest),
        ];
        let d = DestinationQuotaEvaluator::evaluate(
            &quota(30, QuotaPolicy::FreeOldest),
            &versions,
            dest,
            &BTreeMap::new(),
        );
        assert_eq!(d.used, ByteSize::new(50 * GB));
        let freed: Vec<_> = d.delete.iter().map(|x| x.0).collect();
        assert_eq!(freed, vec![versions[0].id(), versions[1].id()]);
        assert_eq!(d.used_after, ByteSize::new(30 * GB));
        assert!(!d.exceeded);
    }

    #[test]
    fn stop_and_warn_never_frees_and_refuses_what_does_not_fit() {
        let dest = DestinationId::new();
        let a = PlanId::new();
        let versions: Vec<_> = (0..4).map(|i| version(a, i, 10, true, dest)).collect();
        let q = quota(35, QuotaPolicy::StopAndWarn);
        let d = DestinationQuotaEvaluator::evaluate(&q, &versions, dest, &BTreeMap::new());
        assert!(d.delete.is_empty());
        assert!(d.exceeded);
        let fit = DestinationQuotaEvaluator::fits(
            &q,
            &versions,
            dest,
            &BTreeMap::new(),
            ByteSize::new(10 * GB),
        );
        assert_eq!(
            fit,
            QuotaFit::DoesNotFit {
                needed: ByteSize::new(10 * GB),
                left: ByteSize::ZERO
            }
        );
    }

    #[test]
    fn free_oldest_fits_after_freeing_unless_everything_is_protected() {
        let dest = DestinationId::new();
        let a = PlanId::new();
        let mut versions: Vec<_> = (0..4).map(|i| version(a, i, 10, true, dest)).collect();
        let q = quota(40, QuotaPolicy::FreeOldest);
        let fit = DestinationQuotaEvaluator::fits(
            &q,
            &versions,
            dest,
            &BTreeMap::new(),
            ByteSize::new(10 * GB),
        );
        assert_eq!(
            fit,
            QuotaFit::FitsAfterFreeing {
                free: ByteSize::new(10 * GB)
            }
        );
        for v in &mut versions {
            v.pin(base()).unwrap();
        }
        let fit = DestinationQuotaEvaluator::fits(
            &q,
            &versions,
            dest,
            &BTreeMap::new(),
            ByteSize::new(10 * GB),
        );
        assert!(!fit.fits());
    }

    #[test]
    fn keeps_min_keep_and_the_source_of_pending_copies() {
        let dest = DestinationId::new();
        let usb = DestinationId::new();
        let a = PlanId::new();
        let mut versions: Vec<_> = (0..4).map(|i| version(a, i, 10, true, dest)).collect();
        versions[0]
            .copy_pending(usb, TargetRole::Copy, base())
            .unwrap();
        let rules = BTreeMap::from([(a, 3)]);
        let d = DestinationQuotaEvaluator::evaluate(
            &quota(10, QuotaPolicy::FreeOldest),
            &versions,
            dest,
            &rules,
        );
        // [0] is the source of a pending copy; only [1] can go before reaching min_keep 3.
        assert_eq!(
            d.delete.iter().map(|x| x.0).collect::<Vec<_>>(),
            vec![versions[1].id()]
        );
        assert!(d.exceeded);
    }

    #[derive(Debug, Clone)]
    struct Case {
        sizes: Vec<(u8, u64, bool, bool, bool)>, // (plan, gb, pinned, primary, pending)
        max_gb: u64,
        min_keep: (u32, u32),
        stop: bool,
    }

    fn case() -> impl Strategy<Value = Case> {
        (
            prop::collection::vec(
                (
                    0u8..2,
                    1u64..20,
                    any::<bool>(),
                    any::<bool>(),
                    any::<bool>(),
                ),
                0..24,
            ),
            1u64..200,
            (1u32..4, 1u32..4),
            any::<bool>(),
        )
            .prop_map(|(sizes, max_gb, min_keep, stop)| Case {
                sizes,
                max_gb,
                min_keep,
                stop,
            })
    }

    proptest! {
        #[test]
        fn safeguards_always_hold(c in case()) {
            let dest = DestinationId::new();
            let usb = DestinationId::new();
            let plans = [PlanId::new(), PlanId::new()];
            let mut versions = Vec::new();
            for (i, (plan, gb, pinned, primary, pending)) in c.sizes.iter().enumerate() {
                let mut v = version(plans[usize::from(*plan)], i64::try_from(i).unwrap(), *gb, *primary, dest);
                if *pinned { v.pin(base()).unwrap(); }
                if *pending { v.copy_pending(usb, TargetRole::Copy, base()).unwrap(); }
                versions.push(v);
            }
            let rules = BTreeMap::from([(plans[0], c.min_keep.0), (plans[1], c.min_keep.1)]);
            let policy = if c.stop { QuotaPolicy::StopAndWarn } else { QuotaPolicy::FreeOldest };
            let q = quota(c.max_gb, policy);
            let d = DestinationQuotaEvaluator::evaluate(&q, &versions, dest, &rules);
            let freed: BTreeSet<VersionId> = d.delete.iter().map(|x| x.0).collect();
            if c.stop { prop_assert!(freed.is_empty()); }
            for (pi, plan) in plans.iter().enumerate() {
                let own: Vec<&BackupVersion> = versions.iter().filter(|v| v.plan_id() == *plan).collect();
                if own.is_empty() { continue; }
                let newest = own.iter().max_by_key(|v| (v.created_at(), v.id())).unwrap();
                prop_assert!(!freed.contains(&newest.id()));
                let left = own.iter().filter(|v| !freed.contains(&v.id())).count();
                let keep = if pi == 0 { c.min_keep.0 } else { c.min_keep.1 } as usize;
                prop_assert!(left >= keep.min(own.len()));
            }
            for v in &versions {
                if freed.contains(&v.id()) {
                    prop_assert!(!v.is_pinned());
                    let primary = v.copy(dest).unwrap().is_primary();
                    prop_assert!(!(primary && v.has_pending_copies()));
                }
            }
            let after: ByteSize = versions.iter().filter(|v| !freed.contains(&v.id())).map(|v| v.stored_size()).sum();
            prop_assert_eq!(after, d.used_after);
            if !freed.is_empty() || d.used <= q.max() {
                prop_assert!(d.used_after <= q.max() || d.exceeded);
            }
            prop_assert_eq!(d.exceeded, d.used_after > q.max());
        }
    }
}
