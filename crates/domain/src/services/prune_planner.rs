//! `PrunePlanner` (ADR-013 §5, SDD §10.16): which packs of a deduplicated repository a
//! compaction deletes, which it rewrites and which it keeps.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, TimeDelta, Utc};

use crate::shared::{ByteSize, ChunkId, PackId};

/// A pack of the repository as the planner sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackInfo {
    pub id: PackId,
    /// Bytes of the pack file as stored.
    pub size: ByteSize,
    /// Its chunks and the bytes each takes stored.
    pub chunks: Vec<(ChunkId, ByteSize)>,
    /// A segment of the index names it. A pack without a segment is the rest of a write
    /// that was cut: it is deleted once older than the grace period.
    pub indexed: bool,
    /// When it was written (from the listing of the destination).
    pub written_at: DateTime<Utc>,
}

/// The thresholds of a compaction (SDD §10.16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PruneSettings {
    /// A pack with less than this percentage alive is rewritten: 50 in remote
    /// destinations, 80 in volumes.
    pub repack_below_percent: u8,
    /// A pack smaller than this is rewritten (8 MiB).
    pub small_pack: ByteSize,
    /// At most this many bytes rewritten by one compaction (`None`: no cap; zero: only
    /// delete). 2 GiB in remote destinations.
    pub max_rewrite: Option<ByteSize>,
    /// Packs without a segment younger than this are kept (24 h).
    pub orphan_grace: TimeDelta,
    /// Packs can be read and rewritten (the destination is in clear or unlocked).
    pub can_rewrite: bool,
}

impl PruneSettings {
    /// The defaults of a volume (`remote = false`) or of a remote destination.
    #[must_use]
    pub fn defaults(remote: bool) -> Self {
        Self {
            repack_below_percent: if remote { 50 } else { 80 },
            small_pack: ByteSize::from_mib(8),
            max_rewrite: remote.then(|| ByteSize::from_gib(2)),
            orphan_grace: TimeDelta::hours(24),
            can_rewrite: true,
        }
    }
}

/// What a compaction does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrunePlan {
    /// Indexed packs with nothing alive: deleted without reading them.
    pub delete: Vec<PackId>,
    /// Packs whose alive chunks are copied to new packs before deleting them.
    pub repack: Vec<PackId>,
    /// Packs without a segment, older than the grace period and holding nothing that is
    /// needed: deleted.
    pub orphans: Vec<PackId>,
    /// The alive chunks to copy from the packs to rewrite (each once, only those not kept
    /// in another pack).
    pub copy: Vec<ChunkId>,
    /// Alive chunks no indexed pack holds (lost): the compaction touches nothing that may
    /// hold them, and the verification reports them.
    pub missing: Vec<ChunkId>,
    /// Bytes of the packs deleted or rewritten, minus what is rewritten.
    pub bytes_freed: ByteSize,
    /// Bytes of the alive chunks copied to new packs.
    pub bytes_rewritten: ByteSize,
    /// Packs that should be rewritten but were not (cap reached, or the destination is
    /// locked): the space they could free.
    pub deferred_bytes: ByteSize,
}

/// Pure. Alive = any chunk named by any tree present in the destination. Never plans the
/// loss of an alive chunk: after the plan, every alive chunk held by an indexed pack is
/// still in a kept pack or in the chunks to copy. A small pack that is fully alive is only
/// rewritten together with another one (alone it would come out the same), so a second
/// pass right after a first one plans nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct PrunePlanner;

impl PrunePlanner {
    #[must_use]
    pub fn plan(
        packs: &[PackInfo],
        alive: &BTreeSet<ChunkId>,
        settings: &PruneSettings,
        now: DateTime<Utc>,
    ) -> PrunePlan {
        let mut plan = PrunePlan::default();
        let alive_in = |p: &PackInfo| -> ByteSize {
            p.chunks
                .iter()
                .filter(|(c, _)| alive.contains(c))
                .map(|(_, s)| *s)
                .sum()
        };
        // Where each alive chunk is held by an indexed pack.
        let mut holders: BTreeMap<ChunkId, Vec<usize>> = BTreeMap::new();
        for (i, pack) in packs.iter().enumerate().filter(|(_, p)| p.indexed) {
            for (chunk, _) in pack.chunks.iter().filter(|(c, _)| alive.contains(c)) {
                holders.entry(*chunk).or_default().push(i);
            }
        }
        plan.missing = alive
            .iter()
            .filter(|c| !holders.contains_key(c))
            .copied()
            .collect();
        let missing: BTreeSet<ChunkId> = plan.missing.iter().copied().collect();

        // Candidates to rewrite, the emptiest first (they free the most per byte copied).
        let mut candidates: Vec<(usize, ByteSize)> = Vec::new();
        // Small packs that are fully alive: rewriting one alone would give the same pack
        // again (a pass that never ends), so they are only merged with others.
        let mut small_full: Vec<(usize, ByteSize)> = Vec::new();
        let mut keep: BTreeSet<usize> = BTreeSet::new();
        for (i, pack) in packs.iter().enumerate() {
            if !pack.indexed {
                let old = now - pack.written_at >= settings.orphan_grace;
                let holds_missing = pack.chunks.iter().any(|(c, _)| missing.contains(c));
                if old && !holds_missing {
                    plan.orphans.push(pack.id);
                    plan.bytes_freed = plan.bytes_freed.saturating_add(pack.size);
                }
                continue;
            }
            let live = alive_in(pack);
            if live.is_zero() {
                plan.delete.push(pack.id);
                plan.bytes_freed = plan.bytes_freed.saturating_add(pack.size);
                continue;
            }
            let sparse = u128::from(live.bytes()) * 100
                < u128::from(pack.size.bytes()) * u128::from(settings.repack_below_percent);
            if sparse {
                candidates.push((i, live));
            } else if pack.size < settings.small_pack {
                small_full.push((i, live));
            } else {
                keep.insert(i);
            }
        }
        if candidates.len() + small_full.len() >= 2 {
            candidates.extend(small_full);
        } else {
            keep.extend(small_full.into_iter().map(|(i, _)| i));
        }
        candidates.sort_by_key(|(i, live)| {
            let size = packs[*i].size.bytes().max(1);
            (
                u128::from(live.bytes()) * 1_000_000 / u128::from(size),
                packs[*i].id,
            )
        });

        // The chunks a rewrite must copy: alive, and not in a pack that stays.
        let held_by_kept = |chunk: &ChunkId, keep: &BTreeSet<usize>| {
            holders
                .get(chunk)
                .is_some_and(|hs| hs.iter().any(|h| keep.contains(h)))
        };
        let mut copied: BTreeSet<ChunkId> = BTreeSet::new();
        let mut rewritten = ByteSize::ZERO;
        let cap = if settings.can_rewrite {
            settings.max_rewrite
        } else {
            Some(ByteSize::ZERO)
        };
        // A candidate that cannot be rewritten is kept; deciding them first lets a later
        // rewrite skip the chunks they keep.
        let mut chosen: Vec<usize> = Vec::new();
        for (i, _) in &candidates {
            let cost: ByteSize = packs[*i]
                .chunks
                .iter()
                .filter(|(c, _)| alive.contains(c))
                .map(|(_, s)| *s)
                .sum();
            let fits = cap.is_none_or(|cap| rewritten.saturating_add(cost) <= cap);
            if fits {
                chosen.push(*i);
                rewritten = rewritten.saturating_add(cost);
            } else {
                keep.insert(*i);
                plan.deferred_bytes = plan
                    .deferred_bytes
                    .saturating_add(packs[*i].size.saturating_sub(cost));
            }
        }
        rewritten = ByteSize::ZERO;
        for i in chosen {
            let pack = &packs[i];
            for (chunk, size) in pack.chunks.iter().filter(|(c, _)| alive.contains(c)) {
                if !held_by_kept(chunk, &keep) && copied.insert(*chunk) {
                    plan.copy.push(*chunk);
                    rewritten = rewritten.saturating_add(*size);
                }
            }
            plan.repack.push(pack.id);
            plan.bytes_freed = plan.bytes_freed.saturating_add(pack.size);
        }
        plan.bytes_rewritten = rewritten;
        plan.bytes_freed = plan.bytes_freed.saturating_sub(rewritten);
        plan
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use proptest::prelude::*;

    use super::*;

    const MIB: u64 = 1024 * 1024;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 3, 0, 0).unwrap()
    }

    fn chunk(n: u8) -> ChunkId {
        ChunkId::from_bytes([n; 32])
    }

    fn pack(n: u8, chunks: &[(u8, u64)], indexed: bool, age_h: i64) -> PackInfo {
        let chunks: Vec<(ChunkId, ByteSize)> = chunks
            .iter()
            .map(|(c, mib)| (chunk(*c), ByteSize::new(mib * MIB)))
            .collect();
        PackInfo {
            id: PackId::from_bytes([n; 32]),
            size: chunks.iter().map(|(_, s)| *s).sum(),
            chunks,
            indexed,
            written_at: now() - TimeDelta::hours(age_h),
        }
    }

    #[test]
    fn a_small_full_pack_alone_is_kept_and_small_ones_merge() {
        let alive: BTreeSet<ChunkId> = [chunk(1), chunk(2), chunk(3)].into_iter().collect();
        let settings = PruneSettings::defaults(false);
        // Alone, rewriting it would give the same pack: the second pass would never end.
        let one = [pack(1, &[(1, 1), (2, 1)], true, 48)];
        let plan = PrunePlanner::plan(&one, &alive, &settings, now());
        assert!(plan.repack.is_empty() && plan.copy.is_empty(), "{plan:?}");
        // Two of them merge into one.
        let two = [
            pack(1, &[(1, 1), (2, 1)], true, 48),
            pack(2, &[(3, 1)], true, 48),
        ];
        let plan = PrunePlanner::plan(&two, &alive, &settings, now());
        assert_eq!(plan.repack.len(), 2);
        assert_eq!(plan.copy.len(), 3);
    }

    #[test]
    fn deletes_dead_packs_rewrites_sparse_ones_and_keeps_full_ones() {
        let packs = vec![
            pack(1, &[(1, 16), (2, 16)], true, 100), // dead
            pack(2, &[(3, 4), (4, 28)], true, 100),  // 12 % alive: rewrite
            pack(3, &[(5, 16), (6, 16)], true, 100), // full: keep
            pack(4, &[(7, 32)], false, 30),          // orphan, old: delete
            pack(5, &[(8, 32)], false, 2),           // orphan, recent: keep
        ];
        let alive = BTreeSet::from([chunk(3), chunk(5), chunk(6)]);
        let plan = PrunePlanner::plan(&packs, &alive, &PruneSettings::defaults(true), now());
        assert_eq!(plan.delete, vec![packs[0].id]);
        assert_eq!(plan.repack, vec![packs[1].id]);
        assert_eq!(plan.orphans, vec![packs[3].id]);
        assert_eq!(plan.copy, vec![chunk(3)]);
        assert_eq!(plan.bytes_rewritten, ByteSize::new(4 * MIB));
        assert_eq!(plan.bytes_freed, ByteSize::new((32 + 32 + 32 - 4) * MIB));
        assert!(plan.missing.is_empty());
    }

    #[test]
    fn a_locked_destination_only_deletes_and_the_cap_defers() {
        let packs = vec![
            pack(1, &[(1, 32)], true, 100),
            pack(2, &[(3, 4), (4, 28)], true, 100),
        ];
        let alive = BTreeSet::from([chunk(3)]);
        let locked = PruneSettings {
            can_rewrite: false,
            ..PruneSettings::defaults(true)
        };
        let plan = PrunePlanner::plan(&packs, &alive, &locked, now());
        assert_eq!(plan.delete, vec![packs[0].id]);
        assert!(plan.repack.is_empty());
        assert_eq!(plan.deferred_bytes, ByteSize::new(28 * MIB));
        let capped = PruneSettings {
            max_rewrite: Some(ByteSize::new(MIB)),
            ..PruneSettings::defaults(true)
        };
        assert!(
            PrunePlanner::plan(&packs, &alive, &capped, now())
                .repack
                .is_empty()
        );
    }

    #[test]
    fn a_chunk_kept_elsewhere_is_not_copied_and_a_missing_one_is_protected() {
        let packs = vec![
            pack(1, &[(1, 2), (2, 30)], true, 100), // rewrite; chunk 1 is also in pack 2
            pack(2, &[(1, 2), (3, 30)], true, 100), // full
            pack(3, &[(9, 32)], false, 100),        // orphan holding a missing chunk
        ];
        let alive = BTreeSet::from([chunk(1), chunk(3), chunk(9)]);
        let plan = PrunePlanner::plan(&packs, &alive, &PruneSettings::defaults(false), now());
        assert_eq!(plan.repack, vec![packs[0].id]);
        assert!(plan.copy.is_empty());
        assert_eq!(plan.missing, vec![chunk(9)]);
        assert!(plan.orphans.is_empty());
    }

    /// (chunks with their MiB, indexed, age in hours).
    type CasePack = (Vec<(u8, u64)>, bool, i64);

    #[derive(Debug, Clone)]
    struct Case {
        packs: Vec<CasePack>,
        alive: Vec<u8>,
        max_rewrite: Option<u64>,
        percent: u8,
        can_rewrite: bool,
    }

    fn case() -> impl Strategy<Value = Case> {
        (
            prop::collection::vec(
                (
                    prop::collection::vec((0u8..16, 1u64..12), 1..5),
                    any::<bool>(),
                    0i64..48,
                ),
                0..8,
            ),
            prop::collection::vec(0u8..16, 0..10),
            prop::option::of(0u64..40),
            1u8..100,
            any::<bool>(),
        )
            .prop_map(|(packs, alive, max_rewrite, percent, can_rewrite)| Case {
                packs,
                alive,
                max_rewrite,
                percent,
                can_rewrite,
            })
    }

    proptest! {
        /// No alive chunk is planned away: every alive chunk an indexed pack held before is
        /// in a pack that stays or among the chunks copied by the rewrite; and nothing
        /// that only an unindexed pack holds is deleted.
        #[test]
        fn never_marks_an_alive_chunk_as_garbage(c in case()) {
            let packs: Vec<PackInfo> = c
                .packs
                .iter()
                .enumerate()
                .map(|(i, (chunks, indexed, age))| {
                    pack(u8::try_from(i).unwrap(), chunks, *indexed, *age)
                })
                .collect();
            let alive: BTreeSet<ChunkId> = c.alive.iter().map(|n| chunk(*n)).collect();
            let settings = PruneSettings {
                repack_below_percent: c.percent,
                small_pack: ByteSize::new(8 * MIB),
                max_rewrite: c.max_rewrite.map(|m| ByteSize::new(m * MIB)),
                orphan_grace: TimeDelta::hours(24),
                can_rewrite: c.can_rewrite,
            };
            let plan = PrunePlanner::plan(&packs, &alive, &settings, now());
            let gone: BTreeSet<PackId> = plan
                .delete
                .iter()
                .chain(&plan.repack)
                .chain(&plan.orphans)
                .copied()
                .collect();
            let copied: BTreeSet<ChunkId> = plan.copy.iter().copied().collect();
            for chunk in &alive {
                let before: Vec<&PackInfo> = packs
                    .iter()
                    .filter(|p| p.chunks.iter().any(|(c, _)| c == chunk))
                    .collect();
                let indexed_before = before.iter().any(|p| p.indexed);
                let indexed_after = before.iter().any(|p| p.indexed && !gone.contains(&p.id));
                if indexed_before {
                    prop_assert!(indexed_after || copied.contains(chunk));
                } else {
                    // Only unindexed packs hold it (or none): none of them goes.
                    prop_assert!(before.iter().all(|p| !gone.contains(&p.id)));
                }
            }
            if !c.can_rewrite {
                prop_assert!(plan.repack.is_empty());
            }
            if let Some(max) = settings.max_rewrite.filter(|_| c.can_rewrite) {
                prop_assert!(plan.bytes_rewritten <= max);
            }
        }
    }
}
