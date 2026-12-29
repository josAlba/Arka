//! The maximum space of a destination (SDD §6.11.3): which copies `FreeOldest` frees and
//! whether a new version fits.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use arka_time::Timestamp;

use super::SharedSpace;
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
    /// With a deduplicated repository: what is freed only counts once a compaction deletes
    /// it, so the application asks for one right away (ADR-013 §5).
    pub compact: bool,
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
///
/// With a deduplicated repository in the destination (the `*_shared` functions, ADR-013 §5)
/// the space is the **physical** space of the repository (counted once, garbage included)
/// plus the zip copies; freeing simulates the deletions one by one, oldest first, and each
/// frees only what becomes **exclusive** after the previous ones (a zip copy frees its
/// size). The safeguards are the same. Without a repository both ways agree.
#[derive(Debug, Clone, Copy, Default)]
pub struct DestinationQuotaEvaluator;

/// A copy that holds a file in the destination.
struct Held<'a> {
    version: &'a BackupVersion,
    size: ByteSize,
    available: bool,
    /// Its bytes are in the shared repository, not in its own file.
    shared: bool,
}

/// The space of a destination as the quota sees it.
struct Space<'a> {
    held: Vec<Held<'a>>,
    repository: Option<&'a dyn SharedSpace>,
}

impl Space<'_> {
    fn used(&self) -> ByteSize {
        let files: ByteSize = self.held.iter().filter(|h| !h.shared).map(|h| h.size).sum();
        files.saturating_add(
            self.repository
                .map_or(ByteSize::ZERO, SharedSpace::physical),
        )
    }
}

impl DestinationQuotaEvaluator {
    /// What the copies of Arka use in `destination`: the available and corrupt copies of the
    /// versions not deleted.
    #[must_use]
    pub fn usage(versions: &[BackupVersion], destination: DestinationId) -> ByteSize {
        Self::space(versions, destination, None).used()
    }

    /// [`Self::usage`] with the deduplicated repository of the destination: its physical
    /// space (garbage included) plus the zip copies.
    #[must_use]
    pub fn usage_shared(
        versions: &[BackupVersion],
        destination: DestinationId,
        repository: &dyn SharedSpace,
    ) -> ByteSize {
        Self::space(versions, destination, Some(repository)).used()
    }

    fn held<'a>(
        versions: &'a [BackupVersion],
        destination: DestinationId,
        repository: Option<&dyn SharedSpace>,
    ) -> Vec<Held<'a>> {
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
                    shared: v.format().is_dedup() && repository.is_some_and(|r| r.has_tree(v.id())),
                })
            })
            .collect()
    }

    fn space<'a>(
        versions: &'a [BackupVersion],
        destination: DestinationId,
        repository: Option<&'a dyn SharedSpace>,
    ) -> Space<'a> {
        Space {
            held: Self::held(versions, destination, repository),
            repository,
        }
    }

    /// The copies `FreeOldest` frees to get under the maximum.
    #[must_use]
    pub fn evaluate(
        quota: &DestinationQuota,
        versions: &[BackupVersion],
        destination: DestinationId,
        min_keep: &BTreeMap<PlanId, u32>,
    ) -> QuotaDecision {
        Self::evaluate_in(
            quota,
            &Self::space(versions, destination, None),
            destination,
            min_keep,
        )
    }

    /// [`Self::evaluate`] with the deduplicated repository of the destination.
    #[must_use]
    pub fn evaluate_shared(
        quota: &DestinationQuota,
        versions: &[BackupVersion],
        destination: DestinationId,
        min_keep: &BTreeMap<PlanId, u32>,
        repository: &dyn SharedSpace,
    ) -> QuotaDecision {
        let space = Self::space(versions, destination, Some(repository));
        Self::evaluate_in(quota, &space, destination, min_keep)
    }

    fn evaluate_in(
        quota: &DestinationQuota,
        space: &Space<'_>,
        destination: DestinationId,
        min_keep: &BTreeMap<PlanId, u32>,
    ) -> QuotaDecision {
        let mut decision =
            Self::free_to(quota.when_full(), quota.max(), space, destination, min_keep);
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
        let space = Self::space(versions, destination, None);
        Self::free_to(
            QuotaPolicy::FreeOldest,
            ByteSize::ZERO,
            &space,
            destination,
            min_keep,
        )
        .used_after
    }

    /// [`Self::floor`] with the deduplicated repository of the destination.
    #[must_use]
    pub fn floor_shared(
        versions: &[BackupVersion],
        destination: DestinationId,
        min_keep: &BTreeMap<PlanId, u32>,
        repository: &dyn SharedSpace,
    ) -> ByteSize {
        let space = Self::space(versions, destination, Some(repository));
        Self::free_to(
            QuotaPolicy::FreeOldest,
            ByteSize::ZERO,
            &space,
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
        let space = Self::space(versions, destination, None);
        Self::fits_in(quota, &space, destination, min_keep, incoming)
    }

    /// [`Self::fits`] with the deduplicated repository of the destination.
    #[must_use]
    pub fn fits_shared(
        quota: &DestinationQuota,
        versions: &[BackupVersion],
        destination: DestinationId,
        min_keep: &BTreeMap<PlanId, u32>,
        incoming: ByteSize,
        repository: &dyn SharedSpace,
    ) -> QuotaFit {
        let space = Self::space(versions, destination, Some(repository));
        Self::fits_in(quota, &space, destination, min_keep, incoming)
    }

    fn fits_in(
        quota: &DestinationQuota,
        space: &Space<'_>,
        destination: DestinationId,
        min_keep: &BTreeMap<PlanId, u32>,
        incoming: ByteSize,
    ) -> QuotaFit {
        let used = space.used();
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
            space,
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
        space: &Space<'_>,
        destination: DestinationId,
        min_keep: &BTreeMap<PlanId, u32>,
    ) -> QuotaDecision {
        let used = space.used();
        let mut decision = QuotaDecision {
            delete: Vec::new(),
            used,
            used_after: used,
            exceeded: false,
            compact: false,
        };
        if policy == QuotaPolicy::StopAndWarn || used <= target {
            return decision;
        }
        // The garbage of the repository goes with the compaction the quota asks for.
        let mut used_after = used;
        if let Some(garbage) = space.repository.map(SharedSpace::garbage)
            && !garbage.is_zero()
        {
            used_after = used_after.saturating_sub(garbage);
            decision.compact = true;
        }
        // Available copies of each plan, and its newest one.
        let mut count: HashMap<PlanId, u32> = HashMap::new();
        let mut newest: HashMap<PlanId, (Timestamp, VersionId)> = HashMap::new();
        for h in space.held.iter().filter(|h| h.available) {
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
        // A corrupt file is useless: it goes first, even when its version is the newest or
        // the only one left (it does not count as an available copy). Then the oldest ones.
        // Not a deduplicated one: a damaged pack spoils many trees at once, they are repaired
        // by writing its chunks again (SDD §10.8), and each frees next to nothing.
        let useless = |h: &Held<'_>| !h.available && !h.version.format().is_dedup();
        let mut order: Vec<&Held<'_>> = space.held.iter().collect();
        order.sort_by_key(|h| (!useless(h), h.version.created_at(), h.version.id()));
        // The deduplicated versions freed so far, and what they free together.
        let mut freed_shared: BTreeSet<VersionId> = BTreeSet::new();
        let mut exclusive = ByteSize::ZERO;
        for h in order {
            if used_after <= target {
                break;
            }
            let v = h.version;
            let plan = v.plan_id();
            let source_of_pending = (v
                .copy(destination)
                .is_some_and(crate::catalog::VersionCopy::is_primary)
                && v.has_pending_copies())
                || v.is_only_source(destination);
            if v.is_pinned() || source_of_pending {
                continue;
            }
            if !useless(h) {
                let keep = min_keep.get(&plan).copied().unwrap_or(1).max(1);
                let is_newest = newest.get(&plan).is_some_and(|n| n.1 == v.id());
                let left = count.get(&plan).copied().unwrap_or(0);
                if is_newest || left <= keep {
                    continue;
                }
                if h.available {
                    count.insert(plan, left - 1);
                }
            }
            // A deletion that frees nothing by itself is allowed: it may make the chunks of
            // another one exclusive.
            let frees = match space.repository.filter(|_| h.shared) {
                Some(repository) => {
                    freed_shared.insert(v.id());
                    let now_exclusive = repository.exclusive(&freed_shared);
                    let frees = now_exclusive.saturating_sub(exclusive);
                    exclusive = now_exclusive;
                    decision.compact = true;
                    frees
                }
                None => h.size,
            };
            decision.delete.push((v.id(), plan, frees));
            used_after = used_after.saturating_sub(frees);
        }
        decision.used_after = used_after;
        decision
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use arka_time::{SignedDuration, Timestamp};
    use proptest::prelude::*;

    use super::*;
    use crate::catalog::{ContentsSummary, NewVersion, RepositoryPath};
    use crate::shared::{RunId, ServerId, Sha256};
    use crate::tasks::{SourceKind, TargetRole};

    const GB: u64 = 1_000_000_000;

    fn base() -> Timestamp {
        arka_time::utc_at(2026, 1, 1, 3, 0, 0).unwrap()
    }

    fn version(plan: PlanId, i: i64, gb: u64, primary: bool, dest: DestinationId) -> BackupVersion {
        let created = base() + SignedDuration::from_hours(i);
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
                dedup: None,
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
    fn damaged_incremental_copies_are_not_freed_before_the_good_ones() {
        let (plan, dest) = (PlanId::new(), DestinationId::new());
        let mut versions: Vec<_> = (0..4).map(|i| dedup_version(plan, i, dest)).collect();
        for v in &mut versions[2..] {
            v.mark_copy_corrupt(dest, base()).unwrap();
        }
        // Nothing fits: whatever may go, goes. The damaged trees (repairable) are the newest
        // of the plan and only the rules of any other copy apply to them.
        let decision = DestinationQuotaEvaluator::free_to(
            QuotaPolicy::FreeOldest,
            ByteSize::ZERO,
            &DestinationQuotaEvaluator::space(&versions, dest, None),
            dest,
            &BTreeMap::from([(plan, 1)]),
        );
        assert_eq!(
            decision.delete.first().map(|d| d.0),
            Some(versions[0].id()),
            "the oldest first, damaged or not"
        );
    }

    #[test]
    fn a_corrupt_copy_is_freed_even_when_it_is_the_newest() {
        let dest = DestinationId::new();
        let plan = PlanId::new();
        let available = version(plan, 0, 10, false, dest);
        let mut corrupt = version(plan, 2, 10, false, dest);
        corrupt.mark_copy_corrupt(dest, base()).unwrap();
        corrupt.pull_events();
        let versions = vec![available.clone(), corrupt.clone()];
        // 20 GB held, 15 GB allowed: the corrupt copy frees its 10 GB although it is the
        // newest of its plan (it does not count as an available copy).
        let d = DestinationQuotaEvaluator::evaluate(
            &quota(15, QuotaPolicy::FreeOldest),
            &versions,
            dest,
            &BTreeMap::new(),
        );
        let freed: Vec<_> = d.delete.iter().map(|x| x.0).collect();
        assert_eq!(freed, vec![corrupt.id()]);
        assert_eq!(d.used_after, ByteSize::new(10 * GB));
        assert!(!d.exceeded);

        // Pinned, it stays and nothing else can go.
        corrupt.pin(base()).unwrap();
        corrupt.pull_events();
        let d = DestinationQuotaEvaluator::evaluate(
            &quota(15, QuotaPolicy::FreeOldest),
            &[available, corrupt],
            dest,
            &BTreeMap::new(),
        );
        assert!(d.delete.is_empty(), "{:?}", d.delete);
        assert!(d.exceeded);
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

    /// A deduplicated version of `plan` (the primary copy in `dest`).
    fn dedup_version(plan: PlanId, i: i64, dest: DestinationId) -> BackupVersion {
        let created = base() + SignedDuration::from_hours(i);
        let stats = crate::catalog::DedupStats::new(crate::catalog::DedupStatsParts {
            logical_bytes: ByteSize::new(100 * GB),
            new_raw_bytes: ByteSize::ZERO,
            new_stored_bytes: ByteSize::new(GB),
            reused_bytes: ByteSize::ZERO,
            files_read: 0,
            files_reused: 0,
            chunks_total: 0,
            chunks_new: 0,
            key: crate::shared::DedupKeyId::from_bytes([1; 8]),
            parent: None,
        })
        .unwrap();
        let mut v = BackupVersion::record_delivered(
            NewVersion {
                id: VersionId::from_uuid(uuid::Uuid::from_u128(1000 + i as u128)),
                plan,
                server: ServerId::from_uuid(uuid::Uuid::nil()),
                run: RunId::new(),
                kind: SourceKind::Files,
                created_at: created,
                file: RepositoryPath::new(format!("s/files-x/{i}.tree.zst")).unwrap(),
                original_size: ByteSize::ZERO,
                stored_size: ByteSize::ZERO,
                sha256: Sha256::new("b".repeat(64)).unwrap(),
                contents: ContentsSummary::Files {
                    files: 1,
                    directories: 0,
                    breakdown: vec![],
                },
                warnings: 0,
                dedup: Some(stats),
            },
            dest,
            (ByteSize::new(GB), Sha256::new("b".repeat(64)).unwrap()),
            created,
        );
        v.pull_events();
        v
    }

    fn chunk(n: u8) -> crate::shared::ChunkId {
        crate::shared::ChunkId::from_bytes([n; 32])
    }

    #[test]
    fn shared_chunks_free_only_what_becomes_exclusive() {
        use crate::services::{RepositorySpace, SharedSpace};
        let dest = DestinationId::new();
        let a = PlanId::new();
        let versions: Vec<_> = (0..3).map(|i| dedup_version(a, i, dest)).collect();
        let mut repo = RepositorySpace::new();
        // Chunk 1 (40 GB) is in every version; chunk 2 (10 GB) only in the oldest;
        // chunk 3 (5 GB) is garbage.
        for (n, gb) in [(1, 40), (2, 10), (3, 5)] {
            repo.add_chunk(chunk(n), ByteSize::new(gb * GB));
        }
        repo.add_tree(versions[0].id(), a, ByteSize::ZERO, [chunk(1), chunk(2)]);
        repo.add_tree(versions[1].id(), a, ByteSize::ZERO, [chunk(1)]);
        repo.add_tree(versions[2].id(), a, ByteSize::ZERO, [chunk(1)]);
        assert_eq!(
            DestinationQuotaEvaluator::usage_shared(&versions, dest, &repo),
            ByteSize::new(55 * GB)
        );
        let d = DestinationQuotaEvaluator::evaluate_shared(
            &quota(42, QuotaPolicy::FreeOldest),
            &versions,
            dest,
            &BTreeMap::new(),
            &repo,
        );
        // The garbage (5) and the oldest version (10) go; deleting the second frees nothing
        // and is not needed.
        assert!(d.compact);
        assert_eq!(
            d.delete,
            vec![(versions[0].id(), a, ByteSize::new(10 * GB))]
        );
        assert_eq!(d.used_after, ByteSize::new(40 * GB));
        assert!(!d.exceeded);
        // The sum of what is attributed would have been 50: never used as what frees.
        assert_eq!(repo.attributed(a), ByteSize::new(50 * GB));
        // Without the repository, the deduplicated copies count their new bytes.
        assert_eq!(
            DestinationQuotaEvaluator::usage(&versions, dest),
            ByteSize::new(3 * GB)
        );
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

    /// (plan, zip GB or `None` for a deduplicated version, chunks, pinned, pending).
    type SharedVersion = (u8, Option<u64>, Vec<u8>, bool, bool);

    #[derive(Debug, Clone)]
    struct SharedCase {
        versions: Vec<SharedVersion>,
        chunks: Vec<u64>,
        max_gb: u64,
        min_keep: (u32, u32),
        stop: bool,
    }

    fn shared_case() -> impl Strategy<Value = SharedCase> {
        (
            prop::collection::vec(
                (
                    0u8..2,
                    prop::option::of(1u64..10),
                    prop::collection::vec(0u8..8, 0..5),
                    any::<bool>(),
                    any::<bool>(),
                ),
                0..16,
            ),
            prop::collection::vec(1u64..20, 8),
            1u64..150,
            (1u32..4, 1u32..4),
            any::<bool>(),
        )
            .prop_map(|(versions, chunks, max_gb, min_keep, stop)| SharedCase {
                versions,
                chunks,
                max_gb,
                min_keep,
                stop,
            })
    }

    proptest! {
        /// With shared chunks the §6.11.3 safeguards hold, what is freed is exactly what
        /// the chosen versions hold exclusively (plus the garbage when it compacts), and
        /// `exceeded` says whether the result is over the maximum.
        #[test]
        fn shared_chunks_keep_the_safeguards(c in shared_case()) {
            use crate::services::{RepositorySpace, SharedSpace};
            let dest = DestinationId::new();
            let usb = DestinationId::new();
            let plans = [PlanId::new(), PlanId::new()];
            let mut repo = RepositorySpace::new();
            for (n, gb) in c.chunks.iter().enumerate() {
                repo.add_chunk(chunk(u8::try_from(n).unwrap()), ByteSize::new(gb * GB));
            }
            let mut versions = Vec::new();
            for (i, (plan, zip, chunks, pinned, pending)) in c.versions.iter().enumerate() {
                let plan = plans[usize::from(*plan)];
                let i = i64::try_from(i).unwrap();
                let mut v = match zip {
                    Some(gb) => version(plan, i, *gb, true, dest),
                    None => {
                        let v = dedup_version(plan, i, dest);
                        repo.add_tree(v.id(), plan, ByteSize::ZERO, chunks.iter().map(|n| chunk(*n)));
                        v
                    }
                };
                if *pinned { v.pin(base()).unwrap(); }
                if *pending { v.copy_pending(usb, TargetRole::Copy, base()).unwrap(); }
                versions.push(v);
            }
            let rules = BTreeMap::from([(plans[0], c.min_keep.0), (plans[1], c.min_keep.1)]);
            let policy = if c.stop { QuotaPolicy::StopAndWarn } else { QuotaPolicy::FreeOldest };
            let q = quota(c.max_gb, policy);
            let d = DestinationQuotaEvaluator::evaluate_shared(&q, &versions, dest, &rules, &repo);
            let freed: BTreeSet<VersionId> = d.delete.iter().map(|x| x.0).collect();
            if c.stop {
                prop_assert!(freed.is_empty());
                prop_assert!(!d.compact);
            }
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
                    prop_assert!(!v.has_pending_copies());
                }
            }
            // What is freed: the zip files, the exclusive space of the deduplicated
            // versions chosen together, and the garbage when it compacts.
            let shared: BTreeSet<VersionId> = versions
                .iter()
                .filter(|v| freed.contains(&v.id()) && repo.has_tree(v.id()))
                .map(BackupVersion::id)
                .collect();
            let zip_freed: ByteSize = versions
                .iter()
                .filter(|v| freed.contains(&v.id()) && !repo.has_tree(v.id()))
                .map(BackupVersion::stored_size)
                .sum();
            let garbage = if d.compact { repo.garbage() } else { ByteSize::ZERO };
            let expected = d
                .used
                .saturating_sub(garbage)
                .saturating_sub(zip_freed)
                .saturating_sub(repo.exclusive(&shared));
            prop_assert_eq!(d.used_after, expected);
            prop_assert_eq!(d.exceeded, d.used_after > q.max());
            if !shared.is_empty() { prop_assert!(d.compact); }
        }
    }
}
