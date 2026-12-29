//! Copies of a deduplicated version between the repositories of two destinations
//! (ADR-013 §6), as part of [`DedupService`]: the copies of a run, the synchronizer and the
//! transfers.
//!
//! Both repositories share the deduplication key of this installation, so the ids of the
//! chunks are the same: what the destination lacks is found by comparing ids with its
//! local index cache, without reading or chunking anything again. Only those chunks are
//! read from the source (a byte range of their pack, or the whole pack when most of it is
//! needed or it is on a volume in clear), checked (zstd and, with the key of their epoch,
//! their HMAC), copied **without recompressing** to new packs of the destination (encrypted
//! for it when it encrypts) and committed in the safe order of ADR-013 §3: packs →
//! presence check → segment → `.sha256` → tree, read back and checked. A copy cut at any
//! point leaves no tree without its chunks; repeating it sends only what is still missing.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;

use arka_application::ports::{StoreError, Transfer, TransferContext};
use arka_application::storage::dedup::{
    DedupOpenError, ReplicateError, ReplicateRequest, ReplicatedCopy, TargetLock,
};
use arka_application::storage::objects::{
    LockOutcome, ObjectPrefix, RepositoryLockKind, StoredObject,
};
use arka_dedup::cache::ChunkLocation;
use arka_dedup::pack::{Blob, KIND_FILE_DATA, PackEntry, PackReader, decode_blob};
use arka_dedup::repo::PACKS_DIR;
use arka_dedup::segment::{Segment, SegmentKind, SegmentPack};
use arka_dedup::tree::TreeReader;
use arka_dedup::{ChunkId, KeyId, Keys, PackId};
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{ByteSize, Sha256};
use arka_domain::storage::Destination;
use sha2::Digest;

use super::prune::{OpenPack, discard};
use super::repo::{Repo, blocking, dedup_error, key, lock, read_all};
use super::service::DedupService;
use super::writer::Held;

/// A pack is read whole when at least this share of it is needed (or it is on a volume in
/// clear); otherwise only the byte ranges of its blobs.
const WHOLE_PACK_PERCENT: u64 = 50;

fn src(e: StoreError) -> ReplicateError {
    ReplicateError::Source(e)
}

fn dst(e: StoreError) -> ReplicateError {
    ReplicateError::Target(DedupOpenError::Store(e))
}

fn io(message: impl Into<String>) -> StoreError {
    StoreError::Io(message.into())
}

fn hex(bytes: &[u8]) -> String {
    arka_dedup::hex::encode(bytes)
}

/// The chunks of a source pack the destination needs, in pack order.
type Wanted = Vec<(ChunkId, ChunkLocation)>;

impl DedupService {
    /// See [`arka_application::storage::dedup::DedupRepositories::replicate`].
    pub(super) async fn replicate_impl(
        &self,
        from: &Destination,
        to: &Destination,
        request: ReplicateRequest,
        ctx: &TransferContext,
    ) -> Result<ReplicatedCopy, ReplicateError> {
        let id = to.id();
        let wait = match request.lock {
            TargetLock::Held => None,
            TargetLock::Wait(max) => Some(max),
        };
        let mut lease = None;
        if let Some(max) = wait {
            // A compaction of the destination gives it up (it goes on later).
            if let Some(prune) = lock(&self.pruning).get(&id) {
                prune.cancel();
            }
            match tokio::time::timeout(max, self.d.destination_locks.lease(&[id], &ctx.cancel))
                .await
            {
                Ok(Some(taken)) => lease = Some(taken),
                Ok(None) => return Err(ReplicateError::Cancelled),
                Err(_) => return Err(ReplicateError::Busy),
            }
        }
        // Released when it ends, or by the drop if this future is abandoned.
        let held = Held::new(lease);
        let result = self.replicate_holding(from, to, &request, ctx, held).await;
        match &result {
            Ok(copy) => tracing::info!(
                from = %from.id(),
                to = %to.id(),
                tree = %copy.file,
                chunks_sent = copy.chunks_sent,
                chunks_present = copy.chunks_present,
                bytes = copy.stored_size.bytes(),
                "deduplicated version copied"
            ),
            Err(e) => {
                tracing::info!(from = %from.id(), to = %to.id(), tree = %request.tree, error = %e, "deduplicated version not copied");
            }
        }
        result
    }

    /// With the destination held: reads the source tree, takes the repository lock of the
    /// destination and copies.
    async fn replicate_holding(
        &self,
        from: &Destination,
        to: &Destination,
        request: &ReplicateRequest,
        ctx: &TransferContext,
        mut held: Held,
    ) -> Result<ReplicatedCopy, ReplicateError> {
        // The chunks are read from the source packs: no compaction of the source meanwhile.
        let _reading = self.read_lease(from.id()).await;
        let source = match self.open(from, false).await {
            Ok(Some(repo)) => repo,
            Ok(None) => {
                return Err(src(StoreError::NotFound(format!(
                    "{} no tiene repositorio de copias incrementales",
                    from.name()
                ))));
            }
            Err(DedupOpenError::Store(e)) => return Err(src(e)),
            Err(e) => return Err(src(io(e.to_string()))),
        };
        let scratch = self.scratch_dir(to.id()).join("replicate");
        // The tree of the source, checked against the registry before anything is trusted.
        let stored = Self::stored_tree(&source, &request.tree);
        let tree = Self::load_tree(
            &source,
            &key(stored.as_str()).map_err(src)?,
            &scratch,
            &ctx.cancel,
        )
        .await
        .map_err(src)?;
        if tree.plain_sha256 != request.sha256.as_str() {
            return Err(src(StoreError::NotFound(format!(
                "el árbol `{}` de {} no coincide con el registro",
                request.tree.file_name(),
                from.name()
            ))));
        }
        let (plain, db) = (
            tree.plain.clone(),
            scratch.join(format!("{}.sqlite", uuid::Uuid::now_v7())),
        );
        let chunks: BTreeSet<ChunkId> = blocking(move || {
            let file = File::open(&plain).map_err(|e| io(e.to_string()))?;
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
        .map_err(src)?;
        let plain_bytes = tokio::fs::read(&tree.plain)
            .await
            .map_err(|e| src(io(e.to_string())))?;

        // The repository lock of the destination (other installations).
        let objects = self
            .d
            .stores
            .objects(to)
            .await
            .map_err(|e| ReplicateError::Target(e.into()))?;
        match held
            .take_repository(
                &self.d.repository_locks,
                &objects,
                &self.d.owner,
                &self.d.clock,
                RepositoryLockKind::Write,
            )
            .await
            .map_err(dst)?
        {
            LockOutcome::Acquired => {}
            LockOutcome::Held(holder) => {
                return Err(ReplicateError::Target(DedupOpenError::InUse(holder.host)));
            }
        }
        let result = self
            .replicate_locked(
                (&source, from),
                to,
                request,
                (chunks, plain_bytes),
                &scratch,
                ctx,
            )
            .await;
        held.release().await;
        drop(tree);
        result
    }

    async fn replicate_locked(
        &self,
        (source, from): (&Repo, &Destination),
        to: &Destination,
        request: &ReplicateRequest,
        (chunks, plain_tree): (BTreeSet<ChunkId>, Vec<u8>),
        scratch: &Path,
        ctx: &TransferContext,
    ) -> Result<ReplicatedCopy, ReplicateError> {
        let target = self
            .open(to, true)
            .await
            .map_err(ReplicateError::Target)?
            .ok_or_else(|| {
                ReplicateError::Target(DedupOpenError::Format("repository not created".into()))
            })?;
        // A repository is encrypted or not as a whole (format §1).
        if target.crypto.encrypted != to.encryption().is_some() {
            return Err(ReplicateError::Target(DedupOpenError::EncryptionChanged(
                target.crypto.encrypted,
            )));
        }
        // `key.age` holds the key of this installation (the epoch of new chunks).
        self.write_key(&target, to)
            .await
            .map_err(ReplicateError::Target)?;
        match target.objects.remove_orphans().await {
            Ok(0) => {}
            Ok(n) => tracing::info!(removed = n, "leftovers of interrupted writes removed"),
            Err(e) => tracing::warn!(error = %e, "leftovers not removed"),
        }
        let stored = Self::stored_tree(&target, &request.tree);
        let tree_key = key(stored.as_str()).map_err(dst)?;
        let total = chunks.len() as u64;
        let (cache, all) = (target.cache.clone(), chunks.clone());
        let missing: Vec<ChunkId> = blocking(move || {
            let cache = lock(&cache);
            let mut missing = Vec::new();
            for id in &all {
                if !cache.contains(id).map_err(dedup_error)? {
                    missing.push(*id);
                }
            }
            Ok(missing)
        })
        .await
        .map_err(dst)?;
        let present = total - missing.len() as u64;
        let existing = target.objects.stat(&tree_key).await.map_err(dst)?;

        // Already there (a copy repeated after it finished): nothing to write.
        if missing.is_empty()
            && let Some(object) = &existing
            && let Some(sidecar) = Self::sidecar(&*target.objects, stored.as_str()).await
        {
            let bytes = read_all(&*target.objects, &tree_key).await.map_err(dst)?;
            if hex(&sha2::Sha256::digest(&bytes)) == sidecar {
                self.count_tree(&target, &stored, request, chunks, object.size.bytes())
                    .await;
                return Ok(ReplicatedCopy {
                    file: stored.clone(),
                    stored_size: object.size,
                    stored_sha256: Sha256::new(&sidecar).map_err(|e| dst(io(e.to_string())))?,
                    key: Self::copy_key(to, &stored),
                    chunks_sent: 0,
                    chunks_present: present,
                    pack_bytes_sent: 0,
                    already_there: true,
                });
            }
        }

        // 1. The missing chunks, from the source to new packs of the destination.
        let (written, previous_packs) = self
            .copy_chunks(source, from, &target, &missing, scratch, ctx)
            .await?;
        let pack_bytes: u64 = written.iter().map(|p| p.stored_size).sum();
        // 2. Their segment, after checking that every pack is there.
        let segment_bytes = self
            .commit_packs(&target, &written, &previous_packs)
            .await
            .map_err(dst)?;
        if ctx.is_cancelled() {
            // Safe: the packs are indexed and no tree names them yet; the next copy reuses
            // them.
            return Err(ReplicateError::Cancelled);
        }

        // 3. The tree: as it is when neither repository encrypts, otherwise encrypted for
        // the destination. `.sha256` first, then the tree (the commit point).
        let tree_bytes = target.crypto.seal_bytes(plain_tree).await.map_err(dst)?;
        let stored_sha = hex(&sha2::Sha256::digest(&tree_bytes));
        let tree_size = tree_bytes.len() as u64;
        // No delete first: `put_bytes` replaces the object atomically, so an existing
        // (damaged) tree stays named until this one is complete.
        let sidecar = key(&format!("{}.sha256", stored.as_str())).map_err(dst)?;
        target
            .objects
            .put_bytes(
                &sidecar,
                format!("{stored_sha}  {}\n", stored.file_name()).into_bytes(),
            )
            .await
            .map_err(dst)?;
        let put = target
            .objects
            .put_bytes(&tree_key, tree_bytes)
            .await
            .map_err(dst)?;
        // Read back and checked before it counts.
        let back = read_all(&*target.objects, &tree_key).await.map_err(dst)?;
        if put.size.bytes() != tree_size || hex(&sha2::Sha256::digest(&back)) != stored_sha {
            let _ = target.objects.delete(&tree_key).await;
            let _ = target.objects.delete(&sidecar).await;
            return Err(dst(io(format!(
                "{tree_key}: the tree read back does not match what was written"
            ))));
        }
        self.count_tree(&target, &stored, request, chunks, tree_size)
            .await;
        Ok(ReplicatedCopy {
            file: stored.clone(),
            stored_size: ByteSize::new(pack_bytes + segment_bytes + tree_size),
            stored_sha256: Sha256::new(&stored_sha).map_err(|e| dst(io(e.to_string())))?,
            key: target.crypto.seal_key(),
            chunks_sent: missing.len() as u64,
            chunks_present: present,
            pack_bytes_sent: pack_bytes,
            already_there: false,
        })
    }

    /// The segment of the packs `written` to `target` (taken in by its cache) and the
    /// check that every one of them is in the destination. A failure writing the segment
    /// deletes the packs this copy created (`previous_packs` were already there). Returns
    /// the bytes of the segment (0 without packs).
    pub(super) async fn commit_packs(
        &self,
        target: &Repo,
        written: &[SegmentPack],
        previous_packs: &BTreeMap<PackId, StoredObject>,
    ) -> Result<u64, StoreError> {
        if written.is_empty() {
            return Ok(0);
        }
        // Every pack is there before anything names it: a segment (and a cache entry)
        // naming a pack the destination does not have would make the next copy deduplicate
        // against a chunk nobody can read.
        for pack in written {
            let k = target.pack_key(&pack.pack_id)?;
            match target.objects.stat(&k).await? {
                Some(o) if o.size.bytes() == pack.stored_size => {}
                _ => {
                    return Err(io(format!(
                        "the pack {k} is not in the destination after its upload"
                    )));
                }
            }
        }
        let now = self.d.clock.now();
        let segment = Segment {
            repo_id: target.repo_id,
            kind: SegmentKind::Write,
            created_at: now.as_second(),
            packs: written.to_vec(),
        };
        let bytes = segment.encode().map_err(dedup_error)?;
        let name = target.segment_name(now.as_second());
        let put = match key(&arka_dedup::repo::segment_path(&name)) {
            Ok(k) => target.put_plain(&k, bytes).await,
            Err(e) => Err(e),
        };
        let segment_bytes = match put {
            Ok(n) => n,
            Err(e) => {
                discard(target, written, previous_packs).await;
                return Err(e);
            }
        };
        let (cache, n) = (target.cache.clone(), name.clone());
        blocking(move || {
            lock(&cache)
                .apply_segment(&n, &segment)
                .map_err(dedup_error)
        })
        .await?;
        Ok(segment_bytes)
    }

    /// Counts the references of a tree of the destination (space and compaction).
    async fn count_tree(
        &self,
        target: &Repo,
        stored: &RepositoryPath,
        request: &ReplicateRequest,
        chunks: BTreeSet<ChunkId>,
        size: u64,
    ) {
        let (cache, name, owner) = (
            target.cache.clone(),
            stored.as_str().to_owned(),
            request.plan.to_string(),
        );
        if let Err(e) = blocking(move || {
            let mut cache = lock(&cache);
            cache
                .add_tree(&name, Some(&owner), chunks)
                .map_err(dedup_error)?;
            cache.set_tree_size(&name, size).map_err(dedup_error)
        })
        .await
        {
            tracing::warn!(error = %e, "references of the copied tree not counted (rebuilt later)");
        }
    }

    /// Reads `missing` from the source and writes them to new packs of `target` (one per
    /// key epoch), each verified and uploaded as it fills. On a failure or a cancellation
    /// the packs already uploaded are deleted (no segment names them), unless they were
    /// already in the destination: those are returned in the map, so that a copy whose
    /// local cache was incomplete never deletes a pack other versions need.
    pub(super) async fn copy_chunks(
        &self,
        source: &Repo,
        from: &Destination,
        target: &Repo,
        missing: &[ChunkId],
        scratch: &Path,
        ctx: &TransferContext,
    ) -> Result<(Vec<SegmentPack>, BTreeMap<PackId, StoredObject>), ReplicateError> {
        let mut written: Vec<SegmentPack> = Vec::new();
        if missing.is_empty() {
            return Ok((written, BTreeMap::new()));
        }
        // What the destination already had: never removed by this copy's cleanup.
        let previous_packs: BTreeMap<PackId, StoredObject> = target
            .objects
            .list(&ObjectPrefix::new(PACKS_DIR).map_err(dst)?)
            .await
            .map_err(dst)?
            .into_iter()
            .filter_map(|o| arka_dedup::repo::pack_id_from_name(o.key.as_str()).map(|id| (id, o)))
            .collect();
        tokio::fs::create_dir_all(scratch)
            .await
            .map_err(|e| dst(io(format!("{}: {e}", scratch.display()))))?;
        let (cache, wanted) = (source.cache.clone(), missing.to_vec());
        let (by_pack, unknown) = blocking(move || {
            let cache = lock(&cache);
            let mut by_pack: BTreeMap<PackId, Wanted> = BTreeMap::new();
            let mut unknown = 0u64;
            for id in wanted {
                match cache.locate(&id).map_err(dedup_error)? {
                    Some(location) => by_pack
                        .entry(location.pack_id)
                        .or_default()
                        .push((id, location)),
                    None => unknown += 1,
                }
            }
            for chunks in by_pack.values_mut() {
                chunks.sort_by_key(|(_, l)| l.offset);
            }
            Ok((by_pack, unknown))
        })
        .await
        .map_err(src)?;
        if unknown > 0 {
            return Err(src(StoreError::NotFound(format!(
                "{unknown} fragmentos de la versión no están en {}",
                from.name()
            ))));
        }
        let keys = Arc::new(self.epoch_keys(source).await);
        let mut open: HashMap<KeyId, OpenPack> = HashMap::new();
        let mut sent = 0u64;
        let mut items = 0u64;
        let result: Result<(), ReplicateError> = async {
            for (pack_id, chunks) in by_pack {
                if ctx.is_cancelled() {
                    return Err(ReplicateError::Cancelled);
                }
                let blobs = self
                    .read_blobs(source, &pack_id, chunks, keys.clone(), scratch, ctx)
                    .await?;
                for (id, epoch, blob) in blobs {
                    if ctx.is_cancelled() {
                        return Err(ReplicateError::Cancelled);
                    }
                    let mut pack = match open.remove(&epoch) {
                        Some(p) => p,
                        None => OpenPack::start(scratch, epoch, target.repo_id).map_err(dst)?,
                    };
                    if !pack.writer.fits(blob.bytes.len()) {
                        let done = self
                            .close_for(target, pack, keys.clone(), ctx, sent)
                            .await?;
                        sent += done.stored_size;
                        written.push(done);
                        pack = OpenPack::start(scratch, epoch, target.repo_id).map_err(dst)?;
                    }
                    pack.writer
                        .add_blob(id, &blob)
                        .map_err(|e| dst(dedup_error(e)))?;
                    items += 1;
                    ctx.report(Transfer {
                        bytes: sent,
                        items,
                        current_item: None,
                    });
                    if pack.writer.is_full() {
                        let done = self
                            .close_for(target, pack, keys.clone(), ctx, sent)
                            .await?;
                        sent += done.stored_size;
                        written.push(done);
                    } else {
                        open.insert(epoch, pack);
                    }
                }
            }
            for (_, pack) in open.drain() {
                if pack.writer.is_empty() {
                    continue;
                }
                let done = self
                    .close_for(target, pack, keys.clone(), ctx, sent)
                    .await?;
                sent += done.stored_size;
                written.push(done);
            }
            Ok(())
        }
        .await;
        match result {
            Ok(()) => Ok((written, previous_packs)),
            Err(e) => {
                discard(target, &written, &previous_packs).await;
                Err(e)
            }
        }
    }

    /// Closes, verifies and uploads a new pack of `target`, reporting the bytes uploaded
    /// after the `base` already sent.
    async fn close_for(
        &self,
        target: &Repo,
        pack: OpenPack,
        keys: Arc<HashMap<KeyId, Keys>>,
        ctx: &TransferContext,
        base: u64,
    ) -> Result<SegmentPack, ReplicateError> {
        let outer = ctx.clone();
        let inner = ctx.with_progress(move |t: Transfer| {
            outer.report(Transfer {
                bytes: base + t.bytes,
                items: t.items,
                current_item: None,
            });
        });
        Self::close_pack_with(target, pack, keys, &inner)
            .await
            .map_err(|e| {
                if ctx.is_cancelled() {
                    ReplicateError::Cancelled
                } else {
                    dst(e)
                }
            })
    }

    /// The blobs of `chunks` from the source pack `pack_id`, each checked (zstd and, with
    /// the key of its epoch, its HMAC): the whole pack read once when most of it is needed
    /// or it is on a volume in clear, otherwise only the byte ranges of the blobs.
    async fn read_blobs(
        &self,
        source: &Repo,
        pack_id: &PackId,
        chunks: Wanted,
        keys: Arc<HashMap<KeyId, Keys>>,
        scratch: &Path,
        ctx: &TransferContext,
    ) -> Result<Vec<(ChunkId, KeyId, Blob)>, ReplicateError> {
        let object = source.pack_key(pack_id).map_err(src)?;
        let pack_size = chunks.first().map_or(0, |(_, l)| l.pack_size);
        let needed: u64 = chunks.iter().map(|(_, l)| u64::from(l.stored_len)).sum();
        let in_place = !source.crypto.encrypted && source.objects.local_path(&object).is_some();
        let whole = in_place || needed * 100 >= pack_size * WHOLE_PACK_PERCENT;
        let mut raw: Vec<(ChunkId, ChunkLocation, Vec<u8>)> = Vec::with_capacity(chunks.len());
        if whole {
            let (path, temp) = source
                .fetch_plain(&object, scratch, &ctx.cancel)
                .await
                .map_err(|e| match e {
                    StoreError::NotFound(m) => src(StoreError::NotFound(m)),
                    other => src(other),
                })?;
            raw = blocking(move || {
                let _temp = temp;
                let file = File::open(&path).map_err(|e| io(e.to_string()))?;
                let mut reader = PackReader::open(BufReader::new(file)).map_err(dedup_error)?;
                let index: HashMap<ChunkId, usize> = reader
                    .entries()
                    .iter()
                    .enumerate()
                    .map(|(i, e)| (e.id, i))
                    .collect();
                let mut out = Vec::with_capacity(chunks.len());
                for (id, location) in chunks {
                    let i = *index.get(&id).ok_or_else(|| {
                        StoreError::NotFound(format!("{id} no está en su paquete"))
                    })?;
                    let blob = reader.read_blob(i).map_err(dedup_error)?;
                    out.push((id, location, blob.bytes));
                }
                Ok(out)
            })
            .await
            .map_err(src)?;
        } else {
            for (id, location) in chunks {
                if ctx.is_cancelled() {
                    return Err(ReplicateError::Cancelled);
                }
                let bytes = source
                    .read_blob(&location, &ctx.cancel)
                    .await
                    .map_err(|e| {
                        if e.kind() == std::io::ErrorKind::NotFound {
                            src(StoreError::NotFound(e.to_string()))
                        } else if let Some(store) =
                            e.get_ref().and_then(|r| r.downcast_ref::<StoreError>())
                        {
                            src(store.clone())
                        } else {
                            src(io(e.to_string()))
                        }
                    })?;
                raw.push((id, location, bytes));
            }
        }
        blocking(move || {
            let mut out = Vec::with_capacity(raw.len());
            for (id, location, bytes) in raw {
                let entry = PackEntry {
                    id,
                    kind: KIND_FILE_DATA,
                    flags: location.flags,
                    offset: location.offset,
                    stored_len: location.stored_len,
                    raw_len: location.raw_len,
                };
                let chunk = decode_blob(&entry, &bytes).map_err(dedup_error)?;
                if let Some(keys) = keys.get(&location.key_id)
                    && !keys.verify(&id, &chunk)
                {
                    return Err(StoreError::NotFound(format!(
                        "{id} no coincide con su contenido en el origen"
                    )));
                }
                out.push((
                    id,
                    location.key_id,
                    Blob {
                        flags: location.flags,
                        bytes,
                        raw_len: location.raw_len,
                    },
                ));
            }
            Ok(out)
        })
        .await
        .map_err(|e| match e {
            StoreError::Io(m) => src(StoreError::NotFound(m)),
            other => src(other),
        })
    }
}
