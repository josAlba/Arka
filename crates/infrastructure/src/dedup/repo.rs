//! One repository as this computer sees it: its objects, its `repo.json` and its local
//! index cache, brought up to date with the segments of the destination.
//!
//! In a destination that encrypts (SDD §16.4), every pack, segment, tree and `key.age` is
//! an `age` file for the **public** key of the destination ([`RepoCrypto`]): writing never
//! needs the password; reading asks [`DestinationKeys`] for the unlocked identity and
//! answers `destination_locked` without it.

use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use arka_application::ports::{StoreError, TransferContext};
use arka_application::storage::crypto::{DestinationKeys, MacCheck, MetaMacKey, check_meta_mac};
use arka_application::storage::objects::{ObjectKey, ObjectPrefix, RepositoryObjects};
use arka_application::storage::ports::DestinationStores;
use arka_dedup::cache::{ChunkLocation, IndexCache};
use arka_dedup::crypto::{HEADER_MAX, HEADER_PROBE, Opener, Sealer, SparseReader, Window};
use arka_dedup::repo::{AGE_SUFFIX, INDEX_DIR, RECOVERY_FILE, REPO_FILE, RepoConfig, pack_path};
use arka_dedup::segment::Segment;
use arka_dedup::{DedupError, FORMAT_VERSION, PackId};
use arka_domain::shared::DestinationId;
use arka_domain::storage::{Destination, KeyId};
use arka_time::Timestamp;
use futures::AsyncReadExt;
use secrecy::ExposeSecret;
use tokio::io::{AsyncReadExt as _, AsyncSeekExt};
use tokio_util::sync::CancellationToken;

/// Largest small object read whole (`repo.json`, a segment).
const MAX_SMALL: u64 = 4 * 1024 * 1024 * 1024;

/// What `.arka/dedup/RECOVERY.md` says (ADR-013 §8, SDD §16.4).
pub(crate) const RECOVERY: &str = "\
# Copias incrementales de Arka / Arka incremental backups

## Español

Esta carpeta guarda las copias incrementales (deduplicadas) de Arka: paquetes de fragmentos \
(`packs/`), el índice (`index/`) y, en la carpeta de cada tarea (`<servidor>/<tarea>/`), el \
árbol de cada versión (`*.tree.zst`). Los ficheros no están enteros en ningún sitio: hace \
falta una herramienta que los reconstruya. Si el destino está cifrado (`*.age`), hace falta \
además su contraseña o las 24 palabras de su clave de recuperación.

Para recuperar sin Arka usa `arka-restore`, una herramienta gratuita de línea de órdenes:

- Descárgala de las releases de Arka: https://github.com/josAlba/Arka/releases \
  (`arka-restore-macos-universal`, `arka-restore-windows-x86_64.exe` o \
  `arka-restore-linux-x86_64`).
- En los discos y pendrives también hay una copia en `.arka/dedup/tools/`. **Antes de \
  ejecutarla, comprueba su SHA-256** contra `SHA256SUMS.txt` de la release: cualquiera \
  que pueda escribir en este destino podría haberla cambiado. Calcula la huella con \
  `shasum -a 256 <fichero>` (macOS), `sha256sum <fichero>` (Linux) o \
  `Get-FileHash <fichero>` (Windows) y búscala en `SHA256SUMS.txt`. Si no aparece, no la \
  ejecutes: descárgala de la release.
- Compara también con `SHA256SUMS.txt` lo que descargues.

Con `<carpeta>` la raíz de este destino (la que contiene `.arka/`; un destino remoto se \
descarga antes entero, por ejemplo con `rclone`):

```
arka-restore list <carpeta>                                  # tareas y versiones
arka-restore ls <carpeta> <versión> [ruta]                   # ficheros de una versión
arka-restore restore <carpeta> <versión> <destino> [--include <patrón>]
arka-restore check <carpeta> [--read-data] [--rebuild-index] # comprobar el repositorio
```

`arka-restore --help` explica todas las opciones. El formato es abierto: \
`docs/format/arka-dedup-1.md` en https://github.com/josAlba/Arka

## English

This folder holds Arka's incremental (deduplicated) backups: packs of chunks (`packs/`), \
the index (`index/`) and, in the folder of each task (`<server>/<task>/`), the tree of each \
version (`*.tree.zst`). Files are not stored whole anywhere: a tool has to rebuild them. If \
the destination is encrypted (`*.age`), you also need its password or the 24 words of its \
recovery key.

To recover without Arka use `arka-restore`, a free command-line tool: download it from \
Arka's releases (https://github.com/josAlba/Arka/releases) and check its SHA-256 against \
the release's `SHA256SUMS.txt`. On disks and pen drives there is also a copy in \
`.arka/dedup/tools/`: **check its SHA-256 against `SHA256SUMS.txt` before running it** \
(`shasum -a 256`, `sha256sum` or `Get-FileHash`), since anyone who can write to this \
destination could have replaced it; if the hash is not listed, do not run it. \
With `<folder>` the root of this destination (the one holding `.arka/`; download a remote \
destination entirely first, e.g. with `rclone`), run the commands above (`list`, `ls`, \
`restore`, `check`); `arka-restore --help` explains every option. The format is open: \
`docs/format/arka-dedup-1.md` in https://github.com/josAlba/Arka
";

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A format error as a store error.
pub(crate) fn dedup_error(e: DedupError) -> StoreError {
    match e {
        DedupError::Io(e) if e.kind() == std::io::ErrorKind::StorageFull => {
            StoreError::DiskFull(e.to_string())
        }
        other => StoreError::Io(other.to_string()),
    }
}

/// A temporary file removed when dropped.
pub(crate) struct Temp(pub(crate) PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Opens the identity of a destination when a read needs it.
pub(crate) struct Unlocker {
    pub keys: Arc<DestinationKeys>,
    pub stores: Arc<dyn DestinationStores>,
    pub destination: Destination,
}

/// How the objects of a repository are encrypted (SDD §16.4).
pub(crate) struct RepoCrypto {
    destination: DestinationId,
    /// The repository encrypts (`repo.json`): every object but `repo.json`, `RECOVERY.md`
    /// and the locks is an `age` file.
    pub encrypted: bool,
    /// Encrypts for the current public key of the destination, and that key (`None`: the
    /// destination does not encrypt now).
    sealer: Option<(Sealer, KeyId)>,
    unlocker: Option<Unlocker>,
    opener: tokio::sync::Mutex<Option<Arc<Opener>>>,
}

impl RepoCrypto {
    /// The crypto of a repository of `destination` (`encrypted`: what its `repo.json` says).
    pub(crate) fn of(
        destination: &Destination,
        encrypted: bool,
        unlocker: Option<Unlocker>,
    ) -> Result<Self, StoreError> {
        let sealer = match destination.encryption() {
            Some(e) => Some((
                Sealer::new([e.recipient.as_str()]).map_err(dedup_error)?,
                e.key.clone(),
            )),
            None => None,
        };
        Ok(Self {
            destination: destination.id(),
            encrypted,
            sealer,
            unlocker,
            opener: tokio::sync::Mutex::new(None),
        })
    }

    /// The key of the destination new objects are encrypted with (`None`: in clear).
    pub(crate) fn seal_key(&self) -> Option<KeyId> {
        if self.encrypted {
            self.sealer.as_ref().map(|(_, k)| k.clone())
        } else {
            None
        }
    }

    fn locked(&self) -> StoreError {
        StoreError::Locked(self.destination.to_string())
    }

    /// The unlocked identity of the destination: `StoreError::Locked` without it.
    pub(crate) async fn opener(&self) -> Result<Arc<Opener>, StoreError> {
        let mut cached = self.opener.lock().await;
        if let Some(opener) = cached.as_ref() {
            return Ok(opener.clone());
        }
        let unlocker = self.unlocker.as_ref().ok_or_else(|| self.locked())?;
        let store = unlocker.stores.store(&unlocker.destination).await?;
        let identity = match unlocker.keys.identity(&unlocker.destination, &*store).await {
            Ok(Some(identity)) => identity,
            Ok(None) => return Err(self.locked()),
            Err(e) => return Err(StoreError::Io(format!("keys not read: {e}"))),
        };
        let text = identity.secret().expose_secret().to_owned();
        let opener = Arc::new(
            blocking(move || Opener::from_identity_file(&text).map_err(dedup_error)).await?,
        );
        *cached = Some(opener.clone());
        Ok(opener)
    }

    /// Whether the identity can be had now without asking (unlocked or remembered).
    pub(crate) async fn can_open(&self) -> bool {
        self.opener().await.is_ok()
    }

    /// The MAC key for what this installation writes now (format §3.1): `None` if it never
    /// had the identity of the destination.
    pub(crate) async fn mac_key(&self) -> Option<MetaMacKey> {
        let unlocker = self.unlocker.as_ref()?;
        unlocker.keys.mac_key(self.destination).await
    }

    /// The MAC of `bytes` under `name`, if this installation has a MAC key.
    pub(crate) async fn meta_mac(&self, name: &str, bytes: &[u8]) -> Option<String> {
        let key = self.mac_key().await?;
        let unlocker = self.unlocker.as_ref()?;
        Some(unlocker.keys.encryptor().meta_mac(&key, name, bytes))
    }

    /// Checks the MAC of `name` (`mac`: the content of its `.mac`, if any) with the identity
    /// of the destination (`StoreError::Locked` without it).
    pub(crate) async fn check_mac(
        &self,
        name: &str,
        bytes: &[u8],
        mac: Option<&[u8]>,
    ) -> Result<MacCheck, StoreError> {
        let unlocker = self.unlocker.as_ref().ok_or_else(|| self.locked())?;
        let store = unlocker.stores.store(&unlocker.destination).await?;
        let identity = match unlocker.keys.identity(&unlocker.destination, &*store).await {
            Ok(Some(identity)) => identity,
            Ok(None) => return Err(self.locked()),
            Err(e) => return Err(StoreError::Io(format!("keys not read: {e}"))),
        };
        Ok(check_meta_mac(
            &**unlocker.keys.encryptor(),
            &identity,
            name,
            bytes,
            mac,
        ))
    }

    fn sealer(&self) -> Result<&Sealer, StoreError> {
        self.sealer.as_ref().map(|(s, _)| s).ok_or_else(|| {
            StoreError::Unavailable(
                "the repository is encrypted and its destination no longer encrypts".into(),
            )
        })
    }

    /// Encrypts `bytes` when the repository encrypts.
    pub(crate) async fn seal_bytes(&self, bytes: Vec<u8>) -> Result<Vec<u8>, StoreError> {
        if !self.encrypted {
            return Ok(bytes);
        }
        let sealer = self.sealer()?.clone();
        blocking(move || sealer.seal_bytes(&bytes).map_err(dedup_error)).await
    }

    /// Encrypts the file `path` next to it (`<path>.age`) when the repository encrypts:
    /// the file to upload, its SHA-256 and its size. In clear, `None`.
    pub(crate) async fn seal_file(
        &self,
        path: &Path,
    ) -> Result<Option<(PathBuf, [u8; 32], u64)>, StoreError> {
        if !self.encrypted {
            return Ok(None);
        }
        let sealer = self.sealer()?.clone();
        let (input, output) = (path.to_path_buf(), arka_dedup::crypto::sealed_path(path));
        let sealed = blocking({
            let output = output.clone();
            move || sealer.seal_file(&input, &output).map_err(dedup_error)
        })
        .await?;
        Ok(Some((output, sealed.sha256, sealed.size)))
    }

    /// Decrypts a whole (small) object when it is an `age` file (`name` ends in `.age`).
    pub(crate) async fn open_bytes(
        &self,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<Vec<u8>, StoreError> {
        if !name.ends_with(AGE_SUFFIX) {
            return Ok(bytes);
        }
        let opener = self.opener().await?;
        blocking(move || opener.open_bytes(&bytes).map_err(dedup_error)).await
    }
}

/// Runs `f` in a blocking thread.
pub(crate) async fn blocking<T, F>(f: F) -> Result<T, StoreError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, StoreError> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| StoreError::Io(format!("blocking task failed: {e}")))?
}

pub(crate) fn key(raw: &str) -> Result<ObjectKey, StoreError> {
    ObjectKey::new(raw)
}

/// Reads a whole (small) object.
pub(crate) async fn read_all(
    objects: &dyn RepositoryObjects,
    key: &ObjectKey,
) -> Result<Vec<u8>, StoreError> {
    let ctx = TransferContext::detached(CancellationToken::new());
    let mut reader = objects.get(key, &ctx).await?;
    let mut out = Vec::new();
    (&mut reader)
        .take(MAX_SMALL)
        .read_to_end(&mut out)
        .await
        .map_err(|e| StoreError::Io(format!("{key}: {e}")))?;
    Ok(out)
}

/// An open repository.
#[derive(Clone)]
pub(crate) struct Repo {
    pub objects: Arc<dyn RepositoryObjects>,
    pub repo_id: [u8; 16],
    pub cache: Arc<Mutex<IndexCache>>,
    pub crypto: Arc<RepoCrypto>,
}

impl Repo {
    /// The object of a pack.
    pub(crate) fn pack_key(&self, id: &PackId) -> Result<ObjectKey, StoreError> {
        key(&pack_path(id, self.crypto.encrypted))
    }

    /// The name of a new segment.
    pub(crate) fn segment_name(&self, created_at: i64) -> String {
        arka_dedup::segment::file_name(
            created_at,
            uuid::Uuid::now_v7().into_bytes(),
            self.crypto.encrypted,
        )
    }

    /// Reads a whole (small) object, decrypted.
    pub(crate) async fn read_plain(&self, object: &ObjectKey) -> Result<Vec<u8>, StoreError> {
        let bytes = read_all(&*self.objects, object).await?;
        self.crypto.open_bytes(object.as_str(), bytes).await
    }

    /// Writes a whole (small) object, encrypted when the repository encrypts (`name` is
    /// already the name it is stored with).
    pub(crate) async fn put_plain(
        &self,
        object: &ObjectKey,
        bytes: Vec<u8>,
    ) -> Result<u64, StoreError> {
        let bytes = self.crypto.seal_bytes(bytes).await?;
        let len = bytes.len() as u64;
        self.objects.put_bytes(object, bytes).await?;
        Ok(len)
    }

    /// An object as a clear local file: in place on a volume when it is in clear, otherwise
    /// downloaded (and decrypted) to `dir` (removed with the returned guard). The download
    /// streams to the file and stops as soon as `cancel` is cancelled.
    pub(crate) async fn fetch_plain(
        &self,
        object: &ObjectKey,
        dir: &Path,
        cancel: &CancellationToken,
    ) -> Result<(PathBuf, Option<Temp>), StoreError> {
        let sealed = object.as_str().ends_with(AGE_SUFFIX);
        let local = self.objects.local_path(object).filter(|p| p.is_file());
        if !sealed && let Some(local) = local {
            return Ok((local, None));
        }
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", dir.display())))?;
        let id = uuid::Uuid::now_v7();
        let (source, download) = match local {
            Some(local) => (local, None),
            None => {
                let path = dir.join(format!("{id}.download"));
                let guard = Temp(path.clone());
                self.download(object, &path, cancel).await?;
                (path, Some(guard))
            }
        };
        if !sealed {
            return Ok((source, download));
        }
        let opener = self.crypto.opener().await?;
        let path = dir.join(format!("{id}.plain"));
        let guard = Temp(path.clone());
        let output = path.clone();
        blocking(move || {
            opener
                .open_file(&source, &output)
                .map(|_| ())
                .map_err(dedup_error)
        })
        .await?;
        drop(download);
        Ok((path, Some(guard)))
    }

    /// Streams an object to `path` (as it is stored), checking `cancel` between buffers.
    pub(crate) async fn download(
        &self,
        object: &ObjectKey,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<(), StoreError> {
        use tokio::io::AsyncWriteExt;
        let ctx = TransferContext::detached(cancel.clone());
        let mut reader = self.objects.get(object, &ctx).await?;
        let mut file = tokio::fs::File::create(path)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", path.display())))?;
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            if cancel.is_cancelled() {
                return Err(StoreError::Io("cancelled".into()));
            }
            let n = futures::AsyncReadExt::read(&mut reader, &mut buf)
                .await
                .map_err(|e| StoreError::Io(format!("{object}: {e}")))?;
            if n == 0 {
                break;
            }
            file.write_all(buf.get(..n).unwrap_or_default())
                .await
                .map_err(|e| StoreError::Io(format!("{}: {e}", path.display())))?;
        }
        file.flush()
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", path.display())))?;
        Ok(())
    }

    /// The stored bytes of a blob, decrypted: a byte range of its pack (in place on a
    /// volume). In an encrypted pack only its header and the 64 KiB chunks that hold the
    /// blob are read and decrypted, never the whole pack (format §5).
    pub(crate) async fn read_blob(
        &self,
        location: &ChunkLocation,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, std::io::Error> {
        let object = self
            .pack_key(&location.pack_id)
            .map_err(std::io::Error::other)?;
        let (offset, len) = (u64::from(location.offset), u64::from(location.stored_len));
        let out = if self.crypto.encrypted {
            let opener = self.crypto.opener().await.map_err(std::io::Error::other)?;
            if let Some(path) = self.objects.local_path(&object) {
                tokio::task::spawn_blocking(move || {
                    let file = std::io::BufReader::new(std::fs::File::open(&path)?);
                    opener
                        .read_range(file, offset, len)
                        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
                })
                .await
                .map_err(std::io::Error::other)??
            } else {
                let size = location.pack_size;
                let probe = HEADER_PROBE.min(size);
                let mut header = self.range(&object, 0, probe, cancel).await?;
                let body = match arka_dedup::crypto::body_start(&header) {
                    Some(body) => body,
                    None => {
                        header = self.range(&object, 0, HEADER_MAX.min(size), cancel).await?;
                        arka_dedup::crypto::body_start(&header).ok_or_else(|| {
                            std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                format!("{object}: not an age file"),
                            )
                        })?
                    }
                };
                header.truncate(usize::try_from(body).unwrap_or(usize::MAX));
                let window = Window::of(body, offset, len, size);
                let chunks = self
                    .range(&object, window.start, window.end - window.start, cancel)
                    .await?;
                let reader = SparseReader::new(size)
                    .with_part(0, header)
                    .with_part(window.start, chunks);
                tokio::task::spawn_blocking(move || {
                    opener
                        .read_range(reader, offset, len)
                        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
                })
                .await
                .map_err(std::io::Error::other)??
            }
        } else if let Some(path) = self.objects.local_path(&object) {
            // In place on a volume of this computer.
            let mut file = tokio::fs::File::open(&path).await?;
            file.seek(SeekFrom::Start(offset)).await?;
            let mut out = Vec::with_capacity(location.stored_len as usize);
            (&mut file).take(len).read_to_end(&mut out).await?;
            out
        } else {
            self.range(&object, offset, len, cancel).await?
        };
        if out.len() as u64 != len {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                format!("blob truncated in pack {}", location.pack_id),
            ));
        }
        Ok(out)
    }

    /// `len` bytes of `object` from `offset`, as stored.
    async fn range(
        &self,
        object: &ObjectKey,
        offset: u64,
        len: u64,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, std::io::Error> {
        let ctx = TransferContext::detached(cancel.clone());
        let mut reader = self
            .objects
            .get_range(object, offset, len, &ctx)
            .await
            .map_err(std::io::Error::other)?;
        let mut out = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
        AsyncReadExt::read_to_end(&mut reader, &mut out).await?;
        Ok(out)
    }
}

/// Reads `repo.json` (`None`: there is no repository yet).
pub(crate) async fn read_config(
    objects: &dyn RepositoryObjects,
) -> Result<Option<RepoConfig>, StoreError> {
    match read_all(objects, &key(REPO_FILE)?).await {
        Ok(bytes) => RepoConfig::from_json(&bytes)
            .map(Some)
            .map_err(|e| StoreError::Io(format!("repo.json: {e}"))),
        Err(StoreError::NotFound(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Creates the repository: `repo.json` (written once) and `RECOVERY.md`. `encrypted`: the
/// destination encrypts (then every object but those two and the locks is an `age` file).
pub(crate) async fn initialise(
    objects: &dyn RepositoryObjects,
    now: Timestamp,
    encrypted: bool,
) -> Result<RepoConfig, StoreError> {
    let repo_id = uuid::Uuid::now_v7().into_bytes();
    let config = RepoConfig::new(repo_id, now, encrypted);
    let json = config.to_json().map_err(dedup_error)?;
    objects
        .put_bytes(&key(RECOVERY_FILE)?, RECOVERY.as_bytes().to_vec())
        .await?;
    objects.put_bytes(&key(REPO_FILE)?, json).await?;
    tracing::info!(repo_id = %arka_dedup::repo::uuid_text(&repo_id), "deduplicated repository initialised");
    Ok(config)
}

/// Whether this Arka can read and write a repository of this `repo.json`.
pub(crate) fn check_format(config: &RepoConfig) -> Result<(), String> {
    if config.format_version > FORMAT_VERSION {
        return Err(format!(
            "formato {} (este Arka conoce hasta el {FORMAT_VERSION})",
            config.format_version
        ));
    }
    Ok(())
}

/// Opens (or rebuilds) the local index cache of a repository.
pub(crate) fn open_cache(path: &Path, repo_id: [u8; 16]) -> Result<IndexCache, StoreError> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| StoreError::Io(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
    }
    match IndexCache::open(path, repo_id) {
        Ok(cache) => Ok(cache),
        Err(DedupError::CacheMismatch | DedupError::Unsupported { .. } | DedupError::Sqlite(_)) => {
            // Another repository (or a damaged cache): rebuilt from the segments.
            for suffix in ["", "-wal", "-shm"] {
                let mut p = path.as_os_str().to_owned();
                p.push(suffix);
                let _ = std::fs::remove_file(p);
            }
            IndexCache::open(path, repo_id).map_err(dedup_error)
        }
        Err(e) => Err(dedup_error(e)),
    }
}

/// Takes in the segments of the destination that the cache does not know and forgets the
/// ones that are gone (a compaction consolidated them).
///
/// An encrypted segment needs the identity of the destination: with the destination locked
/// it is left out (the cache does not know its packs: a write may store their chunks again,
/// and the compaction refuses to run until it can read it).
pub(crate) async fn sync_cache(repo: &Repo) -> Result<(), StoreError> {
    let listed = repo.objects.list(&ObjectPrefix::new(INDEX_DIR)?).await?;
    let names: Vec<String> = listed
        .iter()
        .map(|o| o.key.file_name().to_owned())
        .filter(|n| n.ends_with(".idx") || n.ends_with(".idx.age"))
        .collect();
    let cache = repo.cache.clone();
    let known = blocking(move || lock(&cache).segments().map_err(dedup_error)).await?;
    for name in names.iter().filter(|n| !known.contains(n)) {
        let object = key(&arka_dedup::repo::segment_path(name))?;
        let bytes = match repo.read_plain(&object).await {
            Ok(bytes) => bytes,
            Err(StoreError::Locked(_)) => {
                tracing::info!(segment = %name, "encrypted segment left out: the destination is locked");
                continue;
            }
            Err(e) => return Err(e),
        };
        let segment = match Segment::decode(&bytes) {
            Ok(s) if s.repo_id == repo.repo_id => s,
            Ok(_) => {
                tracing::warn!(segment = %name, "segment of another repository ignored");
                continue;
            }
            Err(e) => {
                tracing::warn!(segment = %name, error = %e, "damaged segment ignored");
                continue;
            }
        };
        let cache = repo.cache.clone();
        let name = name.clone();
        blocking(move || {
            lock(&cache)
                .apply_segment(&name, &segment)
                .map_err(dedup_error)
        })
        .await?;
    }
    // A known segment that a listing does not show is only forgotten when a **second**
    // listing in a row does not show it either: a partial or non authoritative listing (a
    // truncating server, eventual consistency, an interrupted pagination that still says
    // `Ok`) must not drop real segments, packs and chunks.
    let (gone, forgotten) = {
        let cache = repo.cache.clone();
        let listed_names = names.clone();
        let missing: Vec<String> = known
            .iter()
            .filter(|n| !listed_names.contains(n))
            .cloned()
            .collect();
        blocking(move || {
            lock(&cache)
                .reconcile_listing(&listed_names, &missing)
                .map_err(dedup_error)
        })
        .await?
    };
    for name in &gone {
        tracing::info!(segment = %name, "segment not listed once: kept until the next sync");
    }
    if !forgotten.is_empty() {
        let cache = repo.cache.clone();
        blocking(move || {
            let mut cache = lock(&cache);
            for name in &forgotten {
                cache.forget_segment(name).map_err(dedup_error)?;
            }
            cache.discard_unconfirmed().map_err(dedup_error)?;
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::RECOVERY;

    #[test]
    fn recovery_asks_to_check_the_copy_of_arka_restore() {
        // The copy in `.arka/dedup/tools/` can be replaced by anyone who writes to the
        // destination: both languages ask to check it against the release's SHA256SUMS.txt.
        let (es, en) = RECOVERY.split_once("## English").unwrap_or_default();
        for (text, words) in [
            (
                es,
                [
                    "`.arka/dedup/tools/`",
                    "Antes de",
                    "SHA256SUMS.txt",
                    "no la",
                ],
            ),
            (
                en,
                [
                    "`.arka/dedup/tools/`",
                    "before running it",
                    "SHA256SUMS.txt",
                    "do not run it",
                ],
            ),
        ] {
            for word in words {
                assert!(text.contains(word), "{word:?} missing");
            }
        }
    }
}
