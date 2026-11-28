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

use crate::connectors::compat::TokioRead;
use crate::repository::fs_ops::MARKER_FILE;

/// Biggest file of `.arka/` read back (keys, snapshots, the catalog).
const META_LIMIT: u64 = 64 * 1024 * 1024;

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
fn join(root: &RemotePath, relative: &str) -> Result<RemotePath, StoreError> {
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
        }
    }

    async fn conn(&self) -> Result<ResolvedAccess, StoreError> {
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

    fn path(&self, relative: &RepositoryPath) -> Result<RemotePath, StoreError> {
        join(&self.root, relative.as_str())
    }

    /// `mkdir -p` (one folder at a time; existing ones are fine).
    async fn create_dir_all(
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

    async fn remove_quiet(&self, conn: &ResolvedAccess, path: &RemotePath) {
        let ctx = TransferContext::detached(CancellationToken::new());
        match self.fs.remove(conn, path, false, &ctx).await {
            Ok(_) => {}
            Err(e) if e.kind == ConnectorErrorKind::NotFound => {}
            Err(e) => tracing::debug!(path = %path.as_str(), error = %e, "remote file not removed"),
        }
    }

    /// The repository marker (`.arka-repository.json`), written once.
    async fn ensure_marker(&self, conn: &ResolvedAccess) -> Result<(), StoreError> {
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
                Box::new(TokioRead(handle)),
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
            if orphan {
                let path = join(&dir, name)?;
                self.remove_quiet(&conn, &path).await;
                tracing::info!(path = %path.as_str(), "orphan file removed");
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// A server is not walked file by file: its catalog (`.arka/catalog.json`, SDD §16.2)
    /// describes what it keeps; the entries whose file is gone are left out.
    async fn scan(&self) -> Result<arka_application::ops::ports::RepositoryScan, StoreError> {
        let Some(bytes) = self.read_meta("catalog.json").await? else {
            return Err(StoreError::Unavailable(
                "this server has no catalog of Arka".into(),
            ));
        };
        let mut out = arka_application::ops::ports::RepositoryScan::default();
        for entry in crate::storage::catalog_json::entries_by_file(Some(&bytes)).values() {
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
