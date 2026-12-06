//! SQLite databases (ADR-007, SDD §11.2): `DatabaseDumper` and `DatabaseRestorer` of the
//! database files reached through the `Local` access of this computer or the `Sftp` access
//! of a server ([`arka_engines::sqlite`]).
//!
//! - **What a version keeps**: the consistent copy of the database itself
//!   (`db/<file>.sqlite`), not a SQL dump: it restores byte-exact (page size, `user_version`,
//!   `application_id`, FTS and `WITHOUT ROWID` tables, AUTOINCREMENT sequences), the data
//!   explorer opens it without converting anything and any `sqlite3` reads it without Arka.
//! - **Copy**: locally `VACUUM INTO` a work folder; over SFTP `sqlite3 .backup` on the
//!   server or, without it, the file and its journal downloaded and folded locally (the
//!   version is then "con avisos": the copy may be inconsistent if it was being written).
//! - **Restore**: a whole file, or some tables (a new file with them, or those tables
//!   replaced in a copy of the current file), checked and written atomically (temporary
//!   name → rename). Replacing removes the journals of the old file first (`-wal`, `-shm`,
//!   `-journal`): a stale WAL would be replayed over the new database.
//!
//! The work folder (`<temp>/arka-sqlite/<id>`, `0700`) is removed after every operation.

use std::path::{Path, PathBuf};

use arka_application::dto::{DbEngine, TableKind};
use arka_application::ports::{
    ConnectorError, ConnectorErrorKind, DatabaseCreation, DatabaseDumper, DatabaseInfo,
    DatabaseRestorer, DbCatalog, DbObjectStats, DbRestoreStats, DumpStats, DumpWarning,
    ResolvedAccess, TableDumpDetail, TableDumpStats, TableInfo, Transfer, TransferContext,
};
use arka_domain::inventory::AccessKind;
use arka_domain::restore::DbRestoreMode;
use arka_domain::shared::ByteSize;
use arka_domain::tasks::{DbName, RemotePath, TableFilter, TableSelection};
use arka_engines::local_write::{self, WriteMeta};
use arka_engines::sftp::SftpClient;
use arka_engines::sqlite::{self as engine, SqliteDescription, remote};
use arka_engines::ssh_exec;
use arka_engines::ssh_tunnel::SshTunnelInfo;
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::io::AsyncReadExt;

use super::compat::FuturesRead;
use super::{HostKeyPolicy, conn_info, map_engine_error, native_path};

/// See the module docs.
#[derive(Debug, Clone)]
pub struct SqliteConnector {
    work_root: PathBuf,
}

impl Default for SqliteConnector {
    fn default() -> Self {
        Self::new()
    }
}

/// A work folder, removed by [`WorkDir::finish`] (awaited, so nothing stays once the
/// operation returns) or, if the operation is dropped half-way, when dropped.
struct WorkDir(PathBuf);

impl WorkDir {
    fn path(&self) -> &Path {
        &self.0
    }

    /// Removes the folder before returning.
    async fn finish(mut self) {
        // An empty path tells `drop` there is nothing left to remove.
        let path = std::mem::take(&mut self.0);
        let _ = tokio::fs::remove_dir_all(&path).await;
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        if self.0.as_os_str().is_empty() {
            return;
        }
        let path = self.0.clone();
        // Never block the runtime: the removal runs on a blocking thread when there is one.
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn_blocking(move || {
                    let _ = std::fs::remove_dir_all(path);
                });
            }
            Err(_) => {
                let _ = std::fs::remove_dir_all(path);
            }
        }
    }
}

fn invalid(message: impl Into<String>) -> ConnectorError {
    ConnectorError::new(ConnectorErrorKind::InvalidInput, message)
}

/// A new database whose file someone created meanwhile: nothing is written over it.
fn already_exists(path: &str) -> ConnectorError {
    ConnectorError::new(
        ConnectorErrorKind::Conflict,
        format!("the database {path} already exists"),
    )
}

fn io_err(e: &std::io::Error, context: &Path) -> ConnectorError {
    super::map_io_error(e, &context.display().to_string())
}

/// The database file of an access (set by the caller from the source or the target).
fn file_of(conn: &ResolvedAccess) -> Result<RemotePath, ConnectorError> {
    conn.sqlite_file()
        .cloned()
        .ok_or_else(|| invalid("no SQLite database file for this access"))
}

fn tunnel_of(info: &arka_engines::sftp::SftpConnInfo) -> SshTunnelInfo {
    SshTunnelInfo {
        host: info.host.clone(),
        port: info.port,
        user: info.user.clone(),
        auth: info.auth.clone(),
        expected_host_key: info.expected_host_key.clone(),
        jump: info.jump.clone().map(Box::new),
    }
}

fn progress(ctx: &TransferContext) -> impl Fn(u64) + Send + Sync + '_ {
    move |bytes| {
        ctx.report(Transfer {
            bytes,
            items: 0,
            current_item: None,
        });
    }
}

/// What a copy of the database produced.
struct Copy {
    /// The consistent database in the work folder.
    file: PathBuf,
    warning: Option<DumpWarning>,
}

impl SqliteConnector {
    #[must_use]
    pub fn new() -> Self {
        Self {
            work_root: std::env::temp_dir().join("arka-sqlite"),
        }
    }

    /// Work folders under `root` (tests, or the staging area).
    #[must_use]
    pub fn with_work_root(root: PathBuf) -> Self {
        Self { work_root: root }
    }

    async fn work_dir(&self) -> Result<WorkDir, ConnectorError> {
        let dir = self.work_root.join(uuid::Uuid::now_v7().to_string());
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| io_err(&e, &dir))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in [&self.work_root, &dir] {
                let _ =
                    tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).await;
            }
        }
        Ok(WorkDir(dir))
    }

    async fn sftp(conn: &ResolvedAccess) -> Result<SftpClient, ConnectorError> {
        let info = conn_info(conn, HostKeyPolicy::RequireTrusted)?;
        SftpClient::connect(&info).await.map_err(map_engine_error)
    }

    /// A consistent copy of the database of `conn` in `work` (see the module docs).
    async fn copy(
        &self,
        conn: &ResolvedAccess,
        work: &Path,
        ctx: &TransferContext,
    ) -> Result<Copy, ConnectorError> {
        let path = file_of(conn)?;
        let target = work.join("copy.sqlite");
        match conn.kind() {
            AccessKind::Local => {
                engine::snapshot_async(native_path(path.as_str()), target.clone(), &ctx.cancel)
                    .await
                    .map_err(map_engine_error)?;
                Ok(Copy {
                    file: target,
                    warning: None,
                })
            }
            AccessKind::Sftp => {
                let info = conn_info(conn, HostKeyPolicy::RequireTrusted)?;
                let client = SftpClient::connect(&info).await.map_err(map_engine_error)?;
                // Without a session that can run commands, the file is downloaded as it is.
                let exec = match ssh_exec::connect(&tunnel_of(&info)).await {
                    Ok(exec) => Some(exec),
                    Err(e) => {
                        tracing::debug!(error = %e, "no SSH exec session for sqlite3");
                        None
                    }
                };
                let report = progress(ctx);
                let fetched = remote::fetch(
                    &client,
                    exec.as_ref(),
                    path.as_str(),
                    work,
                    &report,
                    &ctx.cancel,
                )
                .await;
                if let Some(exec) = exec {
                    exec.close().await;
                }
                client.close().await;
                let fetched = fetched.map_err(map_engine_error)?;
                match fetched.method {
                    remote::RemoteMethod::Backup => Ok(Copy {
                        file: fetched.database,
                        warning: None,
                    }),
                    remote::RemoteMethod::Download => {
                        engine::recover_async(fetched.database, target.clone(), &ctx.cancel)
                            .await
                            .map_err(map_engine_error)?;
                        let why = fetched
                            .reason
                            .unwrap_or_else(|| "sqlite3 no está disponible".to_owned());
                        Ok(Copy {
                            file: target,
                            warning: Some(DumpWarning {
                                code: "SqliteCopyNotConsistent".to_owned(),
                                message: format!(
                                    "Copia de {path} descargada tal cual ({why}): si la base de \
                                     datos se estaba escribiendo, puede no ser coherente. \
                                     Instala sqlite3 en el servidor para una copia coherente"
                                ),
                            }),
                        })
                    }
                }
            }
            other => Err(invalid(format!(
                "SQLite files are not reached through {other}"
            ))),
        }
    }

    /// Size of the database file and its WAL (the estimate of `Preparing`).
    async fn file_size(conn: &ResolvedAccess) -> Result<u64, ConnectorError> {
        let path = file_of(conn)?;
        match conn.kind() {
            AccessKind::Local => {
                let mut total = 0;
                for (i, candidate) in [path.as_str().to_owned(), format!("{path}-wal")]
                    .iter()
                    .enumerate()
                {
                    let native = native_path(candidate);
                    match tokio::fs::metadata(&native).await {
                        Ok(md) => total += md.len(),
                        Err(e) if i == 0 => return Err(io_err(&e, &native)),
                        Err(_) => {}
                    }
                }
                Ok(total)
            }
            AccessKind::Sftp => {
                let client = Self::sftp(conn).await?;
                let main = client.stat(path.as_str()).await;
                let wal = client.stat(&format!("{path}-wal")).await;
                client.close().await;
                let main = main.map_err(map_engine_error)?.ok_or_else(|| {
                    ConnectorError::new(ConnectorErrorKind::NotFound, path.to_string())
                })?;
                Ok(main.size + wal.ok().flatten().map_or(0, |w| w.size))
            }
            other => Err(invalid(format!(
                "SQLite files are not reached through {other}"
            ))),
        }
    }

    /// Streams `file` into `out`, reporting the bytes.
    async fn stream(
        file: &Path,
        out: &mut (dyn AsyncWrite + Unpin + Send),
        ctx: &TransferContext,
    ) -> Result<u64, ConnectorError> {
        let mut reader = tokio::fs::File::open(file)
            .await
            .map_err(|e| io_err(&e, file))?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        loop {
            ctx.check()?;
            let n = reader.read(&mut buf).await.map_err(|e| io_err(&e, file))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])
                .await
                .map_err(|e| super::map_io_error(&e, "dump"))?;
            total += n as u64;
            ctx.report(Transfer {
                bytes: total,
                items: 0,
                current_item: None,
            });
        }
        out.flush()
            .await
            .map_err(|e| super::map_io_error(&e, "dump"))?;
        Ok(total)
    }

    /// The database of a version, written from the stream of the restore into `work`.
    async fn receive(
        data: Box<dyn AsyncRead + Unpin + Send>,
        target: &Path,
        ctx: &TransferContext,
    ) -> Result<u64, ConnectorError> {
        let mut reader = FuturesRead(data);
        let mut file = tokio::fs::File::create(target)
            .await
            .map_err(|e| io_err(&e, target))?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        loop {
            ctx.check()?;
            let n = reader
                .read(&mut buf)
                .await
                .map_err(|e| super::map_io_error(&e, "version"))?;
            if n == 0 {
                break;
            }
            tokio::io::AsyncWriteExt::write_all(&mut file, &buf[..n])
                .await
                .map_err(|e| io_err(&e, target))?;
            total += n as u64;
            ctx.report(Transfer {
                bytes: total,
                items: 0,
                current_item: None,
            });
        }
        tokio::io::AsyncWriteExt::flush(&mut file)
            .await
            .map_err(|e| io_err(&e, target))?;
        Ok(total)
    }

    /// Writes `file` over the database of `conn`, atomically; a replacement removes the old
    /// journals first.
    async fn write_back(
        conn: &ResolvedAccess,
        file: &Path,
        replaces: bool,
        ctx: &TransferContext,
    ) -> Result<(), ConnectorError> {
        let path = file_of(conn)?;
        let reader = tokio::fs::File::open(file)
            .await
            .map_err(|e| io_err(&e, file))?;
        let report = progress(ctx);
        match conn.kind() {
            AccessKind::Local => {
                let target = native_path(path.as_str());
                if let Some(dir) = target.parent() {
                    local_write::create_dir_all(dir)
                        .await
                        .map_err(map_engine_error)?;
                }
                let mode = local_write::stat(&target)
                    .await
                    .map_err(map_engine_error)?
                    .and_then(|s| s.mode)
                    .or(Some(0o644));
                let meta = WriteMeta { mtime: None, mode };
                let temp = local_write::write_temp(&target, meta, reader, &report, &ctx.cancel)
                    .await
                    .map_err(map_engine_error)?;
                if !replaces
                    && local_write::stat(&target)
                        .await
                        .map_err(map_engine_error)?
                        .is_some()
                {
                    // A new database never replaces a file someone created meanwhile.
                    local_write::discard_temp(temp).await;
                    return Err(already_exists(path.as_str()));
                }
                if replaces {
                    for journal in engine::journal_paths(path.as_str()) {
                        let native = native_path(&journal);
                        match tokio::fs::remove_file(&native).await {
                            Ok(()) => {}
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                            Err(e) => {
                                local_write::discard_temp(temp).await;
                                return Err(io_err(&e, &native));
                            }
                        }
                    }
                }
                local_write::commit_temp(temp)
                    .await
                    .map_err(map_engine_error)?;
                Ok(())
            }
            AccessKind::Sftp => {
                let client = Self::sftp(conn).await?;
                let result = async {
                    let dir = path
                        .as_str()
                        .rsplit_once('/')
                        .map_or("/", |(d, _)| if d.is_empty() { "/" } else { d });
                    client.create_dir_all(dir).await?;
                    let mode = client
                        .stat(path.as_str())
                        .await?
                        .and_then(|s| s.mode)
                        .or(Some(0o644));
                    let meta = WriteMeta { mtime: None, mode };
                    let temp = client
                        .write_temp(path.as_str(), meta, reader, &report, &ctx.cancel)
                        .await?;
                    if !replaces && client.stat(path.as_str()).await?.is_some() {
                        client.discard_temp(temp).await;
                        return Err(arka_engines::EngineError::AlreadyExists(format!(
                            "the database {} already exists",
                            path.as_str()
                        )));
                    }
                    if replaces {
                        for journal in engine::journal_paths(path.as_str()) {
                            if client.stat(&journal).await?.is_some()
                                && let Err(e) = client.remove_file(&journal).await
                            {
                                client.discard_temp(temp).await;
                                return Err(e);
                            }
                        }
                    }
                    client.commit_temp(temp).await.map(|_| ())
                }
                .await;
                client.close().await;
                result.map_err(map_engine_error)
            }
            other => Err(invalid(format!(
                "SQLite files are not reached through {other}"
            ))),
        }
    }

    /// The database of `conn` as it is now, readable locally (validation of a restore).
    async fn readable(
        &self,
        conn: &ResolvedAccess,
        work: &Path,
        ctx: &TransferContext,
    ) -> Result<PathBuf, ConnectorError> {
        let path = file_of(conn)?;
        match conn.kind() {
            AccessKind::Local => Ok(native_path(path.as_str())),
            _ => {
                let client = Self::sftp(conn).await?;
                let local = work.join("current.sqlite");
                let report = progress(ctx);
                let result =
                    remote::download(&client, path.as_str(), &local, &report, &ctx.cancel).await;
                client.close().await;
                result.map_err(map_engine_error)?;
                Ok(local)
            }
        }
    }
}

fn table_stats(description: &SqliteDescription) -> Vec<TableDumpStats> {
    description
        .tables
        .iter()
        .filter(|t| t.kind == "table")
        .map(|t| TableDumpStats {
            name: t.name.clone(),
            rows: t.rows.unwrap_or(0),
            bytes: t.bytes.unwrap_or(0),
            detail: TableDumpDetail {
                schema: None,
                engine: Some("sqlite".to_owned()),
                collation: None,
                data_bytes: t.bytes,
                index_bytes: None,
                sha256: t.sha256.clone(),
                create_sql: Some(t.create_sql.clone()),
            },
        })
        .collect()
}

fn object_stats(description: &SqliteDescription) -> Vec<DbObjectStats> {
    description
        .objects
        .iter()
        .map(|o| DbObjectStats {
            kind: o.kind.to_owned(),
            name: o.name.clone(),
            definition_sha256: Some(o.sha256.clone()),
            definer: None,
        })
        .collect()
}

/// Narrows the copy to the selection of the source: only some tables (a new file with
/// them), and the excluded data emptied. Returns the file to store.
async fn apply_selection(
    copy: PathBuf,
    work: &Path,
    selection: &TableSelection,
    ctx: &TransferContext,
) -> Result<PathBuf, ConnectorError> {
    let excluded: Vec<String> = selection
        .exclude_data()
        .iter()
        .map(|t| t.as_str().to_owned())
        .collect();
    let file = match selection.tables() {
        TableFilter::All => copy,
        TableFilter::Only(list) => {
            let tables: Vec<String> = list.iter().map(|t| t.as_str().to_owned()).collect();
            let narrowed = work.join("selection.sqlite");
            let (from, to) = (copy.clone(), narrowed.clone());
            engine::blocking(&ctx.cancel, move |_, token| {
                engine::copy_tables(&from, &to, &tables, token)
            })
            .await
            .map_err(map_engine_error)?;
            narrowed
        }
    };
    if !excluded.is_empty() {
        let target = file.clone();
        engine::blocking(&ctx.cancel, move |_, _| {
            let conn = rusqlite::Connection::open(&target)
                .map_err(|e| arka_engines::EngineError::Io(e.to_string()))?;
            for table in &excluded {
                let sql = format!("DELETE FROM {}", engine::quote_ident(table));
                if let Err(e) = conn.execute_batch(&sql) {
                    tracing::debug!(table = %table, error = %e, "excluded data not emptied");
                }
            }
            conn.execute_batch("VACUUM")
                .map_err(|e| arka_engines::EngineError::Io(e.to_string()))
        })
        .await
        .map_err(map_engine_error)?;
    }
    Ok(file)
}

#[async_trait]
impl DatabaseDumper for SqliteConnector {
    fn supports(&self, access: AccessKind) -> bool {
        matches!(access, AccessKind::Local | AccessKind::Sftp)
    }

    fn dump_file_name(&self, db: &DbName) -> String {
        format!("{db}.sqlite")
    }

    /// A file access has no list of databases: the wizard picks a file.
    async fn list_databases(
        &self,
        _conn: &ResolvedAccess,
    ) -> Result<Vec<DatabaseInfo>, ConnectorError> {
        Ok(Vec::new())
    }

    async fn inspect(
        &self,
        conn: &ResolvedAccess,
        _db: &DbName,
    ) -> Result<DbCatalog, ConnectorError> {
        let cancel = tokio_util::sync::CancellationToken::new();
        let description = match conn.kind() {
            // A local file is read in place (read-only).
            AccessKind::Local => {
                let path = native_path(file_of(conn)?.as_str());
                engine::describe_async(path, false, None, &cancel)
                    .await
                    .map_err(map_engine_error)?
            }
            _ => {
                let work = self.work_dir().await?;
                let ctx = TransferContext::detached(cancel.clone());
                let described = async {
                    let copy = self.copy(conn, work.path(), &ctx).await?;
                    engine::describe_async(copy.file, false, None, &cancel)
                        .await
                        .map_err(map_engine_error)
                }
                .await;
                work.finish().await;
                described?
            }
        };
        Ok(DbCatalog {
            engine: DbEngine::Sqlite,
            server_version: description.library_version.clone(),
            tables: description
                .tables
                .iter()
                .map(|t| TableInfo {
                    name: t.name.clone(),
                    kind: if t.kind == "view" {
                        TableKind::View
                    } else {
                        TableKind::Table
                    },
                    rows: t.rows,
                    size: ByteSize::new(t.bytes.unwrap_or(0)),
                })
                .collect(),
        })
    }

    async fn estimate(
        &self,
        conn: &ResolvedAccess,
        _db: &DbName,
        _selection: &TableSelection,
    ) -> Result<ByteSize, ConnectorError> {
        // The copy is at most the file with its WAL; the work folder holds one more copy.
        Self::file_size(conn).await.map(ByteSize::new)
    }

    async fn dump(
        &self,
        conn: &ResolvedAccess,
        _db: &DbName,
        selection: &TableSelection,
        out: &mut (dyn AsyncWrite + Unpin + Send),
        ctx: &TransferContext,
    ) -> Result<DumpStats, ConnectorError> {
        ctx.check()?;
        let work = self.work_dir().await?;
        let result = self.dump_in(conn, &work, selection, out, ctx).await;
        work.finish().await;
        result
    }
}

impl SqliteConnector {
    /// [`DatabaseDumper::dump`] inside its work folder.
    async fn dump_in(
        &self,
        conn: &ResolvedAccess,
        work: &WorkDir,
        selection: &TableSelection,
        out: &mut (dyn AsyncWrite + Unpin + Send),
        ctx: &TransferContext,
    ) -> Result<DumpStats, ConnectorError> {
        let copy = self.copy(conn, work.path(), ctx).await?;
        let file = apply_selection(copy.file, work.path(), selection, ctx).await?;
        let description = engine::describe_async(file.clone(), true, None, &ctx.cancel)
            .await
            .map_err(map_engine_error)?;
        let bytes = Self::stream(&file, out, ctx).await?;
        Ok(DumpStats {
            engine: DbEngine::Sqlite,
            server_version: description.library_version.clone(),
            tables: u32::try_from(
                description
                    .tables
                    .iter()
                    .filter(|t| t.kind == "table")
                    .count(),
            )
            .unwrap_or(u32::MAX),
            rows: description.rows(),
            bytes,
            per_table: table_stats(&description),
            objects: object_stats(&description),
            warnings: copy.warning.into_iter().collect(),
        })
    }
}

#[async_trait]
impl DatabaseRestorer for SqliteConnector {
    fn supports(&self, access: AccessKind) -> bool {
        matches!(access, AccessKind::Local | AccessKind::Sftp)
    }

    async fn database_exists(
        &self,
        conn: &ResolvedAccess,
        _db: &DbName,
    ) -> Result<bool, ConnectorError> {
        let path = file_of(conn)?;
        match conn.kind() {
            AccessKind::Local => Ok(local_write::stat(&native_path(path.as_str()))
                .await
                .map_err(map_engine_error)?
                .is_some_and(|s| !s.is_dir)),
            _ => {
                let client = Self::sftp(conn).await?;
                let stat = client.stat(path.as_str()).await;
                client.close().await;
                Ok(stat.map_err(map_engine_error)?.is_some_and(|s| !s.is_dir))
            }
        }
    }

    async fn restore_tracked(
        &self,
        conn: &ResolvedAccess,
        _db: &DbName,
        mode: &DbRestoreMode,
        tables: &TableFilter,
        sql: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
        created: &DatabaseCreation,
    ) -> Result<DbRestoreStats, ConnectorError> {
        let work = self.work_dir().await?;
        let result = self
            .restore_in(conn, &work, mode, tables, sql, ctx, created)
            .await;
        work.finish().await;
        result
    }

    async fn count_rows(
        &self,
        conn: &ResolvedAccess,
        _db: &DbName,
        tables: &[String],
    ) -> Result<Vec<(String, u64)>, ConnectorError> {
        let work = self.work_dir().await?;
        let ctx = TransferContext::detached(tokio_util::sync::CancellationToken::new());
        let counted = async {
            let file = self.readable(conn, work.path(), &ctx).await?;
            engine::count_rows_async(file, tables.to_vec())
                .await
                .map_err(map_engine_error)
        }
        .await;
        work.finish().await;
        counted
    }

    async fn drop_database(
        &self,
        conn: &ResolvedAccess,
        _db: &DbName,
    ) -> Result<(), ConnectorError> {
        let path = file_of(conn)?;
        let mut files = vec![path.as_str().to_owned()];
        files.extend(engine::journal_paths(path.as_str()));
        match conn.kind() {
            AccessKind::Local => {
                for file in files {
                    match tokio::fs::remove_file(native_path(&file)).await {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => return Err(io_err(&e, Path::new(&file))),
                    }
                }
                Ok(())
            }
            _ => {
                let client = Self::sftp(conn).await?;
                let mut result = Ok(());
                for file in files {
                    match client.stat(&file).await {
                        Ok(Some(_)) => {
                            if let Err(e) = client.remove_file(&file).await {
                                result = Err(map_engine_error(e));
                            }
                        }
                        Ok(None) => {}
                        Err(e) => result = Err(map_engine_error(e)),
                    }
                }
                client.close().await;
                result
            }
        }
    }
}

impl SqliteConnector {
    /// [`DatabaseRestorer::restore_tracked`] inside its work folder.
    #[allow(clippy::too_many_arguments)]
    async fn restore_in(
        &self,
        conn: &ResolvedAccess,
        work: &WorkDir,
        mode: &DbRestoreMode,
        tables: &TableFilter,
        sql: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
        created: &DatabaseCreation,
    ) -> Result<DbRestoreStats, ConnectorError> {
        let version = work.path().join("version.sqlite");
        let bytes = Self::receive(sql, &version, ctx).await?;
        engine::check_async(version.clone())
            .await
            .map_err(map_engine_error)?;
        let (file, written) = match tables {
            TableFilter::All => {
                let description = engine::describe_async(version.clone(), false, None, &ctx.cancel)
                    .await
                    .map_err(map_engine_error)?;
                let names = description
                    .tables
                    .iter()
                    .filter(|t| t.kind == "table")
                    .map(|t| t.name.clone())
                    .collect();
                (version, names)
            }
            TableFilter::Only(list) => {
                let names: Vec<String> = list.iter().map(|t| t.as_str().to_owned()).collect();
                if mode.replaces() {
                    // Those tables replaced in a copy of the current database.
                    let current = self.copy(conn, work.path(), ctx).await?.file;
                    let (target, from) = (current.clone(), version.clone());
                    let written = engine::blocking(&ctx.cancel, move |_, token| {
                        engine::replace_tables(&target, &from, &names, token)
                    })
                    .await
                    .map_err(map_engine_error)?;
                    (current, written)
                } else {
                    let narrowed = work.path().join("new.sqlite");
                    let (from, to) = (version.clone(), narrowed.clone());
                    let written = engine::blocking(&ctx.cancel, move |_, token| {
                        engine::copy_tables(&from, &to, &names, token)
                    })
                    .await
                    .map_err(map_engine_error)?;
                    (narrowed, written)
                }
            }
        };
        ctx.check()?;
        Self::write_back(conn, &file, mode.replaces(), ctx).await?;
        if !mode.replaces() {
            // The new file is in place (the rename refused nothing above).
            created.mark_created();
        }
        let mut warnings = Vec::new();
        if mode.replaces() {
            warnings.push(
                "Si una aplicación tenía abierta la base de datos, reiníciala para que lea el \
                 fichero restaurado"
                    .to_owned(),
            );
        }
        Ok(DbRestoreStats {
            statements: 0,
            bytes,
            tables: written,
            warnings,
        })
    }
}

#[cfg(test)]
mod tests;
