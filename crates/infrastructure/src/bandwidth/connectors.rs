//! Decorators of the server connectors (SDD §10.17): the extraction (`FileSource::open`) and
//! the reads of the file explorer go down, the restores and the uploads of the explorer go
//! up, with the general limit and the limit of the server. Database dumps and restores only
//! when the server says "Aplicar también a las bases de datos". *Este Mac* is never limited.

use std::sync::Arc;

use arka_application::files::ports::{ByteRange, Precondition, RemoveStats};
use arka_application::ports::{
    BandwidthDirection, BandwidthGovernor, BandwidthScope, ConnectorError, DatabaseCreation,
    DatabaseDumper, DatabaseInfo, DatabaseRestorer, DbCatalog, DbRestoreStats, DumpStats,
    EntryMeta, FileFilter, FileListing, FileSource, FileWriter, RemoteEntry, RemoteStat,
    ResolvedAccess, TransferContext,
};
use arka_domain::inventory::{Access, AccessKind, DockerTransport};
use arka_domain::shared::ByteSize;
use arka_domain::tasks::{DbName, RemotePath, TableSelection};
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncWrite};
use tokio_util::sync::CancellationToken;

use super::io::{ThrottledRead, ThrottledWrite, pace_of};

/// The connection reaches this computer (no network to limit).
fn is_local(conn: &ResolvedAccess) -> bool {
    matches!(
        conn.access,
        Access::Local { .. }
            | Access::Docker {
                transport: DockerTransport::Local { .. },
                ..
            }
    )
}

fn file_scopes(conn: &ResolvedAccess) -> Vec<BandwidthScope> {
    if is_local(conn) {
        Vec::new()
    } else {
        vec![
            BandwidthScope::General,
            BandwidthScope::Server(conn.server_id),
        ]
    }
}

fn database_scopes(conn: &ResolvedAccess) -> Vec<BandwidthScope> {
    if is_local(conn) {
        Vec::new()
    } else {
        vec![BandwidthScope::ServerDatabase(conn.server_id)]
    }
}

fn wrap_reader(
    governor: &dyn BandwidthGovernor,
    scopes: &[BandwidthScope],
    direction: BandwidthDirection,
    reader: Box<dyn AsyncRead + Unpin + Send>,
) -> Box<dyn AsyncRead + Unpin + Send> {
    match governor.throttle(scopes, direction) {
        Some(throttle) => Box::new(ThrottledRead::new(reader, pace_of(throttle))),
        None => reader,
    }
}

/// [`FileSource`] whose files are read through the download buckets of their server.
pub struct ThrottledFileSource {
    inner: Arc<dyn FileSource>,
    governor: Arc<dyn BandwidthGovernor>,
}

impl ThrottledFileSource {
    #[must_use]
    pub fn new(inner: Arc<dyn FileSource>, governor: Arc<dyn BandwidthGovernor>) -> Self {
        Self { inner, governor }
    }
}

#[async_trait]
impl FileSource for ThrottledFileSource {
    async fn prefetch(
        &self,
        conn: &ResolvedAccess,
        files: &[RemoteEntry],
        cancel: &CancellationToken,
    ) -> Result<std::collections::HashMap<String, Vec<u8>>, ConnectorError> {
        let throttle = self
            .governor
            .throttle(&file_scopes(conn), BandwidthDirection::Download);
        if throttle.as_ref().is_some_and(|t| t.limit_bps().is_some()) {
            // Pace the network reader itself under an active limit.
            return Ok(Default::default());
        }
        let files = self.inner.prefetch(conn, files, cancel).await?;
        if let Some(throttle) = throttle {
            let bytes = files.values().map(|b| b.len() as u64).sum();
            cancel
                .run_until_cancelled(throttle.acquire(bytes))
                .await
                .ok_or_else(ConnectorError::cancelled)?;
        }
        Ok(files)
    }

    fn supports(&self, access: AccessKind) -> bool {
        self.inner.supports(access)
    }

    async fn list(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
    ) -> Result<FileListing, ConnectorError> {
        self.inner.list(conn, root, filter, cancel).await
    }

    async fn list_observed(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
        observer: Arc<dyn arka_application::ports::ListingObserver>,
    ) -> Result<FileListing, ConnectorError> {
        self.inner
            .list_observed(conn, root, filter, cancel, observer)
            .await
    }

    async fn read_dir(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError> {
        self.inner.read_dir(conn, path).await
    }

    async fn open(
        &self,
        conn: &ResolvedAccess,
        path: &str,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError> {
        let reader = self.inner.open(conn, path).await?;
        Ok(wrap_reader(
            &*self.governor,
            &file_scopes(conn),
            BandwidthDirection::Download,
            reader,
        ))
    }
}

/// [`FileWriter`] (restores of files) through the upload buckets of the server.
pub struct ThrottledFileWriter {
    inner: Arc<dyn FileWriter>,
    governor: Arc<dyn BandwidthGovernor>,
}

impl ThrottledFileWriter {
    #[must_use]
    pub fn new(inner: Arc<dyn FileWriter>, governor: Arc<dyn BandwidthGovernor>) -> Self {
        Self { inner, governor }
    }
}

#[async_trait]
impl FileWriter for ThrottledFileWriter {
    fn supports(&self, access: AccessKind) -> bool {
        self.inner.supports(access)
    }

    async fn check_writable(
        &self,
        conn: &ResolvedAccess,
        dir: &RemotePath,
    ) -> Result<(), ConnectorError> {
        self.inner.check_writable(conn, dir).await
    }

    async fn exists(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Option<RemoteStat>, ConnectorError> {
        self.inner.exists(conn, path).await
    }

    async fn create_dir_all(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<(), ConnectorError> {
        self.inner.create_dir_all(conn, path).await
    }

    async fn write_atomic(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        meta: &EntryMeta,
        data: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
    ) -> Result<u64, ConnectorError> {
        let ctx = ctx.with_throttle(
            self.governor
                .throttle(&file_scopes(conn), BandwidthDirection::Upload),
        );
        let data = super::io::throttled_reader(data, &ctx);
        self.inner.write_atomic(conn, path, meta, data, &ctx).await
    }

    fn renamed(&self, conn: &ResolvedAccess, relative: &str) -> Option<String> {
        self.inner.renamed(conn, relative)
    }
}

/// [`RemoteFs`] (the file explorer) through the buckets of the server.
pub struct ThrottledRemoteFs {
    inner: Arc<dyn arka_application::files::ports::RemoteFs>,
    governor: Arc<dyn BandwidthGovernor>,
}

impl ThrottledRemoteFs {
    #[must_use]
    pub fn new(
        inner: Arc<dyn arka_application::files::ports::RemoteFs>,
        governor: Arc<dyn BandwidthGovernor>,
    ) -> Self {
        Self { inner, governor }
    }
}

#[async_trait]
impl arka_application::files::ports::RemoteFs for ThrottledRemoteFs {
    fn supports(&self, access: AccessKind) -> bool {
        self.inner.supports(access)
    }

    async fn home(&self, conn: &ResolvedAccess) -> Result<RemotePath, ConnectorError> {
        self.inner.home(conn).await
    }

    async fn list(
        &self,
        conn: &ResolvedAccess,
        dir: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError> {
        self.inner.list(conn, dir).await
    }

    async fn stat(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Option<RemoteStat>, ConnectorError> {
        self.inner.stat(conn, path).await
    }

    async fn read(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        range: Option<ByteRange>,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError> {
        let reader = self.inner.read(conn, path, range).await?;
        Ok(wrap_reader(
            &*self.governor,
            &file_scopes(conn),
            BandwidthDirection::Download,
            reader,
        ))
    }

    async fn write_atomic(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        meta: &EntryMeta,
        data: Box<dyn AsyncRead + Unpin + Send>,
        expect: Precondition,
        ctx: &TransferContext,
    ) -> Result<RemoteStat, ConnectorError> {
        let ctx = ctx.with_throttle(
            self.governor
                .throttle(&file_scopes(conn), BandwidthDirection::Upload),
        );
        let data = super::io::throttled_reader(data, &ctx);
        self.inner
            .write_atomic(conn, path, meta, data, expect, &ctx)
            .await
    }

    async fn create_dir(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<(), ConnectorError> {
        self.inner.create_dir(conn, path).await
    }

    async fn rename(
        &self,
        conn: &ResolvedAccess,
        from: &RemotePath,
        to: &RemotePath,
        overwrite: bool,
    ) -> Result<(), ConnectorError> {
        self.inner.rename(conn, from, to, overwrite).await
    }

    async fn remove(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        recursive: bool,
        ctx: &TransferContext,
    ) -> Result<RemoveStats, ConnectorError> {
        self.inner.remove(conn, path, recursive, ctx).await
    }
}

/// [`DatabaseDumper`] whose output goes through the download buckets of the server, when it
/// limits its databases.
pub struct ThrottledDumper {
    inner: Arc<dyn DatabaseDumper>,
    governor: Arc<dyn BandwidthGovernor>,
}

impl ThrottledDumper {
    #[must_use]
    pub fn new(inner: Arc<dyn DatabaseDumper>, governor: Arc<dyn BandwidthGovernor>) -> Self {
        Self { inner, governor }
    }
}

#[async_trait]
impl DatabaseDumper for ThrottledDumper {
    fn supports(&self, access: AccessKind) -> bool {
        self.inner.supports(access)
    }

    async fn list_databases(
        &self,
        conn: &ResolvedAccess,
    ) -> Result<Vec<DatabaseInfo>, ConnectorError> {
        self.inner.list_databases(conn).await
    }

    async fn inspect(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<DbCatalog, ConnectorError> {
        self.inner.inspect(conn, db).await
    }

    async fn estimate(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        selection: &TableSelection,
    ) -> Result<ByteSize, ConnectorError> {
        self.inner.estimate(conn, db, selection).await
    }

    fn dump_file_name(&self, db: &DbName) -> String {
        self.inner.dump_file_name(db)
    }

    async fn dump(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        selection: &TableSelection,
        out: &mut (dyn AsyncWrite + Unpin + Send),
        ctx: &TransferContext,
    ) -> Result<DumpStats, ConnectorError> {
        let throttle = self
            .governor
            .throttle(&database_scopes(conn), BandwidthDirection::Download);
        let ctx = ctx.with_throttle(throttle);
        match super::io::ctx_pace(&ctx) {
            Some(pace) => {
                let mut paced = ThrottledWrite::new(out, pace);
                self.inner.dump(conn, db, selection, &mut paced, &ctx).await
            }
            None => self.inner.dump(conn, db, selection, out, &ctx).await,
        }
    }
}

/// [`DatabaseRestorer`] whose dump goes up through the buckets of the server, when it limits
/// its databases.
pub struct ThrottledRestorer {
    inner: Arc<dyn DatabaseRestorer>,
    governor: Arc<dyn BandwidthGovernor>,
}

impl ThrottledRestorer {
    #[must_use]
    pub fn new(inner: Arc<dyn DatabaseRestorer>, governor: Arc<dyn BandwidthGovernor>) -> Self {
        Self { inner, governor }
    }
}

#[async_trait]
impl DatabaseRestorer for ThrottledRestorer {
    fn supports(&self, access: AccessKind) -> bool {
        self.inner.supports(access)
    }

    async fn database_exists(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<bool, ConnectorError> {
        self.inner.database_exists(conn, db).await
    }

    async fn restore_tracked(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        mode: &arka_domain::restore::DbRestoreMode,
        tables: &arka_domain::tasks::TableFilter,
        sql: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
        created: &DatabaseCreation,
    ) -> Result<DbRestoreStats, ConnectorError> {
        let ctx = ctx.with_throttle(
            self.governor
                .throttle(&database_scopes(conn), BandwidthDirection::Upload),
        );
        let sql = super::io::throttled_reader(sql, &ctx);
        self.inner
            .restore_tracked(conn, db, mode, tables, sql, &ctx, created)
            .await
    }

    async fn count_rows(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        tables: &[String],
    ) -> Result<Vec<(String, u64)>, ConnectorError> {
        self.inner.count_rows(conn, db, tables).await
    }

    async fn drop_database(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<(), ConnectorError> {
        self.inner.drop_database(conn, db).await
    }
}
