//! `SharedSpace` (ADR-013 §5, SDD §7.5): the space of a deduplicated repository, where
//! chunks are shared by versions and plans.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::shared::{ByteSize, ChunkId, PlanId, VersionId};

/// The space of the deduplicated repository of one destination.
///
/// - **physical**: every chunk once, plus the trees;
/// - **garbage**: the chunks no tree uses (freed by the next compaction);
/// - **attributed** to a plan: each chunk it uses divided by the number of plans that use
///   it, plus its trees. The plans add up to the physical space minus the garbage;
/// - **exclusive** of a set of versions: what deleting them (and compacting) would free.
pub trait SharedSpace {
    fn physical(&self) -> ByteSize;
    fn garbage(&self) -> ByteSize;
    fn attributed(&self, plan: PlanId) -> ByteSize;
    /// What deleting every version of `versions` would free. Versions that are not trees
    /// of this repository (zip versions) free nothing here.
    fn exclusive(&self, versions: &BTreeSet<VersionId>) -> ByteSize;
    /// Whether the version is a tree of this repository.
    fn has_tree(&self, version: VersionId) -> bool;
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Tree {
    plan: PlanId,
    size: ByteSize,
    chunks: BTreeSet<ChunkId>,
}

/// A pure [`SharedSpace`] built from the chunks of the repository (with the size each one
/// takes stored, its share of its pack overhead included) and the trees present in it.
/// A tree may be of a version the registry does not know (another Arka, a pending
/// `RebuildCatalog`): it counts, and is never freed. A chunk a tree names but that is not in
/// the repository (lost) takes no space.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositorySpace {
    chunks: BTreeMap<ChunkId, ByteSize>,
    trees: BTreeMap<VersionId, Tree>,
    /// How many trees use each chunk.
    refs: HashMap<ChunkId, u32>,
}

impl RepositorySpace {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A chunk and the bytes it takes stored. Adding it twice keeps the last size (the
    /// index may list a chunk in two packs: it counts once).
    pub fn add_chunk(&mut self, chunk: ChunkId, stored: ByteSize) {
        self.chunks.insert(chunk, stored);
    }

    /// The tree of `version` (of `plan`), of `size` bytes, naming these chunks. Adding the
    /// same version again replaces it.
    pub fn add_tree(
        &mut self,
        version: VersionId,
        plan: PlanId,
        size: ByteSize,
        chunks: impl IntoIterator<Item = ChunkId>,
    ) {
        if let Some(old) = self.trees.remove(&version) {
            self.unref(&old.chunks);
        }
        let chunks: BTreeSet<ChunkId> = chunks.into_iter().collect();
        for chunk in &chunks {
            *self.refs.entry(*chunk).or_default() += 1;
        }
        self.trees.insert(version, Tree { plan, size, chunks });
    }

    fn unref(&mut self, chunks: &BTreeSet<ChunkId>) {
        for chunk in chunks {
            if let Some(n) = self.refs.get_mut(chunk) {
                *n -= 1;
                if *n == 0 {
                    self.refs.remove(chunk);
                }
            }
        }
    }

    fn chunk_size(&self, chunk: &ChunkId) -> ByteSize {
        self.chunks.get(chunk).copied().unwrap_or(ByteSize::ZERO)
    }

    /// The plans that use each chunk, sorted.
    fn plans_by_chunk(&self) -> HashMap<ChunkId, BTreeSet<PlanId>> {
        let mut out: HashMap<ChunkId, BTreeSet<PlanId>> = HashMap::new();
        for tree in self.trees.values() {
            for chunk in &tree.chunks {
                out.entry(*chunk).or_default().insert(tree.plan);
            }
        }
        out
    }
}

impl SharedSpace for RepositorySpace {
    fn physical(&self) -> ByteSize {
        let chunks: ByteSize = self.chunks.values().copied().sum();
        let trees: ByteSize = self.trees.values().map(|t| t.size).sum();
        chunks.saturating_add(trees)
    }

    fn garbage(&self) -> ByteSize {
        self.chunks
            .iter()
            .filter(|(id, _)| !self.refs.contains_key(id))
            .map(|(_, size)| *size)
            .sum()
    }

    /// The share of each chunk is exact: `size / n` for each of its `n` plans, and the
    /// remainder goes one byte each to the first plans by id, so the plans add up to the
    /// physical space minus the garbage.
    fn attributed(&self, plan: PlanId) -> ByteSize {
        let mut bytes: u64 = self
            .trees
            .values()
            .filter(|t| t.plan == plan)
            .map(|t| t.size.bytes())
            .sum();
        for (chunk, plans) in self.plans_by_chunk() {
            let Some(rank) = plans.iter().position(|p| *p == plan) else {
                continue;
            };
            let size = self.chunk_size(&chunk).bytes();
            let n = plans.len() as u64;
            bytes += size / n + u64::from((rank as u64) < size % n);
        }
        ByteSize::new(bytes)
    }

    fn exclusive(&self, versions: &BTreeSet<VersionId>) -> ByteSize {
        let mut uses: HashMap<ChunkId, u32> = HashMap::new();
        let mut trees = ByteSize::ZERO;
        for tree in versions.iter().filter_map(|v| self.trees.get(v)) {
            trees = trees.saturating_add(tree.size);
            for chunk in &tree.chunks {
                *uses.entry(*chunk).or_default() += 1;
            }
        }
        let chunks: ByteSize = uses
            .iter()
            .filter(|(chunk, n)| self.refs.get(chunk) == Some(n))
            .map(|(chunk, _)| self.chunk_size(chunk))
            .sum();
        trees.saturating_add(chunks)
    }

    fn has_tree(&self, version: VersionId) -> bool {
        self.trees.contains_key(&version)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn chunk(n: u8) -> ChunkId {
        ChunkId::from_bytes([n; 32])
    }

    fn id(n: u128) -> VersionId {
        VersionId::from_uuid(uuid::Uuid::from_u128(n))
    }

    fn plan(n: u128) -> PlanId {
        PlanId::from_uuid(uuid::Uuid::from_u128(n))
    }

    #[test]
    fn shared_chunks_are_split_and_exclusive_is_what_deleting_frees() {
        let mut space = RepositorySpace::new();
        for (n, size) in [(1, 100), (2, 50), (3, 7), (4, 40)] {
            space.add_chunk(chunk(n), ByteSize::new(size));
        }
        // Plan A: v1 {1,2}, v2 {1,3}. Plan B: v3 {1,2}. Chunk 4 is garbage.
        space.add_tree(id(1), plan(1), ByteSize::new(10), [chunk(1), chunk(2)]);
        space.add_tree(id(2), plan(1), ByteSize::new(10), [chunk(1), chunk(3)]);
        space.add_tree(id(3), plan(2), ByteSize::new(5), [chunk(1), chunk(2)]);
        assert_eq!(space.physical(), ByteSize::new(197 + 25));
        assert_eq!(space.garbage(), ByteSize::new(40));
        assert_eq!(
            space.attributed(plan(1)).bytes() + space.attributed(plan(2)).bytes(),
            space.physical().bytes() - space.garbage().bytes()
        );
        // A: 20 + 100/2 + 50/2 + 7 = 102; B: 5 + 50 + 25 = 80.
        assert_eq!(space.attributed(plan(1)), ByteSize::new(102));
        assert_eq!(space.attributed(plan(2)), ByteSize::new(80));
        // Deleting v2 frees its tree and chunk 3; v1 alone frees only its tree.
        assert_eq!(space.exclusive(&BTreeSet::from([id(2)])), ByteSize::new(17));
        assert_eq!(space.exclusive(&BTreeSet::from([id(1)])), ByteSize::new(10));
        assert_eq!(
            space.exclusive(&BTreeSet::from([id(1), id(3)])),
            ByteSize::new(15 + 50)
        );
        // A zip version is not here.
        assert_eq!(space.exclusive(&BTreeSet::from([id(9)])), ByteSize::ZERO);
        assert!(!space.has_tree(id(9)));
    }

    #[derive(Debug, Clone)]
    struct Repo {
        chunks: Vec<u64>,
        // (plan, tree size, chunk indexes)
        trees: Vec<(u8, u64, Vec<usize>)>,
    }

    fn repo() -> impl Strategy<Value = Repo> {
        (1usize..12).prop_flat_map(|n| {
            (
                prop::collection::vec(0u64..10_000, n),
                prop::collection::vec(
                    (0u8..4, 0u64..100, prop::collection::vec(0..n, 0..6)),
                    0..10,
                ),
            )
                .prop_map(|(chunks, trees)| Repo { chunks, trees })
        })
    }

    fn build(r: &Repo) -> RepositorySpace {
        let mut space = RepositorySpace::new();
        for (i, size) in r.chunks.iter().enumerate() {
            space.add_chunk(chunk(u8::try_from(i).unwrap()), ByteSize::new(*size));
        }
        for (i, (p, size, chunks)) in r.trees.iter().enumerate() {
            space.add_tree(
                id(i as u128),
                plan(u128::from(*p)),
                ByteSize::new(*size),
                chunks.iter().map(|c| chunk(u8::try_from(*c).unwrap())),
            );
        }
        space
    }

    proptest! {
        /// What is attributed to the plans adds up to the physical space minus the garbage.
        #[test]
        fn attributed_adds_up_to_physical_minus_garbage(r in repo()) {
            let space = build(&r);
            let total: u64 = (0..4u128).map(|p| space.attributed(plan(p)).bytes()).sum();
            prop_assert_eq!(total, space.physical().bytes() - space.garbage().bytes());
        }

        /// What deleting a set of versions frees is never more than what is attributed to
        /// their plans, and never less than for a smaller set.
        #[test]
        fn exclusive_is_bounded_by_the_attributed_space(
            r in repo(),
            pick in prop::collection::vec(any::<bool>(), 10),
        ) {
            let space = build(&r);
            let set: BTreeSet<VersionId> = (0..r.trees.len())
                .filter(|i| pick[*i])
                .map(|i| id(i as u128))
                .collect();
            let plans: BTreeSet<u8> = (0..r.trees.len())
                .filter(|i| pick[*i])
                .map(|i| r.trees[i].0)
                .collect();
            let attributed: u64 = plans
                .iter()
                .map(|p| space.attributed(plan(u128::from(*p))).bytes())
                .sum();
            prop_assert!(space.exclusive(&set).bytes() <= attributed);
            if let Some(first) = set.iter().next() {
                let mut smaller = set.clone();
                smaller.remove(first);
                prop_assert!(space.exclusive(&smaller) <= space.exclusive(&set));
            }
            let all: BTreeSet<VersionId> = (0..r.trees.len()).map(|i| id(i as u128)).collect();
            prop_assert_eq!(
                space.exclusive(&all).bytes(),
                space.physical().bytes() - space.garbage().bytes()
            );
        }
    }
}
