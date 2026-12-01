//! [`RemoteDestinationStore`]: a destination on an SFTP or FTP/FTPS server (ADR-011 §4),
//! over the [`RemoteFs`] of the connectors (`SftpConnector`, `FtpConnector`), so it shares
//! their sessions, their TOFU checks of host keys and certificates, and their atomic writes
//! (`write_temp` → `commit_temp`: a hidden temporary name next to the final one, renamed
//! once complete).
//!
//! - The `.sha256` sidecar is written before the version, and removed if the version fails.
//! - The size of the written file is checked against the local one.
//! - `status` connects and measures the free space with the probe of the protocol
//!   (`statvfs@openssh.com`, `AVBL`); when the server does not report it, the free space is
//!   unknown (`0` in the status, unlimited in `free_space`: nothing is blocked for it).
//! - Credentials rejected or a changed fingerprint → [`StoreError::Denied`]; the network →
//!   [`StoreError::Unavailable`].
//! - `scan` (`RebuildCatalog`) reads the catalog of the destination (`.arka/catalog.json`,
//!   SDD §16.2); without one (or with one that cannot be read) it walks
//!   `<server>/<plan>/<version>.zip` like the volumes do, bringing the files it needs (the
//!   `.sha256`, the sidecar index or, without one, the zip) to a private temporary folder.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use arka_application::dto::EntryKind;
use arka_application::files::ports::{Precondition, RemoteFs};
use arka_application::ports::{
    BrowseEntry, ConnectorError, ConnectorErrorKind, Delivery, DestinationStore, EntryMeta,
    RepositoryStatus, ResolvedAccess, SecretStore, StoreError, StoredFile, TransferContext,
};
use arka_application::resolve_access;
use arka_application::space::ports::SpaceProbe;
use arka_domain::catalog::RepositoryPath;
use arka_domain::inventory::{Access, Host};
use arka_domain::ops::SpacePath;
use arka_domain::shared::{ByteSize, DestinationId, ServerId, Sha256};
use arka_domain::tasks::{RemotePath, RepoSubdir};
use async_trait::async_trait;
use futures::io::AsyncRead;
use tokio_util::sync::CancellationToken;

use super::WritesInFlight;
use crate::connectors::compat::TokioRead;
use crate::repository::fs_ops::MARKER_FILE;

/// Biggest file of `.arka/` read back (keys, snapshots, the catalog).
const META_LIMIT: u64 = 64 * 1024 * 1024;

/// Biggest `.sha256` sidecar read.
const SIDECAR_LIMIT: u64 = 4 * 1024;

/// How long a destination may take to connect.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// See the module docs.
pub struct RemoteDestinationStore {
    id: DestinationId,
    host: Host,
    access: Access,
    root: RemotePath,
    fs: Arc<dyn RemoteFs>,
    probe: Option<Arc<dyn SpaceProbe>>,
    secrets: Arc<dyn SecretStore>,
    /// The deliveries going on: `remove_orphans` leaves their files alone (SDD §10.6).
    in_flight: Arc<WritesInFlight>,
}

impl std::fmt::Debug for RemoteDestinationStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteDestinationStore")
            .field("id", &self.id)
            .field("host", &self.host)
            .field("access", &self.access.kind())
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// A connector error as the destinations classify it.
#[must_use]
pub fn store_error(e: &ConnectorError) -> StoreError {
    use ConnectorErrorKind as K;
    let message = e.message.clone();
    match e.kind {
        K::Auth | K::HostKeyMismatch | K::HostKeyUnknown | K::Tls | K::PermissionDenied => {
            StoreError::Denied(format!("{:?}: {message}", e.kind))
        }
        K::Network | K::Timeout | K::Lock => StoreError::Unavailable(message),
        K::NotFound => StoreError::NotFound(message),
        K::DiskFull => StoreError::DiskFull(message),
        _ => StoreError::Io(message),
    }
}

/// `/a/b` + `c/d` → `/a/b/c/d`.
pub(crate) fn join(root: &RemotePath, relative: &str) -> Result<RemotePath, StoreError> {
    let joined = if relative.is_empty() {
        root.as_str().to_owned()
    } else {
        format!("{}/{}", root.as_str().trim_end_matches('/'), relative)
    };
    RemotePath::new(joined).map_err(|e| StoreError::Io(e.to_string()))
}

/// The folder of a path (`/a/b/c.zip` → `/a/b`).
fn parent(path: &RemotePath) -> Option<RemotePath> {
    let (dir, _) = path.as_str().rsplit_once('/')?;
    RemotePath::new(if dir.is_empty() { "/" } else { dir }).ok()
}

fn sidecar_line(sha256: &Sha256, name: &str) -> Vec<u8> {
    format!("{}  {name}\n", sha256.as_str().to_ascii_lowercase()).into_bytes()
}

impl RemoteDestinationStore {
    /// `access` must be the SFTP or FTP access of the location; `fs` the matching
    /// connector; `probe` how it measures its space (optional).
    #[must_use]
    pub fn new(
        id: DestinationId,
        host: Host,
        access: Access,
        root: RemotePath,
        fs: Arc<dyn RemoteFs>,
        probe: Option<Arc<dyn SpaceProbe>>,
        secrets: Arc<dyn SecretStore>,
    ) -> Self {
        Self {
            id,
            host,
            access,
            root,
            fs,
            probe,
            secrets,
            in_flight: Arc::default(),
        }
    }

    pub(crate) async fn conn(&self) -> Result<ResolvedAccess, StoreError> {
        resolve_access(
            &*self.secrets,
            ServerId::from_uuid(*self.id.as_uuid()),
            &self.host,
            &self.access,
            CONNECT_TIMEOUT,
        )
        .await
        .map_err(|e| StoreError::Denied(e.to_string()))
    }

    /// The connector of the protocol.
    pub(crate) fn fs(&self) -> &Arc<dyn RemoteFs> {
        &self.fs
    }

    /// The folder of the repository on the server.
    pub(crate) const fn root(&self) -> &RemotePath {
        &self.root
    }

    fn path(&self, relative: &RepositoryPath) -> Result<RemotePath, StoreError> {
        join(&self.root, relative.as_str())
    }

    /// `mkdir -p` (one folder at a time; existing ones are fine).
    pub(crate) async fn create_dir_all(
        &self,
        conn: &ResolvedAccess,
        dir: &RemotePath,
    ) -> Result<(), StoreError> {
        let mut current = String::new();
        for part in dir.as_str().split('/').filter(|p| !p.is_empty()) {
            current.push('/');
            current.push_str(part);
            let path = RemotePath::new(&current).map_err(|e| StoreError::Io(e.to_string()))?;
            match self.fs.stat(conn, &path).await {
                Ok(Some(s)) if s.is_dir => continue,
                Ok(Some(_)) => {
                    return Err(StoreError::Io(format!("{current} is not a folder")));
                }
                Ok(None) => {}
                Err(e) => return Err(store_error(&e)),
            }
            match self.fs.create_dir(conn, &path).await {
                Ok(()) => {}
                Err(e) if e.kind == ConnectorErrorKind::Conflict => {}
                Err(e) => return Err(store_error(&e)),
            }
        }
        Ok(())
    }

    async fn write_bytes(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        bytes: Vec<u8>,
    ) -> Result<(), StoreError> {
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let meta = EntryMeta {
            size: Some(size),
            modified: None,
            unix_mode: Some(0o600),
        };
        let ctx = TransferContext::detached(CancellationToken::new());
        self.fs
            .write_atomic(
                conn,
                path,
                &meta,
                Box::new(futures::io::Cursor::new(bytes)),
                Precondition::Any,
                &ctx,
            )
            .await
            .map(drop)
            .map_err(|e| store_error(&e))
    }

    /// The visible entries of `dir` of the kind `kind` (name, size), sorted by name.
    async fn entries(
        &self,
        conn: &ResolvedAccess,
        dir: &RemotePath,
        kind: EntryKind,
    ) -> Result<Vec<(String, u64)>, StoreError> {
        let listed = match self.fs.list(conn, dir).await {
            Ok(entries) => entries,
            Err(e) if e.kind == ConnectorErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(store_error(&e)),
        };
        let mut out: Vec<(String, u64)> = listed
            .into_iter()
            .filter(|e| e.kind == kind)
            .map(|e| {
                let name = e.relative.rsplit('/').next().unwrap_or_default().to_owned();
                (name, e.size)
            })
            .filter(|(name, _)| !name.is_empty() && !name.starts_with('.'))
            .collect();
        out.sort();
        Ok(out)
    }

    /// Brings `remote` to the file `to` of this computer.
    async fn download(
        &self,
        conn: &ResolvedAccess,
        remote: &RemotePath,
        to: &Path,
    ) -> Result<(), StoreError> {
        let mut reader = self
            .fs
            .read(conn, remote, None)
            .await
            .map_err(|e| store_error(&e))?;
        let file = tokio::fs::File::create(to)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", to.display())))?;
        let mut writer = crate::connectors::compat::TokioWrite(file);
        let copied = futures::io::copy(&mut reader, &mut writer).await;
        let closed = futures::io::AsyncWriteExt::close(&mut writer).await;
        copied
            .and(closed)
            .map(drop)
            .map_err(|e| StoreError::Io(e.to_string()))
    }

    /// The digest of a `.sha256` sidecar of the server.
    async fn read_sidecar(&self, conn: &ResolvedAccess, remote: &RemotePath) -> Option<String> {
        let mut reader = self.fs.read(conn, remote, None).await.ok()?;
        let mut out = Vec::new();
        let mut limited = futures::io::AsyncReadExt::take(&mut reader, SIDECAR_LIMIT);
        futures::io::AsyncReadExt::read_to_end(&mut limited, &mut out)
            .await
            .ok()?;
        crate::ops::parse_sha256_sidecar(&String::from_utf8_lossy(&out))
    }

    /// `RebuildCatalog` without a catalog: every `<server>/<plan>/<version>.zip`, in a private
    /// temporary folder removed at the end.
    async fn walk_scan(&self) -> Result<arka_application::ops::ports::RepositoryScan, StoreError> {
        let scratch =
            std::env::temp_dir().join(format!("arka-scan-{}", uuid::Uuid::now_v7().simple()));
        tokio::task::spawn_blocking({
            let dir = scratch.clone();
            move || crate::repository::fs_ops::create_private_dirs(&dir)
        })
        .await
        .map_err(|e| StoreError::Io(e.to_string()))??;
        let result = self.walk_scan_in(&scratch).await;
        if let Err(e) = tokio::fs::remove_dir_all(&scratch).await {
            tracing::debug!(dir = %scratch.display(), error = %e, "scan folder not removed");
        }
        result
    }

    async fn walk_scan_in(
        &self,
        scratch: &Path,
    ) -> Result<arka_application::ops::ports::RepositoryScan, StoreError> {
        use arka_application::ops::ports::{RepositoryScan, UnreadableFile};
        let conn = self.conn().await?;
        let mut out = RepositoryScan::default();
        for (server, _) in self
            .entries(&conn, &self.root, EntryKind::Directory)
            .await?
        {
            let server_dir = join(&self.root, &server)?;
            for (plan, _) in self
                .entries(&conn, &server_dir, EntryKind::Directory)
                .await?
            {
                let plan_dir = join(&server_dir, &plan)?;
                let files = self.entries(&conn, &plan_dir, EntryKind::File).await?;
                let has = |name: &str| files.iter().any(|(n, _)| n == name);
                for (name, size) in files.iter().filter(|(n, _)| crate::ops::is_version_file(n)) {
                    let relative = format!("{server}/{plan}/{name}");
                    if name.to_ascii_lowercase().ends_with(".age") {
                        out.unreadable.push(UnreadableFile::new(
                            relative,
                            crate::ops::SEALED_WITHOUT_CATALOG.to_owned(),
                        ));
                        continue;
                    }
                    match self
                        .describe_remote(&conn, &plan_dir, name, *size, &relative, &has, scratch)
                        .await
                    {
                        Ok(version) => out.versions.push(version),
                        Err(reason) => out.unreadable.push(UnreadableFile::new(relative, reason)),
                    }
                }
            }
        }
        Ok(out)
    }

    /// One version of the server: its `.sha256` (or the hash of its zip), then its sidecar
    /// index or the `manifest.json` of its zip. The files brought here are removed after it.
    #[allow(clippy::too_many_arguments)]
    async fn describe_remote(
        &self,
        conn: &ResolvedAccess,
        dir: &RemotePath,
        name: &str,
        size: u64,
        relative: &str,
        has: &(dyn Fn(&str) -> bool + Sync),
        scratch: &Path,
    ) -> Result<arka_application::ops::ports::ScannedVersion, String> {
        let stem = uuid::Uuid::now_v7().simple().to_string();
        let zip = scratch.join(format!("{stem}.zip"));
        let index = scratch.join(format!("{stem}.index.sqlite"));
        let result = async {
            let remote = join(dir, name).map_err(|e| e.to_string())?;
            let mut downloaded = false;
            let sidecar = format!("{name}.sha256");
            let mut hex = if has(&sidecar) {
                let path = join(dir, &sidecar).map_err(|e| e.to_string())?;
                self.read_sidecar(conn, &path).await
            } else {
                None
            };
            if hex.is_none() {
                self.download(conn, &remote, &zip)
                    .await
                    .map_err(|e| format!("no se pudo descargar: {e}"))?;
                downloaded = true;
                let path = zip.clone();
                hex = Some(
                    tokio::task::spawn_blocking(move || crate::ops::hash_file(&path))
                        .await
                        .map_err(|e| e.to_string())??,
                );
            }
            let sha256 = Sha256::new(hex.unwrap_or_default()).map_err(|e| e.to_string())?;
            let index_name = arka_application::ports::index_sidecar_name(name, false);
            let mut sidecar_index = None;
            if has(&index_name) {
                let path = join(dir, &index_name).map_err(|e| e.to_string())?;
                match self.download(conn, &path, &index).await {
                    Ok(()) => sidecar_index = Some(index.as_path()),
                    Err(e) => tracing::debug!(file = relative, error = %e, "index not read"),
                }
            }
            if sidecar_index.is_some()
                && let Ok(version) =
                    crate::ops::describe(relative, size, sha256.clone(), sidecar_index, None).await
            {
                return Ok(version);
            }
            if !downloaded {
                self.download(conn, &remote, &zip)
                    .await
                    .map_err(|e| format!("no se pudo descargar: {e}"))?;
            }
            crate::ops::describe(relative, size, sha256, None, Some(&zip)).await
        }
        .await;
        for file in [&zip, &index] {
            if let Err(e) = tokio::fs::remove_file(file).await
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::debug!(file = %file.display(), error = %e, "scan file not removed");
            }
        }
        result
    }

    /// Removes `path` if it is there; whether it removed it (gone already or refused: `false`).
    pub(crate) async fn remove_quiet(&self, conn: &ResolvedAccess, path: &RemotePath) -> bool {
        let ctx = TransferContext::detached(CancellationToken::new());
        match self.fs.remove(conn, path, false, &ctx).await {
            Ok(_) => true,
            Err(e) if e.kind == ConnectorErrorKind::NotFound => false,
            Err(e) => {
                tracing::debug!(path = %path.as_str(), error = %e, "remote file not removed");
                false
            }
        }
    }

    /// Whether the version of the sidecar `name` (in `dir`) exists now.
    async fn version_appeared(&self, conn: &ResolvedAccess, dir: &RemotePath, name: &str) -> bool {
        let versions = match (
            name.strip_suffix(".sha256"),
            name.strip_suffix(".index.sqlite"),
        ) {
            (Some(zip), _) => vec![zip.to_owned()],
            (None, Some(stem)) => vec![format!("{stem}.zip"), format!("{stem}.zip.age")],
            (None, None) => return false,
        };
        for version in versions {
            if let Ok(path) = join(dir, &version)
                && matches!(self.fs.stat(conn, &path).await, Ok(Some(_)))
            {
                return true;
            }
        }
        false
    }

    /// The repository marker (`.arka-repository.json`), written once.
    pub(crate) async fn ensure_marker(&self, conn: &ResolvedAccess) -> Result<(), StoreError> {
        let marker = join(&self.root, MARKER_FILE)?;
        if matches!(self.fs.stat(conn, &marker).await, Ok(Some(_))) {
            return Ok(());
        }
        let content = serde_json::json!({
            "format": "arka-repository",
            "format_version": 1,
            "repository_id": self.id.to_string(),
            "created_at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "app_version": env!("CARGO_PKG_VERSION"),
        });
        let text = serde_json::to_string_pretty(&content)
            .map_err(|e| StoreError::Io(format!("repository marker: {e}")))?;
        self.write_bytes(conn, &marker, format!("{text}\n").into_bytes())
            .await
    }

    async fn measure(&self, conn: &ResolvedAccess) -> Option<(u64, u64)> {
        let probe = self.probe.as_ref()?;
        let path = SpacePath::new(self.root.as_str()).ok()?;
        let ctx = TransferContext::detached(CancellationToken::new());
        match probe.measure(conn, &path, &ctx).await {
            Ok(reading) => {
                let free = reading.free().bytes();
                Some((reading.total().map_or(free, ByteSize::bytes), free))
            }
            Err(e) => {
                tracing::debug!(error = %e, "remote destination space not reported");
                None
            }
        }
    }
}

#[async_trait]
impl DestinationStore for RemoteDestinationStore {
    async fn status(&self) -> Result<RepositoryStatus, StoreError> {
        let root = std::path::PathBuf::from(format!("{}{}", self.host, self.root.as_str()));
        let unreachable = || RepositoryStatus {
            root: root.clone(),
            mounted: false,
            total: ByteSize::ZERO,
            free: ByteSize::ZERO,
        };
        let conn = self.conn().await?;
        // The parent of the root must exist (the root itself is created on the first copy).
        let probe_path = parent(&self.root).unwrap_or_else(|| self.root.clone());
        match self.fs.stat(&conn, &probe_path).await {
            Ok(_) => {}
            Err(e) => {
                return match store_error(&e) {
                    StoreError::Unavailable(_) => Ok(unreachable()),
                    other => Err(other),
                };
            }
        }
        let (total, free) = self.measure(&conn).await.unwrap_or((0, 0));
        Ok(RepositoryStatus {
            root,
            mounted: true,
            total: ByteSize::new(total),
            free: ByteSize::new(free),
        })
    }

    async fn free_space(&self) -> Result<ByteSize, StoreError> {
        let conn = self.conn().await?;
        Ok(self
            .measure(&conn)
            .await
            .map_or(ByteSize::new(u64::MAX), |(_, free)| ByteSize::new(free)))
    }

    async fn store(
        &self,
        file: &Path,
        target: &RepositoryPath,
        sha256: &Sha256,
        _delivery: Delivery,
        ctx: &TransferContext,
    ) -> Result<StoredFile, StoreError> {
        if ctx.is_cancelled() {
            return Err(StoreError::Io("delivery cancelled".into()));
        }
        let _busy = self.in_flight.writing(target);
        let conn = self.conn().await?;
        let path = self.path(target)?;
        if let Some(dir) = parent(&path) {
            self.create_dir_all(&conn, &dir).await?;
        }
        self.ensure_marker(&conn).await?;
        if matches!(self.fs.stat(&conn, &path).await, Ok(Some(_))) {
            return Err(StoreError::Io(format!("{target} already exists")));
        }
        let size = tokio::fs::metadata(file)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", file.display())))?
            .len();
        let sidecar = RemotePath::new(format!("{}.sha256", path.as_str()))
            .map_err(|e| StoreError::Io(e.to_string()))?;
        self.write_bytes(&conn, &sidecar, sidecar_line(sha256, target.file_name()))
            .await?;
        let handle = tokio::fs::File::open(file)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", file.display())))?;
        let meta = EntryMeta {
            size: Some(size),
            modified: None,
            unix_mode: Some(0o600),
        };
        let written = self
            .fs
            .write_atomic(
                &conn,
                &path,
                &meta,
                crate::bandwidth::throttled_reader(Box::new(TokioRead(handle)), ctx),
                Precondition::NotExists,
                ctx,
            )
            .await;
        let stat = match written {
            Ok(stat) => stat,
            Err(e) => {
                self.remove_quiet(&conn, &sidecar).await;
                return Err(if e.is_cancelled() {
                    StoreError::Io("delivery cancelled".into())
                } else {
                    store_error(&e)
                });
            }
        };
        if stat.size != size {
            self.remove_quiet(&conn, &path).await;
            self.remove_quiet(&conn, &sidecar).await;
            return Err(StoreError::Io(format!(
                "{target}: wrote {} of {size} bytes",
                stat.size
            )));
        }
        Ok(StoredFile {
            path: target.clone(),
            size: ByteSize::new(size),
        })
    }

    async fn delete(&self, path: &RepositoryPath) -> Result<(), StoreError> {
        let conn = self.conn().await?;
        let remote = self.path(path)?;
        let ctx = TransferContext::detached(CancellationToken::new());
        self.fs
            .remove(&conn, &remote, false, &ctx)
            .await
            .map_err(|e| store_error(&e))?;
        for suffix in [".sha256".to_owned()] {
            if let Ok(sidecar) = RemotePath::new(format!("{}{suffix}", remote.as_str())) {
                self.remove_quiet(&conn, &sidecar).await;
            }
        }
        let index = arka_application::ports::index_sidecar_name(path.file_name(), path.is_sealed());
        if let Some(dir) = parent(&remote)
            && let Ok(index) = join(&dir, &index)
        {
            self.remove_quiet(&conn, &index).await;
        }
        Ok(())
    }

    async fn store_index(
        &self,
        file: &Path,
        version: &RepositoryPath,
        _delivery: Delivery,
    ) -> Result<(), StoreError> {
        let _busy = self.in_flight.indexing(version);
        let conn = self.conn().await?;
        let remote = self.path(version)?;
        let dir = parent(&remote).ok_or_else(|| StoreError::Io(format!("{version}: no folder")))?;
        self.create_dir_all(&conn, &dir).await?;
        let index = join(
            &dir,
            &arka_application::ports::index_sidecar_name(version.file_name(), version.is_sealed()),
        )?;
        let handle = tokio::fs::File::open(file)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", file.display())))?;
        let ctx = TransferContext::detached(CancellationToken::new());
        self.fs
            .write_atomic(
                &conn,
                &index,
                &EntryMeta::default(),
                Box::new(TokioRead(handle)),
                Precondition::Any,
                &ctx,
            )
            .await
            .map(drop)
            .map_err(|e| store_error(&e))
    }

    async fn read_meta(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        if !arka_application::ports::valid_meta_name(name) {
            return Err(StoreError::Io(format!("invalid file name .arka/{name}")));
        }
        let conn = self.conn().await?;
        let path = join(
            &self.root,
            &format!("{}/{name}", arka_application::ports::META_DIR),
        )?;
        match self.fs.stat(&conn, &path).await {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(None),
            Err(e) if e.kind == ConnectorErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(store_error(&e)),
        }
        let mut reader = self
            .fs
            .read(&conn, &path, None)
            .await
            .map_err(|e| store_error(&e))?;
        let mut out = Vec::new();
        let mut limited = futures::io::AsyncReadExt::take(&mut reader, META_LIMIT);
        futures::io::AsyncReadExt::read_to_end(&mut limited, &mut out)
            .await
            .map_err(|e| StoreError::Io(e.to_string()))?;
        Ok(Some(out))
    }

    async fn remove_meta(&self, name: &str) -> Result<(), StoreError> {
        if !arka_application::ports::valid_meta_name(name) {
            return Err(StoreError::Io(format!("invalid file name .arka/{name}")));
        }
        let conn = self.conn().await?;
        let path = join(
            &self.root,
            &format!("{}/{name}", arka_application::ports::META_DIR),
        )?;
        self.remove_quiet(&conn, &path).await;
        Ok(())
    }

    async fn write_meta(&self, name: &str, bytes: Vec<u8>) -> Result<(), StoreError> {
        if !arka_application::ports::valid_meta_name(name) {
            return Err(StoreError::Io(format!("invalid file name .arka/{name}")));
        }
        let conn = self.conn().await?;
        let path = join(
            &self.root,
            &format!("{}/{name}", arka_application::ports::META_DIR),
        )?;
        if let Some(dir) = parent(&path) {
            self.create_dir_all(&conn, &dir).await?;
        }
        self.ensure_marker(&conn).await?;
        self.write_bytes(&conn, &path, bytes).await
    }

    async fn exists(&self, path: &RepositoryPath) -> Result<bool, StoreError> {
        let conn = self.conn().await?;
        let remote = self.path(path)?;
        self.fs
            .stat(&conn, &remote)
            .await
            .map(|s| s.is_some_and(|s| !s.is_dir))
            .map_err(|e| store_error(&e))
    }

    async fn remove_orphans(&self, subdir: &RepoSubdir) -> Result<u32, StoreError> {
        let conn = self.conn().await?;
        let dir = join(&self.root, subdir.as_str())?;
        let entries = match self.fs.list(&conn, &dir).await {
            Ok(entries) => entries,
            Err(e) if e.kind == ConnectorErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(store_error(&e)),
        };
        let names: Vec<String> = entries
            .iter()
            .filter(|e| e.kind == EntryKind::File)
            .map(|e| e.relative.rsplit('/').next().unwrap_or_default().to_owned())
            .collect();
        let has = |name: &str| names.iter().any(|n| n == name);
        let mut removed = 0;
        for name in &names {
            let orphan = name.ends_with(".partial")
                || name.strip_suffix(".sha256").is_some_and(|zip| !has(zip))
                || name.strip_suffix(".index.sqlite").is_some_and(|stem| {
                    !has(&format!("{stem}.zip")) && !has(&format!("{stem}.zip.age"))
                });
            // A delivery going on: its temporary file and the sidecars it wrote first.
            if !orphan || self.in_flight.protects(subdir.as_str(), name) {
                continue;
            }
            // One that ended since the listing has placed its version.
            if !name.ends_with(".partial") && self.version_appeared(&conn, &dir, name).await {
                continue;
            }
            // A delivery that ended since the listing renamed its temporary file away: only
            // what is really removed counts.
            let path = join(&dir, name)?;
            if self.remove_quiet(&conn, &path).await {
                tracing::info!(path = %path.as_str(), "orphan file removed");
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// A server is walked file by file only without a catalog (`.arka/catalog.json`, SDD
    /// §16.2): the catalog describes what it keeps; the entries whose file is gone are left
    /// out.
    async fn scan(&self) -> Result<arka_application::ops::ports::RepositoryScan, StoreError> {
        let catalog = self
            .read_meta("catalog.json")
            .await?
            .and_then(|bytes| crate::storage::catalog_json::decode_entries(&bytes));
        let Some(catalog) = catalog else {
            return self.walk_scan().await;
        };
        let mut out = arka_application::ops::ports::RepositoryScan::default();
        for entry in catalog.values() {
            if crate::storage::catalog_json::is_tree(entry) {
                continue;
            }
            let file = if entry.key.is_some() {
                entry.file.sealed()
            } else {
                entry.file.clone()
            };
            if matches!(self.exists(&file).await, Ok(true)) {
                out.versions
                    .push(crate::storage::catalog_json::scanned(entry));
            }
        }
        out.versions
            .sort_by(|a, b| a.file.as_str().cmp(b.file.as_str()));
        Ok(out)
    }

    async fn open(
        &self,
        path: &RepositoryPath,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        let conn = self.conn().await?;
        let remote = self.path(path)?;
        self.fs
            .read(&conn, &remote, None)
            .await
            .map_err(|e| store_error(&e))
    }

    /// Folders of the server (`dir` absolute; empty: the login folder).
    async fn browse(&self, dir: &str) -> Result<Vec<BrowseEntry>, StoreError> {
        let conn = self.conn().await?;
        let dir = if dir.trim().is_empty() {
            self.fs.home(&conn).await.map_err(|e| store_error(&e))?
        } else {
            RemotePath::new(dir).map_err(|e| StoreError::Io(e.to_string()))?
        };
        let entries = self
            .fs
            .list(&conn, &dir)
            .await
            .map_err(|e| store_error(&e))?;
        let mut out = Vec::new();
        for e in entries {
            let name = e.relative.rsplit('/').next().unwrap_or_default().to_owned();
            if name.is_empty() || name.starts_with('.') {
                continue;
            }
            let is_dir = e.kind == EntryKind::Directory;
            let is_repository = if is_dir {
                let marker =
                    RemotePath::new(format!("{}/{MARKER_FILE}", e.path.trim_end_matches('/')));
                match marker {
                    Ok(m) => matches!(self.fs.stat(&conn, &m).await, Ok(Some(_))),
                    Err(_) => false,
                }
            } else {
                false
            };
            out.push(BrowseEntry {
                name,
                path: e.path.clone(),
                is_dir,
                size: (!is_dir).then_some(e.size),
                is_repository,
            });
        }
        out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_errors() {
        let root = RemotePath::new("/srv/arka").unwrap();
        assert_eq!(
            join(&root, "web/db-x/a.zip").unwrap().as_str(),
            "/srv/arka/web/db-x/a.zip"
        );
        assert_eq!(
            parent(&join(&root, "a.zip").unwrap()).unwrap().as_str(),
            "/srv/arka"
        );
        assert_eq!(
            parent(&RemotePath::new("/a").unwrap()).unwrap().as_str(),
            "/"
        );
        let denied = store_error(&ConnectorError::new(ConnectorErrorKind::Auth, "no"));
        assert!(matches!(denied, StoreError::Denied(_)));
        assert!(!denied.is_transient());
        let net = store_error(&ConnectorError::new(ConnectorErrorKind::Network, "x"));
        assert!(net.is_transient());
        assert_eq!(
            String::from_utf8(sidecar_line(&Sha256::new("A".repeat(64)).unwrap(), "a.zip"))
                .unwrap(),
            format!("{}  a.zip\n", "a".repeat(64))
        );
    }
}
