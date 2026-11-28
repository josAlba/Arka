//! Schema of `index.sqlite` (SDD §12.3), version 2 (`PRAGMA user_version`). Version 2 adds
//! `backup.ignored_*` and `ignore_files` (SDD §6.3.2); an index of version 1 has neither.

/// Every table of the index. `files` is keyed by path (range scans of a folder, joins of
/// the comparison); dates are Unix seconds and fingerprints lowercase hex.
pub const SCHEMA: &str = r#"
CREATE TABLE backup (
    version_id TEXT NOT NULL, run_id TEXT NOT NULL, created_at INTEGER, finished_at INTEGER,
    kind TEXT NOT NULL, "trigger" TEXT, app_version TEXT, format_version INTEGER NOT NULL,
    compression TEXT, encryption TEXT, original_bytes INTEGER, stored_bytes INTEGER,
    sha256_of_content TEXT, warnings INTEGER NOT NULL DEFAULT 0,
    ignored_files INTEGER NOT NULL DEFAULT 0, ignored_bytes INTEGER NOT NULL DEFAULT 0,
    ignored_dirs INTEGER NOT NULL DEFAULT 0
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
    status TEXT NOT NULL, note TEXT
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
"#;
