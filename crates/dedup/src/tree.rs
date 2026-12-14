//! The version tree (format §7): the version index of SDD §12.3 in **format 3**, as one
//! SQLite file compressed whole with zstd (one frame, level 9).
//!
//! Format 3 is format 2 plus `backup.format`, `files.chunks`, `files.inode`, `files.dev`,
//! `files.reused` and the table `dedup`. This module owns the whole schema so that a tree
//! can be read (and written) without the rest of Arka: `arka-restore` reads trees with it.

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::keys::ChunkId;
use crate::{DedupError, Result};

/// `PRAGMA user_version` of a tree.
pub const USER_VERSION: i64 = 3;
/// `PRAGMA application_id` of a tree (`ARKA`).
pub const APPLICATION_ID: i64 = 0x4152_4B41;
/// zstd level of the compressed tree.
pub const ZSTD_LEVEL: i32 = 9;
/// Largest decompressed tree a reader accepts.
pub const MAX_DECOMPRESSED: u64 = 16 * 1024 * 1024 * 1024;

/// Every table of a tree: the index of SDD §12.3 (format 2) plus the columns and the table
/// of format 3.
pub const SCHEMA: &str = r#"
CREATE TABLE backup (
    version_id TEXT NOT NULL, run_id TEXT NOT NULL, created_at INTEGER, finished_at INTEGER,
    kind TEXT NOT NULL, "trigger" TEXT, app_version TEXT, format_version INTEGER NOT NULL,
    compression TEXT, encryption TEXT, original_bytes INTEGER, stored_bytes INTEGER,
    sha256_of_content TEXT, warnings INTEGER NOT NULL DEFAULT 0,
    ignored_files INTEGER NOT NULL DEFAULT 0, ignored_bytes INTEGER NOT NULL DEFAULT 0,
    ignored_dirs INTEGER NOT NULL DEFAULT 0,
    format TEXT NOT NULL DEFAULT 'dedup'
);
CREATE TABLE host (name TEXT, os TEXT, os_version TEXT, model TEXT);
CREATE TABLE server (
    id TEXT, name TEXT, host TEXT, group_name TEXT, access_kind TEXT, server_version TEXT,
    latency_ms INTEGER
);
CREATE TABLE plan_snapshot (
    id TEXT, name TEXT, source_json TEXT, schedule_json TEXT, retention_json TEXT,
    options_json TEXT
);
CREATE TABLE phases (
    phase TEXT NOT NULL, attempt INTEGER, started_at INTEGER, finished_at INTEGER,
    bytes INTEGER, items INTEGER, outcome TEXT
);
CREATE TABLE files (
    path TEXT NOT NULL PRIMARY KEY, kind TEXT NOT NULL, size INTEGER NOT NULL,
    mode INTEGER, uid INTEGER, gid INTEGER, owner TEXT, group_name TEXT,
    mtime INTEGER, ctime INTEGER, btime INTEGER, atime INTEGER,
    symlink_target TEXT, sha256 TEXT, crc32 INTEGER, zip_entry TEXT, stored_size INTEGER,
    status TEXT NOT NULL, note TEXT,
    chunks BLOB, inode INTEGER, dev INTEGER, reused INTEGER NOT NULL DEFAULT 0,
    mtime_nsec INTEGER, ctime_nsec INTEGER
) WITHOUT ROWID;
CREATE TABLE db_tables (
    "schema" TEXT, name TEXT NOT NULL, kind TEXT NOT NULL, engine TEXT, collation TEXT,
    "rows" INTEGER, data_bytes INTEGER, index_bytes INTEGER, dump_bytes INTEGER,
    dump_sha256 TEXT, create_sql TEXT
);
CREATE TABLE db_objects (kind TEXT NOT NULL, name TEXT NOT NULL, definition_sha256 TEXT, definer TEXT);
CREATE TABLE warnings (at INTEGER, code TEXT NOT NULL, path TEXT, message TEXT NOT NULL);
CREATE TABLE log (at INTEGER, level TEXT NOT NULL, message TEXT NOT NULL);
CREATE TABLE ignore_files (path TEXT NOT NULL, sha256 TEXT, rules TEXT NOT NULL);
CREATE TABLE dedup (
    repo_id TEXT NOT NULL, key_id TEXT NOT NULL, parent_version TEXT, chunker TEXT NOT NULL,
    chunks_total INTEGER NOT NULL, chunks_new INTEGER NOT NULL, logical_bytes INTEGER NOT NULL,
    new_raw_bytes INTEGER NOT NULL, new_stored_bytes INTEGER NOT NULL,
    files_read INTEGER NOT NULL, files_reused INTEGER NOT NULL
);
"#;

/// The row of `backup`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeBackup {
    pub version_id: String,
    pub run_id: String,
    pub created_at: Option<i64>,
    pub finished_at: Option<i64>,
    /// `files` (deduplicated versions are file versions).
    pub kind: String,
    pub trigger: Option<String>,
    pub app_version: Option<String>,
    /// Format of the index: [`USER_VERSION`].
    pub format_version: i64,
    pub compression: Option<String>,
    pub encryption: Option<String>,
    pub original_bytes: Option<i64>,
    pub stored_bytes: Option<i64>,
    pub sha256_of_content: Option<String>,
    pub warnings: i64,
    pub ignored_files: i64,
    pub ignored_bytes: i64,
    pub ignored_dirs: i64,
}

/// A row of `files`. `chunks` is `None` for folders, links and files not stored; `Some`
/// (possibly empty, for an empty file) for stored files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeFile {
    pub path: String,
    pub kind: String,
    pub size: i64,
    pub mode: Option<i64>,
    pub uid: Option<i64>,
    pub gid: Option<i64>,
    pub owner: Option<String>,
    pub group_name: Option<String>,
    pub mtime: Option<i64>,
    pub ctime: Option<i64>,
    pub btime: Option<i64>,
    pub atime: Option<i64>,
    pub symlink_target: Option<String>,
    /// SHA-256 of the whole file, lowercase hex.
    pub sha256: Option<String>,
    pub status: String,
    pub note: Option<String>,
    pub chunks: Option<Vec<ChunkId>>,
    pub inode: Option<i64>,
    pub dev: Option<i64>,
    /// Taken from the previous tree without reading the file.
    pub reused: bool,
    /// Nanoseconds of `mtime` and `ctime` (local sources, ADR-013 §9). A tree written by an
    /// older Arka has no column: they are `None` and their seconds still compare.
    pub mtime_nsec: Option<i64>,
    pub ctime_nsec: Option<i64>,
}

/// The row of `dedup`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeDedup {
    /// Hyphenated UUID of the repository.
    pub repo_id: String,
    /// Hex of the key id.
    pub key_id: String,
    /// Version whose tree this one reused rows from.
    pub parent_version: Option<String>,
    /// `fastcdc2020-keyed/524288/1048576/8388608`.
    pub chunker: String,
    pub chunks_total: i64,
    pub chunks_new: i64,
    pub logical_bytes: i64,
    pub new_raw_bytes: i64,
    pub new_stored_bytes: i64,
    pub files_read: i64,
    pub files_reused: i64,
}

/// The `chunker` text of format 1.
pub fn chunker_text() -> String {
    format!(
        "{}/{}/{}/{}",
        crate::repo::CHUNKER_ALGORITHM,
        crate::chunker::MIN,
        crate::chunker::AVG,
        crate::chunker::MAX
    )
}

fn chunks_blob(chunks: &Option<Vec<ChunkId>>) -> Option<Vec<u8>> {
    chunks
        .as_ref()
        .map(|ids| ids.iter().flat_map(|id| id.0).collect())
}

/// Splits `files.chunks` into ids.
pub fn parse_chunks(blob: &[u8]) -> Result<Vec<ChunkId>> {
    if !blob.len().is_multiple_of(ChunkId::LEN) {
        return Err(DedupError::corrupt(
            "version tree",
            "files.chunks is not a whole number of ids",
        ));
    }
    Ok(blob
        .as_chunks::<{ ChunkId::LEN }>()
        .0
        .iter()
        .map(|b| ChunkId(*b))
        .collect())
}

/// What sealing a tree gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedTree {
    /// Bytes of the compressed tree.
    pub size: u64,
    /// SHA-256 of the compressed tree (its `.sha256` when stored unencrypted).
    pub sha256: [u8; 32],
}

/// Builds a tree in a SQLite file of the staging. Everything goes in one transaction.
pub struct TreeWriter {
    conn: Connection,
    path: PathBuf,
}

impl TreeWriter {
    /// Creates the database at `path` (which must not exist).
    pub fn create(path: &Path) -> Result<Self> {
        if path.exists() {
            return Err(DedupError::Invalid(format!(
                "{} already exists",
                path.display()
            )));
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(&format!(
            "PRAGMA journal_mode = OFF; PRAGMA synchronous = OFF; \
             PRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = {USER_VERSION};"
        ))?;
        conn.execute_batch(SCHEMA)?;
        conn.execute_batch("BEGIN")?;
        Ok(Self {
            conn,
            path: path.to_path_buf(),
        })
    }

    /// The connection, for the tables without a typed row here (`host`, `server`,
    /// `plan_snapshot`, `phases`, `warnings`, `log`, `ignore_files`…).
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Writes the `backup` row (once).
    pub fn set_backup(&self, b: &TreeBackup) -> Result<()> {
        self.conn.execute(
            r#"INSERT INTO backup (version_id, run_id, created_at, finished_at, kind, "trigger",
                app_version, format_version, compression, encryption, original_bytes, stored_bytes,
                sha256_of_content, warnings, ignored_files, ignored_bytes, ignored_dirs, format)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, 'dedup')"#,
            params![
                b.version_id,
                b.run_id,
                b.created_at,
                b.finished_at,
                b.kind,
                b.trigger,
                b.app_version,
                b.format_version,
                b.compression,
                b.encryption,
                b.original_bytes,
                b.stored_bytes,
                b.sha256_of_content,
                b.warnings,
                b.ignored_files,
                b.ignored_bytes,
                b.ignored_dirs
            ],
        )?;
        Ok(())
    }

    /// Adds a row to `files`. `zip_entry`, `crc32` and `stored_size` stay `NULL`.
    pub fn add_file(&self, f: &TreeFile) -> Result<()> {
        let mut stmt = self.conn.prepare_cached(
            "INSERT INTO files (path, kind, size, mode, uid, gid, owner, group_name, mtime, ctime,
                btime, atime, symlink_target, sha256, status, note, chunks, inode, dev, reused,
                mtime_nsec, ctime_nsec)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                ?18, ?19, ?20, ?21, ?22)",
        )?;
        stmt.execute(params![
            f.path,
            f.kind,
            f.size,
            f.mode,
            f.uid,
            f.gid,
            f.owner,
            f.group_name,
            f.mtime,
            f.ctime,
            f.btime,
            f.atime,
            f.symlink_target,
            f.sha256,
            f.status,
            f.note,
            chunks_blob(&f.chunks),
            f.inode,
            f.dev,
            i64::from(f.reused),
            f.mtime_nsec,
            f.ctime_nsec
        ])?;
        Ok(())
    }

    /// Writes the `dedup` row (once).
    pub fn set_dedup(&self, d: &TreeDedup) -> Result<()> {
        self.conn.execute(
            "INSERT INTO dedup (repo_id, key_id, parent_version, chunker, chunks_total, chunks_new,
                logical_bytes, new_raw_bytes, new_stored_bytes, files_read, files_reused)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                d.repo_id,
                d.key_id,
                d.parent_version,
                d.chunker,
                d.chunks_total,
                d.chunks_new,
                d.logical_bytes,
                d.new_raw_bytes,
                d.new_stored_bytes,
                d.files_read,
                d.files_reused
            ],
        )?;
        Ok(())
    }

    /// Commits, compacts and compresses the tree to `out` (one zstd frame, level 9) and
    /// removes the SQLite file. `out` is a file of the staging: the caller uploads it with
    /// the atomic write of the destination.
    pub fn seal(self, out: &Path) -> Result<SealedTree> {
        self.conn.execute_batch("COMMIT; VACUUM;")?;
        let Self { conn, path } = self;
        conn.close().map_err(|(_, e)| DedupError::Sqlite(e))?;
        let sealed = compress_file(&path, out)?;
        fs::remove_file(&path)?;
        Ok(sealed)
    }
}

/// Compresses a finished (closed) tree database at `database` to `out`, exactly as
/// [`TreeWriter::seal`] does: for trees written with another SQLite library (the app fills
/// the index tables with its own writer). The caller checks `application_id` and
/// `user_version` before.
pub fn seal_file(database: &Path, out: &Path) -> Result<SealedTree> {
    compress_file(database, out)
}

fn compress_file(input: &Path, out: &Path) -> Result<SealedTree> {
    let len = fs::metadata(input)?.len();
    let mut src = BufReader::new(File::open(input)?);
    let file = File::create(out)?;
    let mut hashing = HashingWriter {
        inner: BufWriter::new(file),
        sha: Sha256::new(),
        len: 0,
    };
    {
        let mut enc = zstd::stream::Encoder::new(&mut hashing, ZSTD_LEVEL)?;
        enc.include_checksum(true)?;
        enc.include_contentsize(true)?;
        enc.set_pledged_src_size(Some(len))?;
        io::copy(&mut src, &mut enc)?;
        enc.finish()?;
    }
    hashing.inner.flush()?;
    hashing.inner.get_ref().sync_all()?;
    let mut sha256 = [0u8; 32];
    sha256.copy_from_slice(&hashing.sha.finalize());
    Ok(SealedTree {
        size: hashing.len,
        sha256,
    })
}

struct HashingWriter<W: Write> {
    inner: W,
    sha: Sha256,
    len: u64,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.sha.update(&buf[..n]);
        self.len += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Removes a scratch file when dropped.
struct ScratchFile(PathBuf);

impl Drop for ScratchFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn decompress(compressed: impl Read, out: &Path) -> Result<()> {
    let mut dec = zstd::stream::Decoder::new(compressed)?;
    let mut file = BufWriter::new(File::create(out)?);
    match io::copy(&mut (&mut dec).take(MAX_DECOMPRESSED + 1), &mut file) {
        Ok(n) if n > MAX_DECOMPRESSED => Err(DedupError::corrupt("version tree", "too large")),
        Ok(_) => {
            file.flush()?;
            Ok(())
        }
        Err(e) => Err(DedupError::corrupt("version tree", format!("zstd: {e}"))),
    }
}

/// Opens a decompressed tree read-only, checking that it is a tree of format 3.
fn open_checked(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let app: i64 = conn
        .query_row("PRAGMA application_id", [], |r| r.get(0))
        .map_err(|e| DedupError::corrupt("version tree", e.to_string()))?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if app != APPLICATION_ID {
        return Err(DedupError::corrupt("version tree", "not an Arka tree"));
    }
    if version != USER_VERSION {
        return Err(DedupError::unsupported(
            "version tree",
            format!("index format {version}"),
        ));
    }
    Ok(conn)
}

/// Decompresses a tree (the plaintext `.tree.zst`) to `out`, which the caller keeps (a
/// SQLite file any reader of the version index opens), after checking that it is a tree of
/// format 3. A failure removes `out`.
pub fn extract(compressed: impl Read, out: &Path) -> Result<()> {
    let checked = decompress(compressed, out).and_then(|()| open_checked(out).map(drop));
    if checked.is_err() {
        let _ = fs::remove_file(out);
    }
    checked
}

/// A tree opened for reading: decompressed to a scratch file (removed on drop) and opened
/// read-only.
pub struct TreeReader {
    // Fields drop in order: the connection closes before the scratch file is removed.
    conn: Connection,
    _scratch: ScratchFile,
    /// The tree has the nanosecond columns (written by this Arka).
    nanos: bool,
}

impl TreeReader {
    /// Decompresses `compressed` (the plaintext `.tree.zst`) to `scratch` and opens it,
    /// checking that it is a tree of format 3.
    pub fn open(compressed: impl Read, scratch: &Path) -> Result<Self> {
        let guard = ScratchFile(scratch.to_path_buf());
        decompress(compressed, scratch)?;
        let conn = open_checked(scratch)?;
        let nanos: bool = conn.query_row(
            "SELECT COUNT(*) > 0 FROM pragma_table_info('files') WHERE name = 'mtime_nsec'",
            [],
            |r| r.get(0),
        )?;
        Ok(Self {
            conn,
            _scratch: guard,
            nanos,
        })
    }

    /// The connection (read-only).
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// The `backup` row.
    pub fn backup(&self) -> Result<Option<TreeBackup>> {
        Ok(self
            .connection()
            .query_row(
                r#"SELECT version_id, run_id, created_at, finished_at, kind, "trigger", app_version,
                    format_version, compression, encryption, original_bytes, stored_bytes,
                    sha256_of_content, warnings, ignored_files, ignored_bytes, ignored_dirs
                   FROM backup LIMIT 1"#,
                [],
                |r| {
                    Ok(TreeBackup {
                        version_id: r.get(0)?,
                        run_id: r.get(1)?,
                        created_at: r.get(2)?,
                        finished_at: r.get(3)?,
                        kind: r.get(4)?,
                        trigger: r.get(5)?,
                        app_version: r.get(6)?,
                        format_version: r.get(7)?,
                        compression: r.get(8)?,
                        encryption: r.get(9)?,
                        original_bytes: r.get(10)?,
                        stored_bytes: r.get(11)?,
                        sha256_of_content: r.get(12)?,
                        warnings: r.get(13)?,
                        ignored_files: r.get(14)?,
                        ignored_bytes: r.get(15)?,
                        ignored_dirs: r.get(16)?,
                    })
                },
            )
            .optional()?)
    }

    /// The `dedup` row.
    pub fn dedup(&self) -> Result<Option<TreeDedup>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT repo_id, key_id, parent_version, chunker, chunks_total, chunks_new,
                    logical_bytes, new_raw_bytes, new_stored_bytes, files_read, files_reused
                 FROM dedup LIMIT 1",
                [],
                |r| {
                    Ok(TreeDedup {
                        repo_id: r.get(0)?,
                        key_id: r.get(1)?,
                        parent_version: r.get(2)?,
                        chunker: r.get(3)?,
                        chunks_total: r.get(4)?,
                        chunks_new: r.get(5)?,
                        logical_bytes: r.get(6)?,
                        new_raw_bytes: r.get(7)?,
                        new_stored_bytes: r.get(8)?,
                        files_read: r.get(9)?,
                        files_reused: r.get(10)?,
                    })
                },
            )
            .optional()?)
    }

    const FILE_COLUMNS: &'static str = "path, kind, size, mode, uid, gid, owner, group_name, \
        mtime, ctime, btime, atime, symlink_target, sha256, status, note, chunks, inode, dev, reused";

    /// The columns of a tree with the nanosecond ones (this Arka); an older tree has none.
    const FILE_COLUMNS_NANOS: &'static str = "path, kind, size, mode, uid, gid, owner, group_name, \
        mtime, ctime, btime, atime, symlink_target, sha256, status, note, chunks, inode, dev, reused, \
        mtime_nsec, ctime_nsec";

    fn columns(&self) -> &'static str {
        if self.nanos {
            Self::FILE_COLUMNS_NANOS
        } else {
            Self::FILE_COLUMNS
        }
    }

    fn file_row(
        r: &rusqlite::Row<'_>,
        nanos: bool,
    ) -> rusqlite::Result<(TreeFile, Option<Vec<u8>>)> {
        Ok((
            TreeFile {
                path: r.get(0)?,
                kind: r.get(1)?,
                size: r.get(2)?,
                mode: r.get(3)?,
                uid: r.get(4)?,
                gid: r.get(5)?,
                owner: r.get(6)?,
                group_name: r.get(7)?,
                mtime: r.get(8)?,
                ctime: r.get(9)?,
                btime: r.get(10)?,
                atime: r.get(11)?,
                symlink_target: r.get(12)?,
                sha256: r.get(13)?,
                status: r.get(14)?,
                note: r.get(15)?,
                chunks: None,
                inode: r.get(17)?,
                dev: r.get(18)?,
                reused: r.get::<_, i64>(19)? != 0,
                mtime_nsec: if nanos {
                    r.get::<_, Option<i64>>(20)?
                } else {
                    None
                },
                ctime_nsec: if nanos {
                    r.get::<_, Option<i64>>(21)?
                } else {
                    None
                },
            },
            r.get(16)?,
        ))
    }

    fn finish_row((mut file, blob): (TreeFile, Option<Vec<u8>>)) -> Result<TreeFile> {
        file.chunks = blob.as_deref().map(parse_chunks).transpose()?;
        Ok(file)
    }

    /// One file by its path.
    pub fn file(&self, path: &str) -> Result<Option<TreeFile>> {
        let row = self
            .connection()
            .query_row(
                &format!("SELECT {} FROM files WHERE path = ?1", self.columns()),
                [path],
                |r| Self::file_row(r, self.nanos),
            )
            .optional()?;
        row.map(Self::finish_row).transpose()
    }

    /// Every file, by path.
    pub fn for_each_file(&self, mut f: impl FnMut(TreeFile) -> Result<()>) -> Result<()> {
        let mut stmt = self.connection().prepare(&format!(
            "SELECT {} FROM files ORDER BY path",
            self.columns()
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            f(Self::finish_row(Self::file_row(row, self.nanos)?)?)?;
        }
        Ok(())
    }

    /// Every chunk id the tree names (with repetitions), for reference counts and
    /// compaction.
    pub fn for_each_chunk(&self, mut f: impl FnMut(ChunkId)) -> Result<()> {
        let mut stmt = self
            .connection()
            .prepare("SELECT chunks FROM files WHERE chunks IS NOT NULL")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let blob: Vec<u8> = row.get(0)?;
            for id in parse_chunks(&blob)? {
                f(id);
            }
        }
        Ok(())
    }
}
