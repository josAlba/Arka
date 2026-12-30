//! Reading versions (ADR-013 §7): [`DedupEntries`] serves the files of a deduplicated
//! version chunk by chunk, and [`FormatVersionReader`] is the one [`VersionReader`] of the
//! app for both formats.
//!
//! A file is read only from the packs that hold its chunks (a byte range of each pack, in
//! place on a volume), so restoring a selection never downloads the rest. Every chunk is
//! decompressed (zstd checks its own checksum) and, when this installation has the key of
//! its epoch, checked against its HMAC; at the end of each file its SHA-256 must be the one
//! of the tree, or the read fails (and the atomic write of the restore discards the file).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use arka_application::ports::{
    ArchiveEntries, ArchiveEntryInfo, ArchiveEntryKind, ArchiveError, ArchiveReader, StoreError,
    TransferContext, VersionManifest, VersionReader,
};
use arka_application::storage::dedup::DedupRepositories;
use arka_application::storage::ports::{DestinationRepository, DestinationStores};
use arka_dedup::cache::ChunkLocation;
use arka_dedup::pack::{KIND_FILE_DATA, PackEntry, decode_blob};
use arka_dedup::repo::pack_path;
use arka_dedup::tree::TreeReader;
use arka_dedup::{ChunkId, KeyId, Keys};
use arka_domain::catalog::{BackupVersion, CopyState, RepositoryPath};
use arka_domain::shared::Sha256;
use async_trait::async_trait;
use futures::TryStreamExt;
use futures::io::AsyncRead;
use sha2::Digest;
use tokio_util::sync::CancellationToken;

use super::readers::ReadLease;
use super::repo::{Repo, blocking, dedup_error, key, lock};

/// Up to this many packs are checked one by one when a version is opened; more, with one
/// listing.
const STAT_LIMIT: usize = 64;

/// The content of a file of the tree.
#[derive(Debug, Clone)]
struct FileContent {
    chunks: Vec<ChunkId>,
    sha256: String,
}

/// An open deduplicated version.
pub(crate) struct DedupEntries {
    entries: Vec<ArchiveEntryInfo>,
    /// The content of each entry that is a file.
    contents: Vec<Option<FileContent>>,
    repo: Repo,
    locations: Arc<HashMap<ChunkId, ChunkLocation>>,
    /// The keys of the epochs this installation knows (HMAC of each chunk).
    keys: Arc<HashMap<KeyId, Keys>>,
    files: u64,
    /// The operation the read belongs to: a cancelled restore or export stops fetching.
    cancel: CancellationToken,
    /// The read of the repository: no compaction while the version or a reader of one of
    /// its files lives.
    reading: Arc<ReadLease>,
}

fn corrupt(message: impl Into<String>) -> ArchiveError {
    ArchiveError::Corrupt(message.into())
}

fn store(e: StoreError) -> ArchiveError {
    match e {
        StoreError::DiskFull(m) => ArchiveError::DiskFull(m),
        StoreError::Locked(id) => ArchiveError::Locked(id),
        other => ArchiveError::Io(other.to_string()),
    }
}

/// A relative path of the tree that cannot escape the folder it is restored to. `\` and `:`
/// are ordinary characters on Linux and macOS (Maildir names have a `:`); only Windows reads
/// them as separators, drives or streams.
fn safe(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\0')
        && !(cfg!(windows) && path.contains(['\\', ':']))
        && path
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..")
}

impl DedupEntries {
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn open(
        repo: Repo,
        tree: &RepositoryPath,
        expected: &Sha256,
        keys: HashMap<KeyId, Keys>,
        scratch: &Path,
        reading: ReadLease,
        cancel: CancellationToken,
    ) -> Result<Self, ArchiveError> {
        tokio::fs::create_dir_all(scratch)
            .await
            .map_err(|e| ArchiveError::Io(e.to_string()))?;
        let object = key(tree.as_str()).map_err(store)?;
        // The tree, checked against the registry before anything is trusted (decrypted
        // first when the destination encrypts: the registry has the SHA-256 of the clear
        // tree).
        let (compressed, guard) = match repo.fetch_plain(&object, scratch, &cancel).await {
            Ok(found) => found,
            Err(StoreError::NotFound(_)) => {
                return Err(corrupt(format!(
                    "el árbol `{}` no está en el destino",
                    tree.file_name()
                )));
            }
            Err(e) => return Err(store(e)),
        };
        let db = scratch.join(format!("{}.sqlite", uuid::Uuid::now_v7()));
        let source = compressed.clone();
        let expected_hex = expected.as_str().to_owned();
        let read = tokio::task::spawn_blocking(move || {
            let actual = crate::ops::hash_file(&source).map_err(ArchiveError::Io)?;
            if actual != expected_hex {
                return Err(corrupt(
                    "su SHA-256 no coincide con el registro: el árbol está dañado",
                ));
            }
            let file = std::fs::File::open(&source).map_err(|e| ArchiveError::Io(e.to_string()))?;
            let reader = TreeReader::open(std::io::BufReader::new(file), &db)
                .map_err(|e| corrupt(e.to_string()))?;
            // The rows are read once and only what the entries need is kept: a version of a
            // million files does not keep a second copy of its tree in memory.
            let mut entries = Vec::new();
            let mut contents = Vec::new();
            let mut needed: HashSet<ChunkId> = HashSet::new();
            let mut files = 0u64;
            reader
                .for_each_file(|row| {
                    if !safe(&row.path) {
                        return Err(arka_dedup::DedupError::Corrupt {
                            what: "tree",
                            reason: format!("ruta no válida en el árbol: {}", row.path),
                        });
                    }
                    let path = format!("files/{}", row.path);
                    let modified = row.mtime.and_then(|secs| {
                        arka_time::from_unix(
                            secs,
                            i32::try_from(row.mtime_nsec.unwrap_or(0)).unwrap_or(0),
                        )
                    });
                    let unix_mode = row.mode.and_then(|m| u32::try_from(m).ok());
                    let size = u64::try_from(row.size).unwrap_or(0);
                    match (row.kind.as_str(), row.chunks) {
                        ("dir", _) => {
                            entries.push(ArchiveEntryInfo {
                                path,
                                kind: ArchiveEntryKind::Dir,
                                size: 0,
                                modified,
                                unix_mode,
                            });
                            contents.push(None);
                        }
                        ("symlink", _) => {
                            if let Some(target) = row.symlink_target {
                                entries.push(ArchiveEntryInfo {
                                    path,
                                    kind: ArchiveEntryKind::Symlink { target },
                                    size: 0,
                                    modified,
                                    unix_mode,
                                });
                                contents.push(None);
                            }
                        }
                        (_, Some(chunks)) => {
                            let sha256 =
                                row.sha256.ok_or_else(|| arka_dedup::DedupError::Corrupt {
                                    what: "tree",
                                    reason: format!("{}: sin SHA-256", row.path),
                                })?;
                            needed.extend(chunks.iter().copied());
                            entries.push(ArchiveEntryInfo {
                                path,
                                kind: ArchiveEntryKind::File,
                                size,
                                modified,
                                unix_mode,
                            });
                            contents.push(Some(FileContent { chunks, sha256 }));
                            files += 1;
                        }
                        // Files that vanished or could not be read: not in the version.
                        _ => {}
                    }
                    Ok(())
                })
                .map_err(|e| corrupt(e.to_string()))?;
            Ok((entries, contents, needed, files))
        })
        .await
        .map_err(|e| ArchiveError::Io(e.to_string()));
        drop(guard);
        let (entries, contents, needed, files) = read??;
        // Every chunk is indexed in a present pack.
        let cache = repo.cache.clone();
        let wanted: Vec<ChunkId> = needed.into_iter().collect();
        let (locations, missing) = blocking(move || {
            let cache = lock(&cache);
            let mut found = HashMap::with_capacity(wanted.len());
            let mut missing = 0u64;
            for id in wanted {
                match cache.locate(&id).map_err(dedup_error)? {
                    Some(location) => {
                        found.insert(id, location);
                    }
                    None => missing += 1,
                }
            }
            Ok((found, missing))
        })
        .await
        .map_err(store)?;
        if missing > 0 {
            return Err(corrupt(format!(
                "{missing} fragmentos de la versión no están en el índice del repositorio"
            )));
        }
        let packs: HashMap<_, u64> = locations.values().map(|l| (l.pack_id, 0)).collect();
        check_packs(&repo, packs.keys().copied().collect()).await?;
        Ok(Self {
            entries,
            contents,
            repo,
            locations: Arc::new(locations),
            keys: Arc::new(keys),
            files,
            cancel,
            reading: Arc::new(reading),
        })
    }
}

/// Every pack the version needs is in the destination.
async fn check_packs(repo: &Repo, packs: Vec<arka_dedup::PackId>) -> Result<(), ArchiveError> {
    let missing: Vec<String> = if packs.len() <= STAT_LIMIT {
        let mut missing = Vec::new();
        for p in packs {
            let k = repo.pack_key(&p).map_err(store)?;
            if repo.objects.stat(&k).await.map_err(store)?.is_none() {
                missing.push(k.as_str().to_owned());
            }
        }
        missing
    } else {
        let listed: HashSet<String> = repo
            .objects
            .list(
                &arka_application::storage::objects::ObjectPrefix::new(arka_dedup::repo::PACKS_DIR)
                    .map_err(store)?,
            )
            .await
            .map_err(store)?
            .into_iter()
            .map(|o| o.key.as_str().to_owned())
            .collect();
        packs
            .iter()
            .map(|p| pack_path(p, repo.crypto.encrypted))
            .filter(|k| !listed.contains(k))
            .collect()
    };
    if missing.is_empty() {
        Ok(())
    } else {
        Err(corrupt(format!(
            "faltan {} paquetes de la versión en el destino",
            missing.len()
        )))
    }
}

/// The state of the read of one file.
struct FileRead {
    repo: Repo,
    locations: Arc<HashMap<ChunkId, ChunkLocation>>,
    keys: Arc<HashMap<KeyId, Keys>>,
    chunks: Vec<ChunkId>,
    next: usize,
    hasher: sha2::Sha256,
    expected: String,
    path: String,
    cancel: CancellationToken,
    _reading: Arc<ReadLease>,
}

async fn next_chunk(mut st: FileRead) -> Result<Option<(Vec<u8>, FileRead)>, std::io::Error> {
    if st.cancel.is_cancelled() {
        return Err(std::io::Error::other("cancelled"));
    }
    let Some(id) = st.chunks.get(st.next).copied() else {
        let actual = arka_dedup::hex::encode(&st.hasher.clone().finalize());
        if actual != st.expected {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "{}: el SHA-256 de lo leído no coincide con el de la versión",
                    st.path
                ),
            ));
        }
        return Ok(None);
    };
    st.next += 1;
    let location = *st.locations.get(&id).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{}: un fragmento no está en el índice", st.path),
        )
    })?;
    let blob = st.repo.read_blob(&location, &st.cancel).await?;
    if st.cancel.is_cancelled() {
        return Err(std::io::Error::other("cancelled"));
    }
    let keys = st.keys.clone();
    let path = st.path.clone();
    let data = tokio::task::spawn_blocking(move || {
        let entry = PackEntry {
            id,
            kind: KIND_FILE_DATA,
            flags: location.flags,
            offset: location.offset,
            stored_len: location.stored_len,
            raw_len: location.raw_len,
        };
        let data = decode_blob(&entry, &blob)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        if let Some(keys) = keys.get(&location.key_id)
            && !keys.verify(&id, &data)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{path}: un fragmento no coincide con su identificador"),
            ));
        }
        Ok(data)
    })
    .await
    .map_err(std::io::Error::other)??;
    st.hasher.update(&data);
    Ok(Some((data, st)))
}

#[async_trait]
impl ArchiveEntries for DedupEntries {
    fn entries(&self) -> &[ArchiveEntryInfo] {
        &self.entries
    }

    async fn read(&self, index: usize) -> Result<Box<dyn AsyncRead + Unpin + Send>, ArchiveError> {
        let content = self
            .contents
            .get(index)
            .and_then(Option::as_ref)
            .ok_or_else(|| ArchiveError::Io(format!("entry {index} is not a file")))?;
        let state = FileRead {
            repo: self.repo.clone(),
            locations: self.locations.clone(),
            keys: self.keys.clone(),
            chunks: content.chunks.clone(),
            next: 0,
            hasher: sha2::Sha256::new(),
            expected: content.sha256.clone(),
            path: self
                .entries
                .get(index)
                .map(|e| e.path.clone())
                .unwrap_or_default(),
            cancel: self.cancel.clone(),
            _reading: self.reading.clone(),
        };
        let stream = futures::stream::try_unfold(state, next_chunk);
        Ok(Box::new(Box::pin(stream).into_async_read()))
    }

    async fn manifest(&self) -> Result<Option<VersionManifest>, ArchiveError> {
        Ok(Some(VersionManifest {
            kind: "files".into(),
            files: Some(self.files),
            ..VersionManifest::default()
        }))
    }
}

/// The [`VersionReader`] of the app: zips through the [`ArchiveReader`], deduplicated
/// versions through their repository (the first destination that holds an available copy
/// and is connected, the primary first).
pub struct FormatVersionReader {
    zip: Arc<dyn ArchiveReader>,
    dedup: Arc<dyn DedupRepositories>,
    destinations: Arc<dyn DestinationRepository>,
    stores: Arc<dyn DestinationStores>,
}

impl FormatVersionReader {
    #[must_use]
    pub fn new(
        zip: Arc<dyn ArchiveReader>,
        dedup: Arc<dyn DedupRepositories>,
        destinations: Arc<dyn DestinationRepository>,
        stores: Arc<dyn DestinationStores>,
    ) -> Self {
        Self {
            zip,
            dedup,
            destinations,
            stores,
        }
    }
}

#[async_trait]
impl VersionReader for FormatVersionReader {
    async fn open(
        &self,
        version: &BackupVersion,
        local: Option<&Path>,
        ctx: &TransferContext,
    ) -> Result<Box<dyn ArchiveEntries>, ArchiveError> {
        if !version.format().is_dedup() {
            let local = local.ok_or_else(|| {
                ArchiveError::Io("the zip of the version is not on this computer".into())
            })?;
            return self.zip.open(local).await;
        }
        let mut copies: Vec<_> = version
            .copies()
            .iter()
            .filter(|c| matches!(c.state(), CopyState::Available))
            .collect();
        copies.sort_by_key(|c| !c.is_primary());
        let mut last = ArchiveError::Io(format!(
            "ningún destino con la versión `{}` está conectado",
            version.file().file_name()
        ));
        for copy in copies {
            let Ok(Some(destination)) = self.destinations.get(copy.destination()).await else {
                continue;
            };
            if destination.is_removed() {
                continue;
            }
            let Ok(store) = self.stores.store(&destination).await else {
                continue;
            };
            if !store.status().await.is_ok_and(|s| s.mounted) {
                continue;
            }
            match self
                .dedup
                .open_version(
                    &destination,
                    &version.copy_file(destination.id()),
                    version.sha256(),
                    ctx,
                )
                .await
            {
                Ok(entries) => return Ok(entries),
                Err(e) => {
                    tracing::warn!(destination = %destination.id(), error = %e, "version not readable here");
                    last = e;
                }
            }
        }
        Err(last)
    }
}
