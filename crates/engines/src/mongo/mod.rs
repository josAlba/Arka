//! MongoDB (RF-56, SDD §11.7): inspection with a small wire client ([`wire`]), dumps with
//! `mongodump --archive --gzip` streamed to the writer of the version, and restores with
//! `mongorestore --archive --gzip` fed from the version.
//!
//! The password never goes on a command line: the tools read it from a YAML `--config` file
//! written with `0600` in a private folder of their own, removed when the tool ends.
//! `--oplog` (a consistent point in time) is used for whole-instance dumps of a replica set
//! (`mongodump` refuses it together with `--db`).

pub mod bson;
pub mod wire;

use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use secrecy::ExposeSecret;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub use self::bson::{Doc, Value};
pub use self::wire::{MongoClient, MongoConnInfo, MongoTls};
use crate::cli_tools::{self, MONGODUMP, MONGORESTORE, PrivateDir};
use crate::common::{CancellationToken, EngineError, Progress, ProgressSink, Result};

/// The name of a whole-instance source (every database).
pub const ALL_DATABASES: &str = "*";

const READ_CHUNK: usize = 256 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const STDERR_LIMIT: usize = 64 * 1024;
/// Databases of the server itself: never listed as resources.
const SYSTEM_DATABASES: [&str; 3] = ["admin", "local", "config"];

/// What `hello` + `buildInfo` say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MongoServerInfo {
    pub version: String,
    /// The replica set the server belongs to.
    pub replica_set: Option<String>,
}

/// A database of the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MongoDatabase {
    pub name: String,
    pub size_bytes: Option<u64>,
}

/// A collection (or view) with its documents and sizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MongoCollection {
    pub name: String,
    /// `collection`, `view` or `timeseries`.
    pub kind: String,
    pub documents: Option<u64>,
    /// Uncompressed size of the documents.
    pub size_bytes: Option<u64>,
    pub storage_bytes: Option<u64>,
    pub index_bytes: Option<u64>,
}

/// Opens an authenticated client.
pub async fn connect(info: &MongoConnInfo) -> Result<MongoClient> {
    MongoClient::connect(info).await
}

/// Version and replica set of the server.
pub async fn server_info(client: &mut MongoClient) -> Result<MongoServerInfo> {
    let build = client
        .command("admin", Doc::new().with("buildInfo", Value::Int32(1)))
        .await?;
    Ok(MongoServerInfo {
        version: build.str("version").unwrap_or_default().to_owned(),
        replica_set: client.replica_set().map(str::to_owned),
    })
}

/// The databases the user can see (without `admin`, `local` and `config`).
pub async fn list_databases(client: &mut MongoClient) -> Result<Vec<MongoDatabase>> {
    let reply = client
        .command(
            "admin",
            Doc::new()
                .with("listDatabases", Value::Int32(1))
                .with("authorizedDatabases", Value::Bool(true)),
        )
        .await?;
    let mut out: Vec<MongoDatabase> = reply
        .get("databases")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_doc)
        .filter_map(|d| {
            let name = d.str("name")?.to_owned();
            (!SYSTEM_DATABASES.contains(&name.as_str())).then(|| MongoDatabase {
                size_bytes: d.i64("sizeOnDisk").and_then(|n| u64::try_from(n).ok()),
                name,
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Whether `db` exists (it has at least one collection).
pub async fn database_exists(client: &mut MongoClient, db: &str) -> Result<bool> {
    let reply = client
        .command(
            "admin",
            Doc::new()
                .with("listDatabases", Value::Int32(1))
                .with("nameOnly", Value::Bool(true))
                .with("authorizedDatabases", Value::Bool(true))
                .with(
                    "filter",
                    Value::Document(Doc::new().with("name", Value::String(db.to_owned()))),
                ),
        )
        .await?;
    Ok(reply
        .get("databases")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty()))
}

fn u64_of(doc: &Doc, key: &str) -> Option<u64> {
    doc.i64(key).and_then(|n| u64::try_from(n).ok())
}

/// The collections of `db` (the `system.*` ones left out), with their documents and sizes.
/// A collection whose statistics cannot be read keeps its name with unknown numbers.
pub async fn list_collections(client: &mut MongoClient, db: &str) -> Result<Vec<MongoCollection>> {
    let reply = client
        .command(
            db,
            Doc::new()
                .with("listCollections", Value::Int32(1))
                .with("authorizedCollections", Value::Bool(true)),
        )
        .await?;
    let batch: Vec<(String, String)> = reply
        .doc("cursor")
        .and_then(|c| c.get("firstBatch"))
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_doc)
        .filter_map(|d| {
            Some((
                d.str("name")?.to_owned(),
                d.str("type").unwrap_or("collection").to_owned(),
            ))
        })
        .filter(|(name, _)| !name.starts_with("system."))
        .collect();
    let mut out = Vec::with_capacity(batch.len());
    for (name, kind) in batch {
        let mut c = MongoCollection {
            name,
            kind,
            documents: None,
            size_bytes: None,
            storage_bytes: None,
            index_bytes: None,
        };
        if c.kind == "collection" {
            if let Ok(stats) = client
                .command(
                    db,
                    Doc::new().with("collStats", Value::String(c.name.clone())),
                )
                .await
            {
                c.documents = u64_of(&stats, "count");
                c.size_bytes = u64_of(&stats, "size");
                c.storage_bytes = u64_of(&stats, "storageSize");
                c.index_bytes = u64_of(&stats, "totalIndexSize");
            }
            if c.documents.is_none() {
                c.documents = count_documents(client, db, &c.name).await.ok();
            }
        }
        out.push(c);
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Exact number of documents of a collection (`count` without a filter).
pub async fn count_documents(client: &mut MongoClient, db: &str, collection: &str) -> Result<u64> {
    let reply = client
        .command(
            db,
            Doc::new().with("count", Value::String(collection.to_owned())),
        )
        .await?;
    Ok(u64_of(&reply, "n").unwrap_or(0))
}

/// Drops a database (only to undo a restore into a new database that Arka created).
pub async fn drop_database(client: &mut MongoClient, db: &str) -> Result<()> {
    client
        .command(db, Doc::new().with("dropDatabase", Value::Int32(1)))
        .await
        .map(|_| ())
}

// --- Tools -----------------------------------------------------------------------------------

/// YAML double-quoted scalar.
fn yaml_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The `--config` file of the tools: only the password.
fn config_yaml(info: &MongoConnInfo) -> String {
    format!("password: {}\n", yaml_quoted(info.password.expose_secret()))
}

/// The connection arguments shared by both tools (never the password).
fn connection_args(info: &MongoConnInfo, config: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        format!("--config={}", config.display()).into(),
        format!("--host={}", info.host).into(),
        format!("--port={}", info.port).into(),
        format!("--username={}", info.user).into(),
        format!("--authenticationDatabase={}", info.auth_source).into(),
    ];
    match info.tls {
        MongoTls::Disabled => {}
        MongoTls::Insecure => {
            args.push("--ssl".into());
            args.push("--tlsInsecure".into());
        }
        MongoTls::Verify => args.push("--ssl".into()),
    }
    args
}

/// What to dump.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MongoDumpOptions {
    /// The database, or [`ALL_DATABASES`].
    pub database: String,
    /// Collections left out (`--excludeCollection`, only with one database).
    pub exclude_collections: Vec<String>,
    /// `--oplog` (whole instance of a replica set).
    pub oplog: bool,
}

/// The arguments of `mongodump` (the password is never one of them).
pub fn dump_args(info: &MongoConnInfo, opts: &MongoDumpOptions, config: &Path) -> Vec<OsString> {
    let mut args = connection_args(info, config);
    if opts.database != ALL_DATABASES {
        args.push(format!("--db={}", opts.database).into());
        for c in &opts.exclude_collections {
            args.push(format!("--excludeCollection={c}").into());
        }
    }
    if opts.oplog {
        args.push("--oplog".into());
    }
    args.push("--archive".into());
    args.push("--gzip".into());
    args
}

/// What a dump wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MongoDumpStats {
    pub server: MongoServerInfo,
    /// `mongodump version: 100.10.0`.
    pub tool_version: String,
    /// Collections dumped (counted before the dump: documents written meanwhile may differ).
    pub collections: Vec<MongoCollection>,
    pub bytes: u64,
    pub oplog: bool,
}

/// Collects (a bounded part of) a child's standard error.
fn collect_stderr(stderr: Option<tokio::process::ChildStderr>) -> tokio::task::JoinHandle<String> {
    tokio::spawn(async move {
        let Some(mut stderr) = stderr else {
            return String::new();
        };
        let mut out = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            match stderr.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out.len() < STDERR_LIMIT {
                        out.extend_from_slice(buf.get(..n).unwrap_or_default());
                    }
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    })
}

/// The error of a tool from its standard error.
fn tool_error(tool: &str, stderr: &str) -> EngineError {
    let last = stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("failed")
        .trim();
    let lower = stderr.to_ascii_lowercase();
    let message = format!("{tool}: {last}");
    if lower.contains("authentication failed") || lower.contains("auth error") {
        EngineError::Auth(message)
    } else if lower.contains("not authorized") || lower.contains("unauthorized") {
        EngineError::PermissionDenied(message)
    } else if lower.contains("server selection error")
        || lower.contains("connection refused")
        || lower.contains("i/o timeout")
        || lower.contains("connection reset")
        || lower.contains("no reachable servers")
    {
        EngineError::Network(message)
    } else {
        EngineError::Protocol(message)
    }
}

/// Dumps to `out` (a `.archive.gz`) with `mongodump`. Reports bytes written and the
/// collections known before the dump.
pub async fn dump<W>(
    info: &MongoConnInfo,
    opts: &MongoDumpOptions,
    out: &mut W,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
) -> Result<MongoDumpStats>
where
    W: AsyncWrite + Unpin + ?Sized,
{
    crate::common::check_cancelled(cancel)?;
    let mut client = connect(info).await?;
    let server = server_info(&mut client).await?;
    let collections = if opts.database == ALL_DATABASES {
        let mut all = Vec::new();
        for db in list_databases(&mut client).await? {
            for mut c in list_collections(&mut client, &db.name).await? {
                c.name = format!("{}.{}", db.name, c.name);
                all.push(c);
            }
        }
        all
    } else {
        list_collections(&mut client, &opts.database)
            .await?
            .into_iter()
            .filter(|c| !opts.exclude_collections.contains(&c.name))
            .collect()
    };
    drop(client);
    let tool = cli_tools::find(&MONGODUMP).await?;
    let private = PrivateDir::new("arka-mongodump").await?;
    let config = private
        .write_private("mongodump.yaml", config_yaml(info).as_bytes())
        .await?;
    tracing::info!(db = %opts.database, oplog = opts.oplog, tool = %tool.version_text, server = %server.version, "mongodump started");
    let mut child = tokio::process::Command::new(&tool.path)
        .args(dump_args(info, opts, &config))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| EngineError::from_io(&e, &tool.path.display().to_string()))?;
    let stderr = collect_stderr(child.stderr.take());
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| EngineError::Internal("mongodump without stdout".to_owned()))?;
    let items = collections.len() as u64;
    let copied = copy_with_progress(&mut stdout, out, "mongodump", items, progress, cancel).await;
    let total = match copied {
        Ok(total) => total,
        Err(e) => {
            let _ = child.kill().await;
            return Err(e);
        }
    };
    let status = tokio::select! {
        biased;
        () = cancel.cancelled() => {
            let _ = child.kill().await;
            return Err(EngineError::Cancelled);
        }
        status = child.wait() => status.map_err(|e| EngineError::from_io(&e, "mongodump"))?,
    };
    let stderr = stderr.await.unwrap_or_default();
    drop(private);
    if !status.success() {
        tracing::warn!(%status, "mongodump failed");
        return Err(tool_error("mongodump", &stderr));
    }
    out.flush()
        .await
        .map_err(|e| EngineError::from_io(&e, "dump output"))?;
    Ok(MongoDumpStats {
        server,
        tool_version: tool.version_text,
        collections,
        bytes: total,
        oplog: opts.oplog,
    })
}

async fn copy_with_progress<R, W>(
    from: &mut R,
    to: &mut W,
    what: &str,
    items: u64,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
) -> Result<u64>
where
    R: AsyncRead + Unpin + ?Sized,
    W: AsyncWrite + Unpin + ?Sized,
{
    let mut total = 0u64;
    let mut last = Instant::now()
        .checked_sub(PROGRESS_INTERVAL)
        .unwrap_or_else(Instant::now);
    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        let n = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(EngineError::Cancelled),
            n = from.read(&mut buf) => n.map_err(|e| EngineError::from_io(&e, what))?,
        };
        if n == 0 {
            progress.report(Progress {
                bytes_done: total,
                items_done: items,
                items_total: Some(items),
                ..Progress::default()
            });
            return Ok(total);
        }
        let chunk = buf.get(..n).unwrap_or_default();
        to.write_all(chunk)
            .await
            .map_err(|e| EngineError::from_io(&e, what))?;
        total += n as u64;
        if last.elapsed() >= PROGRESS_INTERVAL {
            last = Instant::now();
            progress.report(Progress {
                bytes_done: total,
                items_total: Some(items),
                ..Progress::default()
            });
        }
    }
}

// --- Restore ---------------------------------------------------------------------------------

/// How a restore writes the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MongoRestoreMode {
    /// Into a database that does not exist yet.
    CreateNew,
    /// Over an existing one: each restored collection is dropped first (`--drop`).
    Replace,
}

/// What to restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MongoRestoreOptions {
    /// The database written (or [`ALL_DATABASES`] for a whole-instance version).
    pub target: String,
    pub mode: MongoRestoreMode,
    /// Only these collections (`None`: all).
    pub collections: Option<Vec<String>>,
}

/// What a restore did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MongoRestoreStats {
    pub documents: u64,
    pub failed: u64,
    pub bytes: u64,
    /// The archive carried an oplog and it was replayed.
    pub oplog_replayed: bool,
    pub warnings: Vec<String>,
}

/// The arguments of `mongorestore` (never the password). `oplog`: the archive carries one.
pub fn restore_args(
    info: &MongoConnInfo,
    opts: &MongoRestoreOptions,
    oplog: bool,
    config: &Path,
) -> Vec<OsString> {
    let mut args = connection_args(info, config);
    args.push("--archive".into());
    args.push("--gzip".into());
    args.push("--stopOnError".into());
    if opts.mode == MongoRestoreMode::Replace {
        args.push("--drop".into());
    }
    if opts.target == ALL_DATABASES {
        if oplog {
            args.push("--oplogReplay".into());
        }
    } else {
        // Whatever the database of the version, it lands in the target.
        args.push("--nsFrom=$db$.$coll$".into());
        args.push(format!("--nsTo={}.$coll$", opts.target).into());
        match &opts.collections {
            Some(list) => {
                for c in list {
                    args.push(format!("--nsInclude=*.{c}").into());
                }
            }
            None => args.push("--nsInclude=*.*".into()),
        }
    }
    args
}

/// `N document(s) restored successfully. M document(s) failed to restore.`
fn restored_counts(stderr: &str) -> (u64, u64) {
    for line in stderr.lines().rev() {
        if let Some(i) = line.find(" document(s) restored successfully") {
            let ok = line[..i]
                .rsplit(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            let failed = line
                .split(". ")
                .nth(1)
                .and_then(|rest| rest.split(' ').next())
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            return (ok, failed);
        }
    }
    (0, 0)
}

/// Bytes of the archive read before the tool starts, to look at its prelude.
const PEEK_LIMIT: usize = 4 * 1024 * 1024;

/// Restores the `.archive.gz` read from `input` with `mongorestore`. MongoDB creates a
/// database when its first document is written: with `CreateNew`, `created` is set once the
/// tool has started (the caller checks the name is free right before).
pub async fn restore<R>(
    info: &MongoConnInfo,
    opts: &MongoRestoreOptions,
    input: &mut R,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
    created: &std::sync::atomic::AtomicBool,
) -> Result<MongoRestoreStats>
where
    R: AsyncRead + Unpin + ?Sized,
{
    crate::common::check_cancelled(cancel)?;
    // The beginning of the archive says whether it carries an oplog.
    let mut head = Vec::with_capacity(64 * 1024);
    let mut buf = vec![0u8; 64 * 1024];
    let mut prelude = None;
    while head.len() < PEEK_LIMIT {
        let n = input
            .read(&mut buf)
            .await
            .map_err(|e| EngineError::from_io(&e, "version"))?;
        if n == 0 {
            break;
        }
        head.extend_from_slice(buf.get(..n).unwrap_or_default());
        if let Some(p) = archive::prelude(&head) {
            prelude = Some(p);
            break;
        }
    }
    let prelude = prelude.unwrap_or_default();
    let oplog = prelude.has_oplog;
    let tool = cli_tools::find(&MONGORESTORE).await?;
    let private = PrivateDir::new("arka-mongorestore").await?;
    let config = private
        .write_private("mongorestore.yaml", config_yaml(info).as_bytes())
        .await?;
    tracing::info!(target = %opts.target, mode = ?opts.mode, oplog, tool = %tool.version_text, "mongorestore started");
    let mut child = tokio::process::Command::new(&tool.path)
        .args(restore_args(info, opts, oplog, &config))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| EngineError::from_io(&e, &tool.path.display().to_string()))?;
    if opts.mode == MongoRestoreMode::CreateNew {
        created.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    let stderr = collect_stderr(child.stderr.take());
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| EngineError::Internal("mongorestore without stdin".to_owned()))?;
    let fed: Result<u64> = async {
        stdin
            .write_all(&head)
            .await
            .map_err(|e| EngineError::from_io(&e, "mongorestore"))?;
        let rest =
            copy_with_progress(input, &mut stdin, "mongorestore", 0, progress, cancel).await?;
        stdin
            .shutdown()
            .await
            .map_err(|e| EngineError::from_io(&e, "mongorestore"))?;
        Ok(head.len() as u64 + rest)
    }
    .await;
    drop(stdin);
    let bytes = match fed {
        Ok(n) => n,
        // The tool may stop reading on an error: its standard error explains it.
        Err(EngineError::Cancelled) => {
            let _ = child.kill().await;
            return Err(EngineError::Cancelled);
        }
        Err(e) => {
            let status = child.wait().await.ok();
            let stderr = stderr.await.unwrap_or_default();
            if status.is_some_and(|s| !s.success()) {
                return Err(tool_error("mongorestore", &stderr));
            }
            return Err(e);
        }
    };
    let status = tokio::select! {
        biased;
        () = cancel.cancelled() => {
            let _ = child.kill().await;
            return Err(EngineError::Cancelled);
        }
        status = child.wait() => status.map_err(|e| EngineError::from_io(&e, "mongorestore"))?,
    };
    let stderr = stderr.await.unwrap_or_default();
    drop(private);
    if !status.success() {
        tracing::warn!(%status, "mongorestore failed");
        return Err(tool_error("mongorestore", &stderr));
    }
    let (documents, failed) = restored_counts(&stderr);
    let mut warnings = Vec::new();
    if failed > 0 {
        warnings.push(format!("{failed} documentos no se pudieron restaurar"));
    }
    if prelude.databases.iter().any(|d| d.is_empty()) && !oplog {
        tracing::debug!("archive prelude with an empty database name");
    }
    Ok(MongoRestoreStats {
        documents,
        failed,
        bytes,
        oplog_replayed: oplog && opts.target == ALL_DATABASES,
        warnings,
    })
}

/// The prelude of a `mongodump` archive (inside the gzip stream).
pub mod archive {
    use std::io::Read;

    use super::bson::Doc;

    /// Archive magic number (little endian `0x8199e26d`).
    const MAGIC: [u8; 4] = [0x6d, 0xe2, 0x99, 0x81];

    /// What the prelude lists.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct Prelude {
        /// `db.collection` of every namespace.
        pub namespaces: Vec<String>,
        pub databases: Vec<String>,
        pub has_oplog: bool,
    }

    /// Parses the prelude from the first bytes of a gzipped archive. `None` while it is not
    /// complete (or not an archive).
    #[must_use]
    pub fn prelude(gz: &[u8]) -> Option<Prelude> {
        let mut plain = Vec::new();
        let mut decoder = flate2::read::GzDecoder::new(gz);
        let mut buf = [0u8; 16 * 1024];
        // A truncated stream ends with an error: keep what was decoded.
        loop {
            match decoder.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => plain.extend_from_slice(&buf[..n]),
            }
            if plain.len() > 8 * 1024 * 1024 {
                break;
            }
        }
        parse(&plain)
    }

    fn parse(plain: &[u8]) -> Option<Prelude> {
        if plain.get(..4)? != MAGIC {
            return None;
        }
        let mut pos = 4;
        let mut out = Prelude::default();
        let mut header_seen = false;
        loop {
            let len = i32::from_le_bytes(plain.get(pos..pos + 4)?.try_into().ok()?);
            if len == -1 {
                return Some(out);
            }
            let len = usize::try_from(len).ok()?;
            let doc = Doc::decode(plain.get(pos..pos + len)?).ok()?;
            pos += len;
            if !header_seen {
                header_seen = true;
                continue;
            }
            let db = doc.str("db").unwrap_or_default().to_owned();
            let collection = doc.str("collection").unwrap_or_default().to_owned();
            if collection == "oplog" && db.is_empty() {
                out.has_oplog = true;
                continue;
            }
            if !out.databases.contains(&db) {
                out.databases.push(db.clone());
            }
            out.namespaces.push(format!("{db}.{collection}"));
        }
    }

    #[cfg(test)]
    pub(crate) fn sample(namespaces: &[(&str, &str)], with_body: bool) -> Vec<u8> {
        use std::io::Write;

        use super::bson::Value;
        let mut plain = MAGIC.to_vec();
        plain.extend(
            Doc::new()
                .with("version", Value::String("0.1".into()))
                .with("server_version", Value::String("7.0.0".into()))
                .encode(),
        );
        for (db, coll) in namespaces {
            plain.extend(
                Doc::new()
                    .with("db", Value::String((*db).into()))
                    .with("collection", Value::String((*coll).into()))
                    .encode(),
            );
        }
        plain.extend((-1i32).to_le_bytes());
        if with_body {
            plain.extend([0u8; 64]);
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&plain).ok();
        gz.finish().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use secrecy::SecretString;

    use super::*;

    fn info() -> MongoConnInfo {
        let mut i = MongoConnInfo::new(
            "db.internal",
            27018,
            "backup",
            SecretString::from("hun\"ter2"),
        );
        i.tls = MongoTls::Insecure;
        i
    }

    fn joined(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn arguments_never_carry_the_password() {
        let config = Path::new("/tmp/x/mongodump.yaml");
        let args = joined(&dump_args(
            &info(),
            &MongoDumpOptions {
                database: "shop".into(),
                exclude_collections: vec!["logs".into()],
                oplog: false,
            },
            config,
        ));
        assert!(!args.iter().any(|a| a.contains("hun")), "{args:?}");
        for expected in [
            "--config=/tmp/x/mongodump.yaml",
            "--host=db.internal",
            "--port=27018",
            "--username=backup",
            "--authenticationDatabase=admin",
            "--ssl",
            "--tlsInsecure",
            "--db=shop",
            "--excludeCollection=logs",
            "--archive",
            "--gzip",
        ] {
            assert!(
                args.contains(&expected.to_owned()),
                "{expected} in {args:?}"
            );
        }
        assert!(!args.contains(&"--oplog".to_owned()));
        let restore = joined(&restore_args(
            &info(),
            &MongoRestoreOptions {
                target: "shop_restored".into(),
                mode: MongoRestoreMode::Replace,
                collections: Some(vec!["orders".into()]),
            },
            false,
            config,
        ));
        assert!(!restore.iter().any(|a| a.contains("hun")));
        assert!(restore.contains(&"--drop".to_owned()));
        assert!(restore.contains(&"--nsTo=shop_restored.$coll$".to_owned()));
        assert!(restore.contains(&"--nsInclude=*.orders".to_owned()));
        // The password only lives in the 0600 config file, quoted for YAML.
        assert_eq!(config_yaml(&info()), "password: \"hun\\\"ter2\"\n");
    }

    #[test]
    fn a_replica_set_dumps_the_whole_instance_with_the_oplog() {
        let args = joined(&dump_args(
            &info(),
            &MongoDumpOptions {
                database: ALL_DATABASES.into(),
                exclude_collections: vec!["ignored".into()],
                oplog: true,
            },
            Path::new("/c.yaml"),
        ));
        assert!(args.contains(&"--oplog".to_owned()));
        assert!(
            !args
                .iter()
                .any(|a| a.starts_with("--db") || a.starts_with("--exclude"))
        );
        let restore = joined(&restore_args(
            &info(),
            &MongoRestoreOptions {
                target: ALL_DATABASES.into(),
                mode: MongoRestoreMode::Replace,
                collections: None,
            },
            true,
            Path::new("/c.yaml"),
        ));
        assert!(restore.contains(&"--oplogReplay".to_owned()));
        assert!(!restore.iter().any(|a| a.starts_with("--nsTo")));
    }

    #[test]
    fn the_prelude_tells_the_namespaces_and_the_oplog() {
        let gz = archive::sample(
            &[("shop", "orders"), ("shop", "users"), ("", "oplog")],
            true,
        );
        let p = archive::prelude(&gz).unwrap();
        assert_eq!(p.namespaces, vec!["shop.orders", "shop.users"]);
        assert_eq!(p.databases, vec!["shop"]);
        assert!(p.has_oplog);
        // An incomplete prelude waits for more bytes.
        assert!(archive::prelude(&gz[..gz.len() / 3]).is_none());
        assert!(archive::prelude(b"not gzip").is_none());
    }

    #[test]
    fn restore_counts_come_from_the_last_line() {
        let stderr = "2026-11-28T03:15:00.000+0000\tpreparing collections\n\
2026-11-28T03:15:01.000+0000\t1500 document(s) restored successfully. 2 document(s) failed to restore.\n";
        assert_eq!(restored_counts(stderr), (1500, 2));
        assert_eq!(restored_counts("nothing"), (0, 0));
    }

    #[test]
    fn tool_errors_are_classified() {
        assert!(matches!(
            tool_error(
                "mongodump",
                "Failed: error connecting to db server: server returned error on SASL authentication step: Authentication failed."
            ),
            EngineError::Auth(_)
        ));
        assert!(
            tool_error(
                "mongodump",
                "Failed: server selection error: connection refused"
            )
            .is_transient()
        );
    }
}
