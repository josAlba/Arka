//! The checks and the repair of a deduplicated repository (ADR-013 §7, SDD §10.8), as part
//! of [`DedupService`]:
//!
//! - **Packs** ([`DedupService::check_packs_impl`], the periodic verification): the listing
//!   of the destination against the index (every indexed pack present, with its size) and
//!   a **rotating sample** read back: the SHA-256 of the pack as stored against its name
//!   (no password needed, also in encrypted destinations) and, when it can be decrypted,
//!   its header, its table against the index and every chunk (zstd and HMAC). Where the
//!   rotation stopped is kept in the local cache, so the next pass goes on from there. A
//!   damaged or absent pack is marked in the cache: its chunks are *lost* until another
//!   pack holds them, so the next copy reads the files that use them again and stores
//!   their chunks anew (**self-repair**), and the trees that name them are damaged.
//! - **Trees** ([`DedupService::verify_tree_impl`], `VerifyVersion`): the tree of a copy
//!   against its SHA-256 and whether every chunk it names can be read.
//! - **Repair** ([`DedupService::repair_impl`], "Reparar"): the lost chunks, copied from
//!   other destinations that have them, in the safe order (packs → segment → presence).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_application::ports::{StoreError, TransferContext};
use arka_application::storage::dedup::{
    DedupOpenError, PackCheck, PackSample, RepairOutcome, ReplicateError, TreeHealth,
};
use arka_application::storage::objects::{
    LockOutcome, ObjectKey, ObjectPrefix, RepositoryLockKind,
};
use arka_dedup::cache::CachedPack;
use arka_dedup::crypto::Opener;
use arka_dedup::pack::{PackReader, pack_id_of};
use arka_dedup::repo::INDEX_DIR;
use arka_dedup::tree::TreeReader;
use arka_dedup::{ChunkId, KeyId, Keys, PackId};
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::Sha256;
use arka_domain::storage::Destination;
use sha2::Digest;
use tokio_util::sync::CancellationToken;

use super::prune::Listing;
use super::repo::{Repo, Temp, blocking, dedup_error, key, lock, read_all, sync_cache};
use super::service::DedupService;
use super::writer::spawn_refresher;

/// The cache's metadata with the last pack read by the rotation (hex).
const CURSOR: &str = "pack_check_cursor";
/// The cache's metadata with the end of the last check (RFC 3339).
const LAST_CHECK: &str = "last_pack_check_at";

fn dpack(id: &PackId) -> arka_domain::shared::PackId {
    arka_domain::shared::PackId::from_bytes(id.0)
}

fn io(message: impl Into<String>) -> StoreError {
    StoreError::Io(message.into())
}

fn open_error(e: DedupOpenError) -> StoreError {
    match e {
        DedupOpenError::Store(e) => e,
        other => StoreError::Unavailable(other.to_string()),
    }
}

/// What reading one pack back found.
enum Verdict {
    Fine,
    Damaged(String),
    /// The check was cancelled before it ended.
    Cancelled,
}

/// Reads a stored pack back (in a blocking thread): its size and SHA-256 against the
/// index; with `opener` (or in clear), its header, its table and every chunk.
fn inspect(
    stored: &Path,
    pack: &CachedPack,
    repo_id: [u8; 16],
    encrypted: bool,
    opener: Option<&Opener>,
    keys: &HashMap<KeyId, Keys>,
    scratch: &Path,
) -> Result<Verdict, StoreError> {
    let size = std::fs::metadata(stored)
        .map_err(|e| io(format!("{}: {e}", stored.display())))?
        .len();
    if size != pack.stored_size {
        return Ok(Verdict::Damaged(format!(
            "mide {size} bytes y el índice dice {}",
            pack.stored_size
        )));
    }
    let file = File::open(stored).map_err(|e| io(format!("{}: {e}", stored.display())))?;
    let id = pack_id_of(BufReader::new(file)).map_err(dedup_error)?;
    if id != pack.pack_id {
        return Ok(Verdict::Damaged(
            "su SHA-256 no coincide con su nombre".into(),
        ));
    }
    let (plain, _guard) = if encrypted {
        let Some(opener) = opener else {
            // Locked: the SHA-256 is all that can be checked without the password.
            return Ok(Verdict::Fine);
        };
        let path = scratch.join(format!("{}.plain", uuid::Uuid::now_v7()));
        let guard = Temp(path.clone());
        if let Err(e) = opener.open_file(stored, &path) {
            return Ok(Verdict::Damaged(format!("no se puede descifrar: {e}")));
        }
        (path, Some(guard))
    } else {
        (stored.to_path_buf(), None)
    };
    let file = File::open(&plain).map_err(|e| io(format!("{}: {e}", plain.display())))?;
    let mut reader = match PackReader::open(BufReader::new(file)) {
        Ok(reader) => reader,
        Err(e) => return Ok(Verdict::Damaged(e.to_string())),
    };
    if reader.header().repo_id != repo_id {
        return Ok(Verdict::Damaged("es de otro repositorio".into()));
    }
    let table: HashSet<(ChunkId, u32, u32)> = reader
        .entries()
        .iter()
        .map(|e| (e.id, e.offset, e.stored_len))
        .collect();
    if let Some(e) = pack
        .entries
        .iter()
        .find(|e| !table.contains(&(e.id, e.offset, e.stored_len)))
    {
        return Ok(Verdict::Damaged(format!(
            "su tabla no tiene el fragmento {} del índice",
            e.id
        )));
    }
    let epoch = keys.get(&reader.header().key_id);
    if let Err(e) = reader.verify(epoch) {
        return Ok(Verdict::Damaged(e.to_string()));
    }
    Ok(Verdict::Fine)
}

/// SHA-256 (hex) of bytes.
fn hex_sha(bytes: &[u8]) -> String {
    arka_dedup::hex::encode(&sha2::Sha256::digest(bytes))
}

impl DedupService {
    /// Whether the cache took in every segment of the destination (none was left out
    /// because it is encrypted and the destination was locked): then a chunk it does not
    /// know at all is lost too.
    pub(super) async fn segments_complete(repo: &Repo) -> Result<bool, StoreError> {
        let listed: Vec<String> = repo
            .objects
            .list(&ObjectPrefix::new(INDEX_DIR)?)
            .await?
            .iter()
            .map(|o| o.key.file_name().to_owned())
            .filter(|n| n.ends_with(".idx") || n.ends_with(".idx.age"))
            .collect();
        let cache = repo.cache.clone();
        let known: HashSet<String> = blocking(move || lock(&cache).segments().map_err(dedup_error))
            .await?
            .into_iter()
            .collect();
        Ok(listed.iter().all(|n| known.contains(n)))
    }

    /// A stored object as a local file: in place on a volume, otherwise downloaded to
    /// `dir` (removed with the returned guard). `NotFound` if it is not there.
    async fn stored_file(
        repo: &Repo,
        object: &ObjectKey,
        dir: &Path,
    ) -> Result<(PathBuf, Option<Temp>), StoreError> {
        if let Some(local) = repo.objects.local_path(object).filter(|p| p.is_file()) {
            return Ok((local, None));
        }
        let bytes = read_all(&*repo.objects, object).await?;
        let path = dir.join(format!("{}.download", uuid::Uuid::now_v7()));
        let guard = Temp(path.clone());
        tokio::fs::write(&path, bytes)
            .await
            .map_err(|e| io(format!("{}: {e}", path.display())))?;
        Ok((path, Some(guard)))
    }

    /// Reads one pack back with the destination held (one writer per destination: a
    /// compaction cannot delete it meanwhile).
    #[allow(clippy::too_many_arguments)]
    async fn check_one(
        &self,
        repo: &Repo,
        destination: &Destination,
        pack: &CachedPack,
        opener: Option<Arc<Opener>>,
        keys: Arc<HashMap<KeyId, Keys>>,
        scratch: &Path,
        ctx: &TransferContext,
    ) -> Result<Verdict, StoreError> {
        let id = destination.id();
        if !self.d.destination_locks.acquire(&[id], &ctx.cancel).await {
            return Ok(Verdict::Cancelled);
        }
        let result = async {
            let object = repo.pack_key(&pack.pack_id)?;
            let (path, temp) = match Self::stored_file(repo, &object, scratch).await {
                Ok(found) => found,
                Err(StoreError::NotFound(_)) => {
                    return Ok(Verdict::Damaged("no está en el destino".into()));
                }
                Err(e) => return Err(e),
            };
            let (pack, repo_id, encrypted, scratch) = (
                pack.clone(),
                repo.repo_id,
                repo.crypto.encrypted,
                scratch.to_path_buf(),
            );
            blocking(move || {
                let _temp = temp;
                inspect(
                    &path,
                    &pack,
                    repo_id,
                    encrypted,
                    opener.as_deref(),
                    &keys,
                    &scratch,
                )
            })
            .await
        }
        .await;
        self.d.destination_locks.release(&[id]);
        result
    }

    /// See [`arka_application::storage::dedup::DedupRepositories::check_packs`].
    pub(super) async fn check_packs_impl(
        &self,
        destination: &Destination,
        sample: PackSample,
        ctx: &TransferContext,
    ) -> Result<Option<PackCheck>, StoreError> {
        let repo = match self.open(destination, false).await {
            Ok(Some(repo)) => repo,
            Ok(None) => return Ok(None),
            Err(e) => return Err(open_error(e)),
        };
        let scratch = self.scratch_dir(destination.id()).join("check");
        tokio::fs::create_dir_all(&scratch)
            .await
            .map_err(|e| io(format!("{}: {e}", scratch.display())))?;
        let listing = Listing::of(repo.objects.list(&ObjectPrefix::root()).await?);
        // Every tree present counts (also the ones this computer has not seen yet), so the
        // damaged ones can be named. An encrypted tree it does not know needs the identity.
        if let Err(e) = self.reconcile_trees(&repo, &listing.trees, &scratch).await {
            tracing::info!(destination = %destination.id(), error = %e, "trees not reconciled before the check");
        }
        let cache = repo.cache.clone();
        let (cached, cursor) = blocking(move || {
            let cache = lock(&cache);
            Ok((
                cache.packs().map_err(dedup_error)?,
                cache.meta(CURSOR).map_err(dedup_error)?,
            ))
        })
        .await?;
        let indexed: Vec<CachedPack> = cached.into_iter().filter(|p| p.confirmed).collect();
        let mut out = PackCheck {
            packs: indexed.len() as u64,
            ..PackCheck::default()
        };

        // 1. Every indexed pack is in the destination, with its size.
        let mut suspects: BTreeMap<PackId, String> = BTreeMap::new();
        for pack in &indexed {
            match listing.packs.get(&pack.pack_id) {
                None => {
                    suspects.insert(pack.pack_id, "no está en el destino".into());
                }
                Some(o) if o.size.bytes() != pack.stored_size => {
                    suspects.insert(
                        pack.pack_id,
                        format!(
                            "mide {} bytes y el índice dice {}",
                            o.size.bytes(),
                            pack.stored_size
                        ),
                    );
                }
                Some(_) => {}
            }
        }

        // 2. The rotating sample, from where the last pass stopped.
        let candidates: Vec<&CachedPack> = indexed
            .iter()
            .filter(|p| !p.missing && !suspects.contains_key(&p.pack_id))
            .collect();
        let opener = if repo.crypto.encrypted {
            repo.crypto.opener().await.ok()
        } else {
            None
        };
        out.deep = !repo.crypto.encrypted || opener.is_some();
        let keys = Arc::new(self.epoch_keys(&repo).await);
        let n = candidates.len();
        let start = cursor
            .as_deref()
            .and_then(PackId::from_hex)
            .and_then(|c| candidates.iter().position(|p| p.pack_id > c))
            .unwrap_or(0);
        let share = usize::from(sample.share_percent.clamp(1, 100));
        let min_count = (n * share).div_ceil(100).max(1);
        let mut last = None;
        let mut i = 0usize;
        while i < n && (i < min_count || out.bytes < sample.min_bytes) {
            let index = (start + i) % n;
            let pack = candidates[index];
            match self
                .check_one(
                    &repo,
                    destination,
                    pack,
                    opener.clone(),
                    keys.clone(),
                    &scratch,
                    ctx,
                )
                .await?
            {
                Verdict::Cancelled => break,
                Verdict::Fine => {}
                Verdict::Damaged(reason) => {
                    suspects.insert(pack.pack_id, reason);
                }
            }
            out.checked += 1;
            out.bytes += pack.stored_size;
            if index == n - 1 {
                out.cycle_complete = true;
            }
            last = Some(pack.pack_id);
            i += 1;
        }

        // 3. The packs marked damaged that are back with their size: read again.
        let back: Vec<&CachedPack> = indexed
            .iter()
            .filter(|p| {
                p.missing
                    && !suspects.contains_key(&p.pack_id)
                    && listing
                        .packs
                        .get(&p.pack_id)
                        .is_some_and(|o| o.size.bytes() == p.stored_size)
            })
            .collect();
        for pack in back {
            match self
                .check_one(
                    &repo,
                    destination,
                    pack,
                    opener.clone(),
                    keys.clone(),
                    &scratch,
                    ctx,
                )
                .await?
            {
                Verdict::Fine if out.deep => out.recovered.push(dpack(&pack.pack_id)),
                Verdict::Fine | Verdict::Cancelled => {}
                Verdict::Damaged(reason) => {
                    suspects.insert(pack.pack_id, reason);
                }
            }
        }

        // 4. Before marking anything: a compaction may have consolidated the index in the
        // meantime; only packs still indexed are damaged.
        if !suspects.is_empty() {
            sync_cache(&repo).await?;
            let cache = repo.cache.clone();
            let still: HashSet<PackId> = blocking(move || {
                Ok(lock(&cache)
                    .packs()
                    .map_err(dedup_error)?
                    .into_iter()
                    .filter(|p| p.confirmed)
                    .map(|p| p.pack_id)
                    .collect())
            })
            .await?;
            suspects.retain(|id, _| still.contains(id));
        }
        let was_missing: HashSet<PackId> = indexed
            .iter()
            .filter(|p| p.missing)
            .map(|p| p.pack_id)
            .collect();
        for (id, reason) in &suspects {
            if was_missing.contains(id) {
                out.still_damaged += 1;
            } else {
                tracing::warn!(destination = %destination.id(), pack = %id, reason, "damaged pack");
                out.damaged.push(dpack(id));
            }
        }
        let strict = Self::segments_complete(&repo).await?;
        let (cache, marks, recovered, now) = (
            repo.cache.clone(),
            suspects.keys().copied().collect::<Vec<_>>(),
            out.recovered
                .iter()
                .map(|p| PackId(*p.as_bytes()))
                .collect::<Vec<_>>(),
            self.d.clock.now(),
        );
        let (lost, damaged_trees) = blocking(move || {
            let mut cache = lock(&cache);
            for id in &marks {
                cache.mark_pack_missing(id, true).map_err(dedup_error)?;
            }
            for id in &recovered {
                cache.mark_pack_missing(id, false).map_err(dedup_error)?;
            }
            if let Some(last) = last {
                cache
                    .set_meta(CURSOR, &last.to_hex())
                    .map_err(dedup_error)?;
            }
            cache
                .set_meta(
                    LAST_CHECK,
                    &now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                )
                .map_err(dedup_error)?;
            Ok((
                cache.lost_chunks(strict).map_err(dedup_error)?.len() as u64,
                cache.damaged_trees(strict).map_err(dedup_error)?,
            ))
        })
        .await?;
        out.lost_chunks = lost;
        out.damaged_trees = damaged_trees.into_iter().map(|(name, _)| name).collect();
        tracing::info!(
            destination = %destination.id(),
            packs = out.packs,
            checked = out.checked,
            bytes = out.bytes,
            deep = out.deep,
            damaged = out.damaged.len(),
            lost = out.lost_chunks,
            "packs checked"
        );
        Ok(Some(out))
    }

    /// See [`arka_application::storage::dedup::DedupRepositories::verify_tree`].
    pub(super) async fn verify_tree_impl(
        &self,
        destination: &Destination,
        file: &RepositoryPath,
        expected: &Sha256,
        ctx: &TransferContext,
    ) -> Result<Option<TreeHealth>, StoreError> {
        let repo = match self.open(destination, false).await {
            Ok(Some(repo)) => repo,
            Ok(None) => return Ok(None),
            Err(e) => return Err(open_error(e)),
        };
        if ctx.is_cancelled() {
            return Err(io("cancelled"));
        }
        let object = key(file.as_str())?;
        let bytes = match read_all(&*repo.objects, &object).await {
            Ok(bytes) => bytes,
            Err(StoreError::NotFound(_)) => return Ok(Some(TreeHealth::Missing)),
            Err(e) => return Err(e),
        };
        let (bytes, actual) = blocking(move || {
            let actual = hex_sha(&bytes);
            Ok((bytes, actual))
        })
        .await?;
        if actual != expected.as_str() {
            let actual = Sha256::new(&actual).map_err(|e| io(e.to_string()))?;
            return Ok(Some(TreeHealth::Corrupt { actual }));
        }
        let strict = Self::segments_complete(&repo).await?;
        let (cache, name) = (repo.cache.clone(), file.as_str().to_owned());
        let counted =
            blocking(move || lock(&cache).tree_lost(&name, strict).map_err(dedup_error)).await?;
        let lost = match counted {
            Some(n) => n,
            None => {
                // A tree the cache has not counted yet: counted now, if it can be read.
                let plain = match repo.crypto.open_bytes(object.as_str(), bytes).await {
                    Ok(plain) => plain,
                    Err(StoreError::Locked(_)) => return Ok(Some(TreeHealth::Intact)),
                    Err(e) => return Err(e),
                };
                let scratch = self.scratch_dir(destination.id()).join("check");
                tokio::fs::create_dir_all(&scratch)
                    .await
                    .map_err(|e| io(format!("{}: {e}", scratch.display())))?;
                let (cache, name) = (repo.cache.clone(), file.as_str().to_owned());
                blocking(move || {
                    let path = scratch.join(format!("{}.tree.zst", uuid::Uuid::now_v7()));
                    let _guard = Temp(path.clone());
                    std::fs::write(&path, plain).map_err(|e| io(e.to_string()))?;
                    let db = scratch.join(format!("{}.sqlite", uuid::Uuid::now_v7()));
                    let _db = Temp(db.clone());
                    let reader = TreeReader::open(
                        BufReader::new(File::open(&path).map_err(|e| io(e.to_string()))?),
                        &db,
                    )
                    .map_err(dedup_error)?;
                    let mut chunks = BTreeSet::new();
                    reader
                        .for_each_chunk(|c| {
                            chunks.insert(c);
                        })
                        .map_err(dedup_error)?;
                    drop(reader);
                    let mut cache = lock(&cache);
                    cache.add_tree(&name, None, chunks).map_err(dedup_error)?;
                    Ok(cache
                        .tree_lost(&name, strict)
                        .map_err(dedup_error)?
                        .unwrap_or(0))
                })
                .await?
            }
        };
        Ok(Some(if lost > 0 {
            TreeHealth::Damaged { lost_chunks: lost }
        } else {
            TreeHealth::Intact
        }))
    }

    /// See [`arka_application::storage::dedup::DedupRepositories::repair`].
    pub(super) async fn repair_impl(
        &self,
        target: &Destination,
        sources: &[Destination],
        ctx: &TransferContext,
    ) -> Result<RepairOutcome, ReplicateError> {
        let mut ids = vec![target.id()];
        ids.extend(
            sources
                .iter()
                .map(Destination::id)
                .filter(|id| *id != target.id()),
        );
        // A compaction of the repository gives it up (it goes on later).
        if let Some(prune) = lock(&self.pruning).get(&target.id()) {
            prune.cancel();
        }
        if !self.d.destination_locks.acquire(&ids, &ctx.cancel).await {
            return Err(ReplicateError::Cancelled);
        }
        let result = self.repair_holding(target, sources, ctx).await;
        self.d.destination_locks.release(&ids);
        match &result {
            Ok(outcome) => tracing::info!(
                destination = %target.id(),
                lost = outcome.lost_chunks,
                repaired = outcome.repaired_chunks,
                bytes = outcome.bytes_written,
                "repository repaired"
            ),
            Err(e) => {
                tracing::warn!(destination = %target.id(), error = %e, "repository not repaired");
            }
        }
        result
    }

    async fn repair_holding(
        &self,
        target: &Destination,
        sources: &[Destination],
        ctx: &TransferContext,
    ) -> Result<RepairOutcome, ReplicateError> {
        let repo = match self.open(target, false).await {
            Ok(Some(repo)) => repo,
            Ok(None) => return Ok(RepairOutcome::default()),
            Err(e) => return Err(ReplicateError::Target(e)),
        };
        if repo.crypto.encrypted != target.encryption().is_some() {
            return Err(ReplicateError::Target(DedupOpenError::EncryptionChanged(
                repo.crypto.encrypted,
            )));
        }
        let objects = repo.objects.clone();
        match self
            .d
            .repository_locks
            .acquire(
                &*objects,
                &self.d.owner,
                RepositoryLockKind::Write,
                self.d.clock.now(),
            )
            .await
            .map_err(|e| ReplicateError::Target(e.into()))?
        {
            LockOutcome::Acquired => {}
            LockOutcome::Held(holder) => {
                return Err(ReplicateError::Target(DedupOpenError::InUse(holder.host)));
            }
        }
        let refresher = CancellationToken::new();
        spawn_refresher(
            self.d.repository_locks.clone(),
            objects.clone(),
            self.d.owner.clone(),
            self.d.clock.clone(),
            RepositoryLockKind::Write,
            refresher.clone(),
        );
        let result = self.repair_locked(&repo, target, sources, ctx).await;
        refresher.cancel();
        if let Err(e) = self
            .d
            .repository_locks
            .release(&*objects, &self.d.owner)
            .await
        {
            tracing::warn!(error = %e, "repository lock not released (it expires in 30 min)");
        }
        result
    }

    async fn repair_locked(
        &self,
        repo: &Repo,
        target: &Destination,
        sources: &[Destination],
        ctx: &TransferContext,
    ) -> Result<RepairOutcome, ReplicateError> {
        let dst = |e: StoreError| ReplicateError::Target(DedupOpenError::Store(e));
        let scratch = self.scratch_dir(target.id()).join("repair");
        let listing = Listing::of(
            repo.objects
                .list(&ObjectPrefix::root())
                .await
                .map_err(dst)?,
        );
        if let Err(e) = self.reconcile_trees(repo, &listing.trees, &scratch).await {
            tracing::info!(destination = %target.id(), error = %e, "trees not reconciled before the repair");
        }
        let strict = Self::segments_complete(repo).await.map_err(dst)?;
        let cache = repo.cache.clone();
        let lost = blocking(move || lock(&cache).lost_chunks(strict).map_err(dedup_error))
            .await
            .map_err(dst)?;
        let mut out = RepairOutcome {
            lost_chunks: lost.len() as u64,
            ..RepairOutcome::default()
        };
        let mut remaining: BTreeSet<ChunkId> = lost.into_iter().collect();
        for source in sources.iter().filter(|s| s.id() != target.id()) {
            if remaining.is_empty() {
                break;
            }
            if ctx.is_cancelled() {
                return Err(ReplicateError::Cancelled);
            }
            let from = match self.open(source, false).await {
                Ok(Some(repo)) => repo,
                Ok(None) => continue,
                Err(e) => {
                    tracing::info!(source = %source.id(), error = %e, "not a source for the repair");
                    continue;
                }
            };
            let (cache, wanted) = (
                from.cache.clone(),
                remaining.iter().copied().collect::<Vec<_>>(),
            );
            let wanted: Vec<ChunkId> = match blocking(move || {
                let cache = lock(&cache);
                let mut out = Vec::new();
                for id in wanted {
                    if cache.contains(&id).map_err(dedup_error)? {
                        out.push(id);
                    }
                }
                Ok(out)
            })
            .await
            {
                Ok(w) => w,
                Err(e) => {
                    tracing::info!(source = %source.id(), error = %e, "not a source for the repair");
                    continue;
                }
            };
            if wanted.is_empty() {
                continue;
            }
            if from.crypto.encrypted && !from.crypto.can_open().await {
                out.locked_sources.push(source.id());
                continue;
            }
            match self
                .copy_chunks(&from, source, repo, &wanted, &scratch, ctx)
                .await
            {
                Ok(written) => {
                    let pack_bytes: u64 = written.iter().map(|p| p.stored_size).sum();
                    let segment = self.commit_packs(repo, &written).await.map_err(dst)?;
                    out.bytes_written += pack_bytes + segment;
                    out.repaired_chunks += wanted.len() as u64;
                    out.sources.push(source.id());
                    for id in &wanted {
                        remaining.remove(id);
                    }
                }
                Err(ReplicateError::Cancelled) => return Err(ReplicateError::Cancelled),
                Err(ReplicateError::Source(StoreError::Locked(_))) => {
                    out.locked_sources.push(source.id());
                }
                Err(ReplicateError::Source(e)) => {
                    // Another source may have them.
                    tracing::warn!(source = %source.id(), error = %e, "chunks not read for the repair");
                }
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }
}
