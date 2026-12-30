//! The retention and the compaction of a deduplicated repository (ADR-013 §5, SDD §7.5 and
//! §10.16), as part of [`DedupService`]:
//!
//! - **Deleting a version** deletes its tree and its `.sha256` and uncounts its references
//!   in the local cache (with the ids recorded when it was counted: no need to read it).
//!   Its chunks stay until the compaction.
//! - **Space**: the shared space of the repository ([`RepositorySpace`]) from the cache:
//!   every chunk once (the overhead of its pack shared among its chunks), the extra copies
//!   of a chunk as garbage, the trees present and the segments.
//! - **Compaction**: with the destination and the repository lock, the trees present are
//!   reconciled with the cache (every tree of the destination counts, also the ones the
//!   registry does not know), the domain's [`PrunePlanner`] decides and the safe order is
//!   followed: (1) the alive chunks of the packs to rewrite are copied to new packs
//!   (verified before and after); (2) a **consolidated segment** with every pack that stays;
//!   (3) the check that every alive chunk is in a pack that stays; (4) the old segments go;
//!   (5) the dead, rewritten and leftover packs go. A cut at any point leaves every alive
//!   chunk in an indexed pack: the next pass goes on (it is idempotent).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_application::ports::{StoreError, TransferContext};
use arka_application::storage::dedup::{CompactionOutcome, DedupOpenError};
use arka_application::storage::objects::{
    LockOutcome, ObjectPrefix, RepositoryLockKind, StoredObject,
};
use arka_dedup::cache::CachedPack;
use arka_dedup::pack::{PackHeader, PackReader, PackWriter, decode_blob};
use arka_dedup::repo::{INDEX_DIR, PACKS_DIR, pack_id_from_name, segment_path};
use arka_dedup::segment::{Segment, SegmentKind, SegmentPack};
use arka_dedup::tree::TreeReader;
use arka_dedup::{ChunkId, KeyId, Keys, PackId};
use arka_domain::catalog::RepositoryPath;
use arka_domain::services::{PackInfo, PrunePlan, PrunePlanner, PruneSettings, RepositorySpace};
use arka_domain::shared::{ByteSize, DestinationId, PlanId, VersionId};
use arka_domain::storage::Destination;
use arka_time::{SignedDuration, Timestamp};
use tokio_util::sync::CancellationToken;

use super::repo::{Repo, Temp, blocking, dedup_error, key, lock};
use super::service::{DedupService, SpaceCache};
use super::writer::Held;

/// The key of the cache's metadata with the end of the last compaction (RFC 3339).
const LAST_PRUNE: &str = "last_prune_at";
/// A compaction is due when the garbage is over this share of the physical space…
const GARBAGE_PERCENT: u64 = 5;
/// …and over this many bytes (256 MiB).
const GARBAGE_MIN: u64 = 256 * 1024 * 1024;
/// More segments than this are consolidated even when nothing else is to do.
const MAX_SEGMENTS: usize = 64;

/// A tree file of the destination (`<server>/<task>/<version>.tree.zst`).
fn is_tree(object: &StoredObject) -> bool {
    let k = object.key.as_str();
    !k.starts_with(".arka/") && arka_dedup::repo::version_of_tree(object.key.file_name()).is_some()
}

fn dpack(id: &PackId) -> arka_domain::shared::PackId {
    arka_domain::shared::PackId::from_bytes(id.0)
}

fn dchunk(id: &ChunkId) -> arka_domain::shared::ChunkId {
    arka_domain::shared::ChunkId::from_bytes(id.0)
}

fn io(message: impl Into<String>) -> StoreError {
    StoreError::Io(message.into())
}

/// What the listing of the root of a destination holds.
pub(super) struct Listing {
    pub(super) trees: Vec<StoredObject>,
    pub(super) packs: BTreeMap<PackId, StoredObject>,
    pub(super) segments: Vec<StoredObject>,
}

impl Listing {
    pub(super) fn of(objects: Vec<StoredObject>) -> Self {
        let mut listing = Self {
            trees: Vec::new(),
            packs: BTreeMap::new(),
            segments: Vec::new(),
        };
        for object in objects {
            let k = object.key.as_str();
            if k.starts_with(&format!("{PACKS_DIR}/")) {
                if let Some(id) = pack_id_from_name(k) {
                    listing.packs.insert(id, object);
                }
            } else if k.starts_with(&format!("{INDEX_DIR}/")) {
                if k.ends_with(".idx") || k.ends_with(".idx.age") {
                    listing.segments.push(object);
                }
            } else if is_tree(&object) {
                listing.trees.push(object);
            }
        }
        listing
    }
}

impl DedupService {
    /// See [`arka_application::storage::dedup::DedupRepositories::delete_tree`].
    pub(super) async fn delete_tree_impl(
        &self,
        destination: &Destination,
        tree: &RepositoryPath,
    ) -> Result<bool, StoreError> {
        let repo = match self.open(destination, false).await {
            Ok(Some(repo)) => repo,
            Ok(None) | Err(_) => return Ok(false),
        };
        let tree = &Self::stored_tree(&repo, tree);
        let object = key(tree.as_str())?;
        // The tree first: a `.sha256` without its tree says nothing.
        repo.objects.delete(&object).await?;
        repo.objects
            .delete(&key(&format!("{}.sha256", tree.as_str()))?)
            .await?;
        self.space_cache.forget(destination.id()).await;
        self.forget_cached_tree(destination.id(), tree.as_str())
            .await;
        let (cache, name) = (repo.cache.clone(), tree.as_str().to_owned());
        if let Err(e) = blocking(move || lock(&cache).forget_tree(&name).map_err(dedup_error)).await
        {
            tracing::warn!(tree = %tree, error = %e, "references of a deleted tree not uncounted (the compaction recounts them)");
        }
        tracing::info!(tree = %tree, "deduplicated version deleted: its chunks wait for the compaction");
        Ok(true)
    }

    /// Counts the trees present in the destination that the cache does not know and
    /// forgets the ones that are gone. Returns the trees present. A tree that cannot be
    /// read is an error: nobody can say which chunks it needs.
    pub(super) async fn reconcile_trees(
        &self,
        repo: &Repo,
        trees: &[StoredObject],
        scratch: &Path,
    ) -> Result<(), StoreError> {
        tokio::fs::create_dir_all(scratch)
            .await
            .map_err(|e| io(format!("{}: {e}", scratch.display())))?;
        let cache = repo.cache.clone();
        let counted: HashMap<String, u64> = blocking(move || {
            Ok(lock(&cache)
                .trees()
                .map_err(dedup_error)?
                .into_iter()
                .map(|t| (t.name, t.size))
                .collect())
        })
        .await?;
        let present: HashSet<&str> = trees.iter().map(|t| t.key.as_str()).collect();
        for tree in trees {
            let name = tree.key.as_str().to_owned();
            let size = tree.size.bytes();
            match counted.get(&name) {
                Some(known) if *known == size => continue,
                Some(_) => {
                    let cache = repo.cache.clone();
                    blocking(move || lock(&cache).set_tree_size(&name, size).map_err(dedup_error))
                        .await?;
                    continue;
                }
                None => {}
            }
            // An encrypted tree the cache does not know needs the identity; locked, the
            // error stops whoever needs every tree (nothing is deleted).
            let (path, temp) = repo
                .fetch_plain(&tree.key, scratch, &CancellationToken::new())
                .await
                .map_err(|e| {
                    if matches!(e, StoreError::Locked(_)) {
                        io(format!(
                            "{}: árbol cifrado que este equipo no conoce: desbloquea el destino",
                            tree.key
                        ))
                    } else {
                        e
                    }
                })?;
            let db = scratch.join(format!("{}.sqlite", uuid::Uuid::now_v7()));
            let chunks = blocking(move || {
                let _temp = temp;
                let file = File::open(&path).map_err(|e| io(e.to_string()))?;
                let reader = TreeReader::open(BufReader::new(file), &db).map_err(dedup_error)?;
                let mut chunks = BTreeSet::new();
                reader
                    .for_each_chunk(|c| {
                        chunks.insert(c);
                    })
                    .map_err(dedup_error)?;
                Ok(chunks)
            })
            .await
            .map_err(|e| io(format!("no se puede leer el árbol {}: {e}", tree.key)))?;
            let cache = repo.cache.clone();
            blocking(move || {
                let mut cache = lock(&cache);
                cache.add_tree(&name, None, chunks).map_err(dedup_error)?;
                cache.set_tree_size(&name, size).map_err(dedup_error)
            })
            .await?;
        }
        let gone: Vec<String> = counted
            .keys()
            .filter(|name| !present.contains(name.as_str()))
            .cloned()
            .collect();
        if !gone.is_empty() {
            let cache = repo.cache.clone();
            blocking(move || {
                let mut cache = lock(&cache);
                for name in &gone {
                    cache.forget_tree(name).map_err(dedup_error)?;
                }
                Ok(())
            })
            .await?;
        }
        Ok(())
    }

    /// See [`arka_application::storage::dedup::DedupRepositories::space`].
    pub(super) async fn space_impl(
        &self,
        destination: &Destination,
        known: &HashMap<String, (VersionId, PlanId)>,
    ) -> Result<Option<RepositorySpace>, StoreError> {
        let fingerprint = SpaceCache::fingerprint_of(known);
        if let Some(cached) = self.space_cache.get(destination.id(), fingerprint).await {
            return Ok(cached);
        }
        let repo = match self.open(destination, false).await {
            Ok(Some(repo)) => repo,
            Ok(None) => {
                self.space_cache
                    .put(destination.id(), fingerprint, None)
                    .await;
                return Ok(None);
            }
            Err(e) => return Err(io(e.to_string())),
        };
        let listing = Listing::of(repo.objects.list(&ObjectPrefix::root()).await?);
        self.reconcile_trees(&repo, &listing.trees, &self.scratch_dir(destination.id()))
            .await?;
        let segments: u64 = listing.segments.iter().map(|s| s.size.bytes()).sum();
        let present: BTreeSet<PackId> = listing.packs.keys().copied().collect();
        let known = known.clone();
        let cache = repo.cache.clone();
        let space = blocking(move || {
            let cache = lock(&cache);
            let mut space = RepositorySpace::new();
            let mut seen: HashSet<ChunkId> = HashSet::new();
            for pack in cache.packs().map_err(dedup_error)? {
                if !pack.confirmed || pack.missing || !present.contains(&pack.pack_id) {
                    continue;
                }
                for (entry, share) in shares(&pack) {
                    let size = ByteSize::new(u64::from(entry.stored_len) + share);
                    if seen.insert(entry.id) {
                        space.add_chunk(dchunk(&entry.id), size);
                    } else {
                        // An extra copy of a chunk (the compaction drops it): garbage.
                        space.add_chunk(duplicate_id(&pack.pack_id, &entry.id), size);
                    }
                }
            }
            for tree in cache.trees().map_err(dedup_error)? {
                let (version, plan) = known.get(&tree.name).copied().unwrap_or_else(|| {
                    // A tree the registry does not know: it counts and is never freed.
                    let plan = tree
                        .owner
                        .as_deref()
                        .and_then(|o| o.parse().ok())
                        .unwrap_or_else(PlanId::new);
                    (VersionId::new(), plan)
                });
                let chunks = cache.tree_chunks(&tree.name).map_err(dedup_error)?;
                space.add_tree(
                    version,
                    plan,
                    ByteSize::new(tree.size),
                    chunks.iter().map(dchunk),
                );
            }
            // The segments: part of the physical space, never freed by deleting versions.
            space.add_tree(
                VersionId::new(),
                PlanId::new(),
                ByteSize::new(segments),
                std::iter::empty(),
            );
            Ok(Some(space))
        })
        .await;
        if let Ok(space) = &space {
            self.space_cache
                .put(destination.id(), fingerprint, space.clone())
                .await;
        }
        space
    }

    /// See [`arka_application::storage::dedup::DedupRepositories::compaction_due`].
    pub(super) async fn compaction_due_impl(
        &self,
        destination: &Destination,
    ) -> Result<bool, StoreError> {
        let repo = match self.open(destination, false).await {
            Ok(Some(repo)) => repo,
            Ok(None) => return Ok(false),
            Err(e) => return Err(io(e.to_string())),
        };
        let cache = repo.cache.clone();
        let (stats, last) = blocking(move || {
            let cache = lock(&cache);
            Ok((
                cache.stats().map_err(dedup_error)?,
                cache.meta(LAST_PRUNE).map_err(dedup_error)?,
            ))
        })
        .await?;
        let threshold = (stats.physical_bytes * GARBAGE_PERCENT / 100).max(GARBAGE_MIN);
        let every = if destination.kind().is_remote() {
            SignedDuration::from_hours(168)
        } else {
            SignedDuration::from_hours(24)
        };
        let now = self.d.clock.now();
        let recent = last
            .as_deref()
            .and_then(|t| arka_time::parse(t).ok())
            .is_some_and(|t| now - t < every);
        Ok(stats.garbage_bytes > threshold && !recent)
    }

    /// See [`arka_application::storage::dedup::DedupRepositories::compact`].
    pub(super) async fn compact_impl(
        &self,
        destination: &Destination,
        cancel: &CancellationToken,
    ) -> Result<CompactionOutcome, DedupOpenError> {
        self.compact_with(destination, cancel, None).await
    }

    /// [`Self::compact_impl`] with other thresholds (tests).
    pub async fn compact_with(
        &self,
        destination: &Destination,
        cancel: &CancellationToken,
        settings: Option<PruneSettings>,
    ) -> Result<CompactionOutcome, DedupOpenError> {
        let id = destination.id();
        let token = cancel.child_token();
        lock(&self.pruning).insert(id, token.clone());
        // Leaves the map when this ends, also if the future is abandoned.
        let _registered = Unregister {
            pruning: &self.pruning,
            id,
        };
        let interrupted = CompactionOutcome {
            interrupted: true,
            ..CompactionOutcome::default()
        };
        let Some(lease) = self.d.destination_locks.lease(&[id], &token).await else {
            return Ok(interrupted);
        };
        // Never under a read of the repository (a restore, an export…): it would delete the
        // packs the read fixed when it opened the version. The next pass goes on.
        let Some(_compacting) = self.readers.compact(id) else {
            tracing::info!(
                destination = %id,
                reads = self.readers.readers(id),
                "compaction put off: a version of the destination is being read"
            );
            return Ok(interrupted);
        };
        self.compact_holding(destination, &token, settings, Held::new(Some(lease)))
            .await
    }

    async fn compact_holding(
        &self,
        destination: &Destination,
        cancel: &CancellationToken,
        settings: Option<PruneSettings>,
        mut held: Held,
    ) -> Result<CompactionOutcome, DedupOpenError> {
        let objects = self.d.stores.objects(destination).await?;
        if super::repo::read_config(&*objects).await?.is_none() {
            return Ok(CompactionOutcome::default());
        }
        match held
            .take_repository(
                &self.d.repository_locks,
                &objects,
                &self.d.owner,
                &self.d.clock,
                RepositoryLockKind::Prune,
            )
            .await?
        {
            LockOutcome::Acquired => {}
            LockOutcome::Held(holder) => return Err(DedupOpenError::InUse(holder.host)),
        }
        let result = self.compact_locked(destination, cancel, settings).await;
        held.release().await;
        result
    }

    async fn compact_locked(
        &self,
        destination: &Destination,
        cancel: &CancellationToken,
        settings: Option<PruneSettings>,
    ) -> Result<CompactionOutcome, DedupOpenError> {
        let Some(repo) = self.open(destination, false).await? else {
            return Ok(CompactionOutcome::default());
        };
        let mut outcome = CompactionOutcome::default();
        match repo.objects.remove_orphans().await {
            Ok(0) => {}
            Ok(n) => tracing::info!(removed = n, "leftovers of interrupted writes removed"),
            Err(e) => tracing::warn!(error = %e, "leftovers not removed"),
        }
        let scratch = self.scratch_dir(destination.id()).join("prune");
        let listing = Listing::of(repo.objects.list(&ObjectPrefix::root()).await?);
        // Every segment must be in the cache: a pack named only by a segment that cannot
        // be read could hold what a tree needs.
        let cache = repo.cache.clone();
        let known_segments: HashSet<String> =
            blocking(move || lock(&cache).segments().map_err(dedup_error))
                .await?
                .into_iter()
                .collect();
        if let Some(bad) = listing
            .segments
            .iter()
            .find(|s| !known_segments.contains(s.key.file_name()))
        {
            return Err(io(format!("segmento ilegible: {}", bad.key)).into());
        }
        self.reconcile_trees(&repo, &listing.trees, &scratch)
            .await?;
        if cancel.is_cancelled() {
            outcome.interrupted = true;
            return Ok(outcome);
        }
        let now = self.d.clock.now();
        let cache = repo.cache.clone();
        let (alive, cached) = blocking(move || {
            let cache = lock(&cache);
            Ok((
                cache.referenced().map_err(dedup_error)?,
                cache.packs().map_err(dedup_error)?,
            ))
        })
        .await?;
        let cached: BTreeMap<PackId, CachedPack> =
            cached.into_iter().map(|p| (p.pack_id, p)).collect();
        // Indexed packs that are not in the destination: damaged, untouched.
        outcome.damaged = cached
            .values()
            .filter(|p| p.confirmed && !listing.packs.contains_key(&p.pack_id))
            .map(|p| dpack(&p.pack_id))
            .collect();
        if !outcome.damaged.is_empty() {
            let (cache, gone) = (
                repo.cache.clone(),
                cached
                    .values()
                    .filter(|p| p.confirmed && !listing.packs.contains_key(&p.pack_id))
                    .map(|p| p.pack_id)
                    .collect::<Vec<_>>(),
            );
            blocking(move || {
                let mut cache = lock(&cache);
                for id in &gone {
                    cache.mark_pack_missing(id, true).map_err(dedup_error)?;
                }
                Ok(())
            })
            .await?;
        }
        let infos: Vec<PackInfo> = listing
            .packs
            .iter()
            .map(|(id, object)| {
                let known = cached.get(id);
                PackInfo {
                    id: dpack(id),
                    size: object.size,
                    chunks: known.map_or_else(Vec::new, |p| {
                        p.entries
                            .iter()
                            .map(|e| (dchunk(&e.id), ByteSize::new(u64::from(e.stored_len))))
                            .collect()
                    }),
                    indexed: known.is_some_and(|p| p.confirmed && !p.missing),
                    // Unknown dates are "now": never old enough to delete a leftover.
                    written_at: object.modified.unwrap_or(now),
                }
            })
            .collect();
        let alive_domain: BTreeSet<arka_domain::shared::ChunkId> =
            alive.iter().map(dchunk).collect();
        let mut settings =
            settings.unwrap_or_else(|| PruneSettings::defaults(destination.kind().is_remote()));
        // An encrypted repository rewrites packs only with the identity at hand: locked,
        // the compaction only deletes whole packs (SDD §10.16) and says what it left.
        let can_read = !repo.crypto.encrypted || repo.crypto.can_open().await;
        if !can_read {
            outcome.locked = true;
        }
        settings.can_rewrite = can_read && settings.can_rewrite;
        let mut plan = PrunePlanner::plan(&infos, &alive_domain, &settings, now);
        outcome.missing_chunks = plan.missing.len() as u64;
        outcome.deferred_bytes = plan.deferred_bytes;
        if !plan.missing.is_empty() {
            // A leftover whose content is unknown could hold a lost chunk: kept.
            plan.orphans.retain(|p| {
                cached
                    .get(&PackId(*p.as_bytes()))
                    .is_some_and(|c| !c.entries.is_empty())
            });
        }
        let nothing = plan.delete.is_empty() && plan.repack.is_empty() && plan.orphans.is_empty();
        if nothing && listing.segments.len() <= MAX_SEGMENTS {
            self.finished(&repo, now).await?;
            return Ok(outcome);
        }
        tracing::info!(
            destination = %destination.id(),
            delete = plan.delete.len(),
            repack = plan.repack.len(),
            orphans = plan.orphans.len(),
            copy = plan.copy.len(),
            "compaction planned"
        );

        // (1) The alive chunks of the packs to rewrite, to new packs.
        let written = match self.repack(&repo, &plan, &cached, &scratch, cancel).await {
            Ok(written) => written,
            Err(Repack::Cancelled(written)) => {
                discard(&repo, &written, &listing.packs).await;
                outcome.interrupted = true;
                return Ok(outcome);
            }
            Err(Repack::Failed(written, e)) => {
                discard(&repo, &written, &listing.packs).await;
                return Err(e.into());
            }
        };
        outcome.packs_written = written.len() as u32;

        // (2) The consolidated segment: every pack that stays and the new ones.
        let leaving: HashSet<PackId> = plan
            .delete
            .iter()
            .chain(&plan.repack)
            .chain(&plan.orphans)
            .map(|p| PackId(*p.as_bytes()))
            // A rewrite that came out byte for byte the same pack is that pack: it stays.
            .filter(|id| !written.iter().any(|w| w.pack_id == *id))
            .collect();
        let mut staying: Vec<SegmentPack> = cached
            .values()
            .filter(|p| {
                p.confirmed
                    && !p.missing
                    && listing.packs.contains_key(&p.pack_id)
                    && !leaving.contains(&p.pack_id)
            })
            .map(|p| SegmentPack {
                pack_id: p.pack_id,
                stored_size: p.stored_size,
                key_id: p.key_id,
                entries: p.entries.clone(),
            })
            .collect();
        for pack in &written {
            if !staying.iter().any(|p| p.pack_id == pack.pack_id) {
                staying.push(pack.clone());
            }
        }
        // (3) Before deleting anything: every alive chunk that could be read is in a pack
        // that stays.
        let held: HashSet<ChunkId> = staying
            .iter()
            .flat_map(|p| p.entries.iter().map(|e| e.id))
            .collect();
        let missing: HashSet<arka_domain::shared::ChunkId> = plan.missing.iter().copied().collect();
        if let Some(lost) = alive
            .iter()
            .find(|c| !held.contains(c) && !missing.contains(&dchunk(c)))
        {
            discard(&repo, &written, &listing.packs).await;
            return Err(io(format!(
                "la compactación perdería el fragmento {lost}: no se borra nada"
            ))
            .into());
        }
        let mut consolidated_name = None;
        if !staying.is_empty() {
            let segment = Segment {
                repo_id: repo.repo_id,
                kind: SegmentKind::Consolidated,
                created_at: now.as_second(),
                packs: staying,
            };
            let bytes = segment.encode().map_err(dedup_error)?;
            let name = repo.segment_name(now.as_second());
            if let Err(e) = repo.put_plain(&key(&segment_path(&name))?, bytes).await {
                discard(&repo, &written, &listing.packs).await;
                return Err(e.into());
            }
            let (cache, n) = (repo.cache.clone(), name.clone());
            blocking(move || {
                lock(&cache)
                    .apply_segment(&n, &segment)
                    .map_err(dedup_error)
            })
            .await?;
            consolidated_name = Some(name);
        }
        if cancel.is_cancelled() {
            // Safe: the old segments still name what they named.
            outcome.interrupted = true;
            return Ok(outcome);
        }

        // (4) The old segments.
        for segment in &listing.segments {
            let name = segment.key.file_name().to_owned();
            if Some(&name) == consolidated_name.as_ref() {
                continue;
            }
            repo.objects.delete(&segment.key).await?;
            let cache = repo.cache.clone();
            blocking(move || lock(&cache).forget_segment(&name).map_err(dedup_error)).await?;
        }

        // (5) The packs nothing needs.
        let mut deleted = 0u32;
        for id in &leaving {
            if cancel.is_cancelled() {
                outcome.interrupted = true;
                break;
            }
            repo.objects.delete(&repo.pack_key(id)?).await?;
            let (cache, pack) = (repo.cache.clone(), *id);
            blocking(move || lock(&cache).remove_pack(&pack).map_err(dedup_error)).await?;
            deleted += 1;
        }
        outcome.packs_deleted = deleted;
        outcome.packs_repacked = if outcome.interrupted {
            0
        } else {
            plan.repack.len() as u32
        };
        if !outcome.interrupted {
            outcome.bytes_freed = plan.bytes_freed;
            outcome.bytes_rewritten = plan.bytes_rewritten;
            self.finished(&repo, now).await?;
        }
        Ok(outcome)
    }

    /// Remembers when the last compaction ended (the trigger after a retention).
    async fn finished(&self, repo: &Repo, now: Timestamp) -> Result<(), StoreError> {
        let cache = repo.cache.clone();
        let stamp = arka_time::format_secs(now);
        blocking(move || {
            lock(&cache)
                .set_meta(LAST_PRUNE, &stamp)
                .map_err(dedup_error)
        })
        .await
    }

    /// Copies the chunks `plan.copy` names from the packs to rewrite to new packs (one
    /// writer per key epoch), each blob read, checked (zstd and, with the key of its epoch,
    /// its HMAC) and written without recompressing; each new pack verified, uploaded and
    /// recorded in the cache as unconfirmed.
    async fn repack(
        &self,
        repo: &Repo,
        plan: &PrunePlan,
        cached: &BTreeMap<PackId, CachedPack>,
        scratch: &Path,
        cancel: &CancellationToken,
    ) -> Result<Vec<SegmentPack>, Repack> {
        let mut written: Vec<SegmentPack> = Vec::new();
        if plan.copy.is_empty() {
            return Ok(written);
        }
        tokio::fs::create_dir_all(scratch)
            .await
            .map_err(|e| Repack::Failed(Vec::new(), io(e.to_string())))?;
        let keys = Arc::new(self.epoch_keys(repo).await);
        let mut wanted: HashSet<ChunkId> =
            plan.copy.iter().map(|c| ChunkId(*c.as_bytes())).collect();
        let mut open: HashMap<KeyId, OpenPack> = HashMap::new();
        for source in &plan.repack {
            let source = PackId(*source.as_bytes());
            let Some(pack) = cached.get(&source) else {
                continue;
            };
            let entries: Vec<usize> = pack
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| wanted.contains(&e.id))
                .map(|(i, _)| i)
                .collect();
            if entries.is_empty() {
                continue;
            }
            if cancel.is_cancelled() {
                return Err(Repack::Cancelled(written));
            }
            let (path, _temp) = match self.local_pack(repo, &source, scratch, cancel).await {
                Ok(found) => found,
                Err(e) => return Err(Repack::Failed(written, e)),
            };
            // Every blob it gives, read and checked in one pass over the pack.
            let (keys_for, src) = (keys.clone(), path.clone());
            let blobs = blocking(move || {
                let file = File::open(&src).map_err(|e| io(e.to_string()))?;
                let mut reader = PackReader::open(BufReader::new(file)).map_err(dedup_error)?;
                let epoch = reader.header().key_id;
                let keys = keys_for.get(&epoch);
                let mut out = Vec::with_capacity(entries.len());
                for i in entries {
                    let entry = *reader
                        .entries()
                        .get(i)
                        .ok_or_else(|| io(format!("entrada {i} ausente del paquete")))?;
                    let blob = reader.read_blob(i).map_err(dedup_error)?;
                    let raw = decode_blob(&entry, &blob.bytes).map_err(dedup_error)?;
                    if let Some(keys) = keys
                        && !keys.verify(&entry.id, &raw)
                    {
                        return Err(io(format!("{} no coincide con su contenido", entry.id)));
                    }
                    out.push((entry.id, blob));
                }
                Ok(out)
            })
            .await;
            let blobs = match blobs {
                Ok(b) => b,
                Err(e) => return Err(Repack::Failed(written, e)),
            };
            for (id, blob) in blobs {
                if cancel.is_cancelled() {
                    return Err(Repack::Cancelled(written));
                }
                let mut target = match open.remove(&pack.key_id) {
                    Some(p) => p,
                    None => match OpenPack::start(scratch, pack.key_id, repo.repo_id) {
                        Ok(p) => p,
                        Err(e) => return Err(Repack::Failed(written, e)),
                    },
                };
                if !target.writer.fits(blob.bytes.len()) {
                    match self.close_pack(repo, target, keys.clone(), cancel).await {
                        Ok(done) => written.push(done),
                        Err(e) => return Err(Repack::Failed(written, e)),
                    }
                    target = match OpenPack::start(scratch, pack.key_id, repo.repo_id) {
                        Ok(p) => p,
                        Err(e) => return Err(Repack::Failed(written, e)),
                    };
                }
                if let Err(e) = target.writer.add_blob(id, &blob) {
                    return Err(Repack::Failed(written, dedup_error(e)));
                }
                wanted.remove(&id);
                if target.writer.is_full() {
                    match self.close_pack(repo, target, keys.clone(), cancel).await {
                        Ok(done) => written.push(done),
                        Err(e) => return Err(Repack::Failed(written, e)),
                    }
                } else {
                    open.insert(pack.key_id, target);
                }
            }
        }
        for (_, target) in open.drain() {
            if target.writer.is_empty() {
                continue;
            }
            match self.close_pack(repo, target, keys.clone(), cancel).await {
                Ok(done) => written.push(done),
                Err(e) => return Err(Repack::Failed(written, e)),
            }
        }
        if !wanted.is_empty() {
            return Err(Repack::Failed(
                written,
                io(format!(
                    "{} fragmentos vivos no están en los paquetes a rehacer",
                    wanted.len()
                )),
            ));
        }
        Ok(written)
    }

    /// A pack as a local file: in place on a volume, downloaded otherwise.
    async fn local_pack(
        &self,
        repo: &Repo,
        id: &PackId,
        scratch: &Path,
        cancel: &CancellationToken,
    ) -> Result<(PathBuf, Option<Temp>), StoreError> {
        let object = repo.pack_key(id)?;
        if cancel.is_cancelled() {
            return Err(io("cancelado"));
        }
        // In place on a volume in clear; downloaded (and decrypted) otherwise.
        repo.fetch_plain(&object, scratch, cancel).await
    }

    /// Closes a new pack, verifies it, uploads it and records it (unconfirmed).
    async fn close_pack(
        &self,
        repo: &Repo,
        target: OpenPack,
        keys: Arc<HashMap<KeyId, Keys>>,
        cancel: &CancellationToken,
    ) -> Result<SegmentPack, StoreError> {
        Self::close_pack_with(
            repo,
            target,
            keys,
            &TransferContext::detached(cancel.clone()),
        )
        .await
    }

    /// [`Self::close_pack`] reporting the bytes uploaded to `ctx`.
    pub(super) async fn close_pack_with(
        repo: &Repo,
        target: OpenPack,
        keys: Arc<HashMap<KeyId, Keys>>,
        ctx: &TransferContext,
    ) -> Result<SegmentPack, StoreError> {
        let OpenPack {
            writer,
            path,
            key_id,
        } = target;
        let summary = blocking(move || {
            let (out, summary) = writer.finish().map_err(dedup_error)?;
            out.into_inner()
                .map_err(|e| io(e.to_string()))?
                .sync_all()
                .map_err(|e| io(e.to_string()))?;
            Ok(summary)
        })
        .await?;
        let (check, keys_for) = (path.clone(), keys);
        blocking(move || {
            let file = File::open(&check).map_err(|e| io(e.to_string()))?;
            let mut reader = PackReader::open(BufReader::new(file)).map_err(dedup_error)?;
            reader.verify(keys_for.get(&key_id)).map_err(dedup_error)
        })
        .await?;
        // Encrypted for the current key of the destination when the repository encrypts.
        let (id, size, upload) = match repo.crypto.seal_file(&path).await {
            Ok(Some((sealed, sha, size))) => {
                let _ = tokio::fs::remove_file(&path).await;
                (PackId(sha), size, sealed)
            }
            Ok(None) => (PackId(summary.sha256), summary.size, path),
            Err(e) => {
                let _ = tokio::fs::remove_file(&path).await;
                return Err(e);
            }
        };
        let object = repo.pack_key(&id)?;
        let stored = repo.objects.put(&object, &upload, ctx).await;
        let _ = tokio::fs::remove_file(&upload).await;
        let stored = stored?;
        if stored.size.bytes() != size {
            let _ = repo.objects.delete(&object).await;
            return Err(io(format!(
                "{object}: {} bytes escritos, {} esperados",
                stored.size.bytes(),
                size
            )));
        }
        let (cache, entries) = (repo.cache.clone(), summary.entries.clone());
        blocking(move || {
            lock(&cache)
                .record_pack(&id, size, &key_id, &entries)
                .map_err(dedup_error)
        })
        .await?;
        Ok(SegmentPack {
            pack_id: id,
            stored_size: size,
            key_id,
            entries: summary.entries,
        })
    }
}

/// Why the copy of the alive chunks stopped, with the packs it had uploaded.
enum Repack {
    Cancelled(Vec<SegmentPack>),
    Failed(Vec<SegmentPack>, StoreError),
}

/// A new pack being written in the scratch folder.
pub(super) struct OpenPack {
    pub(super) writer: PackWriter<BufWriter<File>>,
    path: PathBuf,
    key_id: KeyId,
}

impl OpenPack {
    pub(super) fn start(
        scratch: &Path,
        key_id: KeyId,
        repo_id: [u8; 16],
    ) -> Result<Self, StoreError> {
        let path = scratch.join(format!("{}.pack", uuid::Uuid::now_v7()));
        let file = File::create(&path).map_err(|e| io(format!("{}: {e}", path.display())))?;
        let writer = PackWriter::new(BufWriter::new(file), PackHeader { key_id, repo_id })
            .map_err(dedup_error)?;
        Ok(Self {
            writer,
            path,
            key_id,
        })
    }
}

/// Deletes new packs no segment names yet (a compaction that stopped before its segment).
/// A new pack that came out the same as one already there is that pack: never deleted.
pub(super) async fn discard(
    repo: &Repo,
    written: &[SegmentPack],
    existing: &BTreeMap<PackId, StoredObject>,
) {
    for pack in written
        .iter()
        .filter(|p| !existing.contains_key(&p.pack_id))
    {
        if let Ok(object) = repo.pack_key(&pack.pack_id)
            && let Err(e) = repo.objects.delete(&object).await
        {
            tracing::warn!(pack = %object, error = %e, "new pack not deleted (the next compaction removes it)");
        }
    }
}

/// The entries of a pack with their share of its overhead (header, table and trailer), so
/// the chunks add up to the size of the pack.
fn shares(pack: &CachedPack) -> Vec<(arka_dedup::pack::PackEntry, u64)> {
    let blobs: u64 = pack.entries.iter().map(|e| u64::from(e.stored_len)).sum();
    let overhead = pack.stored_size.saturating_sub(blobs);
    let n = pack.entries.len() as u64;
    if n == 0 {
        return Vec::new();
    }
    pack.entries
        .iter()
        .enumerate()
        .map(|(i, e)| (*e, overhead / n + u64::from((i as u64) < overhead % n)))
        .collect()
}

/// A stand-in id for an extra copy of a chunk in another pack: no tree names it, so the
/// space counts it as garbage.
fn duplicate_id(pack: &PackId, chunk: &ChunkId) -> arka_domain::shared::ChunkId {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"arka-duplicate");
    hasher.update(pack.0);
    hasher.update(chunk.0);
    let mut out = [0u8; 32];
    out.copy_from_slice(&hasher.finalize());
    arka_domain::shared::ChunkId::from_bytes(out)
}

/// Removes a compaction from `DedupService::pruning` when it ends, also if it is abandoned.
struct Unregister<'a> {
    pruning: &'a std::sync::Mutex<HashMap<DestinationId, CancellationToken>>,
    id: DestinationId,
}

impl Drop for Unregister<'_> {
    fn drop(&mut self) {
        lock(self.pruning).remove(&self.id);
    }
}
