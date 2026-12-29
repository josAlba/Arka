//! "Exportar como zip" (SDD §16.4): a deduplicated version written as a plain zip in a
//! folder of this computer, with the same layout as a zip version of Arka (SDD §12.2):
//! `files/…`, `manifest.json` and `.arka/index.sqlite` (the tree turned back into an
//! index of format 2), and its `.sha256` next to it. Every file is read chunk by chunk and
//! checked against its SHA-256 (the reader of the restore); the zip is written to a hidden
//! temporary, verified (every CRC) and only then renamed.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use arka_application::ports::{
    ArchiveEntries, ArchiveEntryKind, ArchiveError, ArchiveOptions, Archiver, EntryMeta,
    StoreError, TransferContext,
};
use arka_application::storage::dedup::ExportedZip;
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::Sha256;
use arka_domain::storage::Destination;
use arka_domain::tasks::{CompressionLevel, CompressionMethod};

use super::reader::DedupEntries;
use super::repo::{Temp, key};
use super::service::{DedupService, TreeInfo};
use crate::compression::ZipArchiver;

fn store(e: StoreError) -> ArchiveError {
    match e {
        StoreError::DiskFull(m) => ArchiveError::DiskFull(m),
        StoreError::Locked(id) => ArchiveError::Locked(id),
        other => ArchiveError::Io(other.to_string()),
    }
}

fn io(e: impl std::fmt::Display) -> ArchiveError {
    ArchiveError::Io(e.to_string())
}

/// A JSON string literal.
fn string(out: &mut String, value: &str) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A field of the source of the plan (`source_json` of the tree), if it is a string.
fn source_field(source_json: &str, field: &str) -> String {
    serde_json::from_str::<serde_json::Value>(source_json)
        .ok()
        .and_then(|v| {
            v.get(field)
                .and_then(|f| f.as_str().map(str::to_owned))
                .or_else(|| {
                    // `{"files": {...}}` style (tagged enums).
                    v.as_object()
                        .and_then(|o| o.values().find_map(|inner| inner.get(field)))
                        .and_then(|f| f.as_str().map(str::to_owned))
                })
        })
        .unwrap_or_default()
}

/// The `manifest.json` of the exported zip (the format of SDD §12.2).
fn manifest(info: &TreeInfo, entries: &[(String, u64)]) -> Vec<u8> {
    let m = &info.meta;
    let mut o = String::with_capacity(512 + entries.len() * 64);
    o.push_str("{\n  \"format\": \"arka-backup\",\n  \"format_version\": 1,\n  \"app_version\": ");
    string(&mut o, env!("CARGO_PKG_VERSION"));
    o.push_str(",\n  \"run_id\": ");
    string(&mut o, &m.backup.run_id);
    o.push_str(",\n  \"plan\": { \"id\": ");
    string(&mut o, &m.plan.id);
    o.push_str(", \"name\": ");
    string(&mut o, &m.plan.name);
    o.push_str(" },\n  \"server\": { \"id\": ");
    string(&mut o, &m.server.id);
    o.push_str(", \"name\": ");
    string(&mut o, &m.server.name);
    o.push_str(", \"host\": ");
    string(&mut o, &m.server.host);
    o.push_str(" },\n  \"kind\": \"files\",\n  \"created_at\": ");
    string(
        &mut o,
        &m.backup
            .created_at
            .map(arka_time::format_secs)
            .unwrap_or_default(),
    );
    o.push_str(",\n  \"source\": { \"access\": ");
    let access = source_field(&m.plan.source_json, "access");
    string(
        &mut o,
        if access.is_empty() {
            &m.server.access_kind
        } else {
            &access
        },
    );
    o.push_str(", \"root\": ");
    string(&mut o, &source_field(&m.plan.source_json, "root"));
    let files = entries.len();
    let _ = write!(
        o,
        ", \"files\": {files}, \"directories\": {}, \"warnings\": {} }},",
        info.directories, m.backup.warnings
    );
    o.push_str("\n  \"compression\": { \"method\": \"deflate\", \"level\": 6 },");
    o.push_str("\n  \"encryption\": null,\n  \"exported_from\": \"dedup\",");
    let original: u64 = entries.iter().map(|(_, s)| *s).sum();
    let _ = write!(o, "\n  \"original_size\": {original},\n  \"entries\": [");
    for (i, (path, size)) in entries.iter().enumerate() {
        o.push_str(if i == 0 { "\n    " } else { ",\n    " });
        o.push_str("{ \"path\": ");
        string(&mut o, path);
        let _ = write!(o, ", \"size\": {size} }}");
    }
    o.push_str(if entries.is_empty() {
        "]\n}\n"
    } else {
        "\n  ]\n}\n"
    });
    o.into_bytes()
}

/// Turns the tree (an index of format 3) into the index of a zip version (format 2): the
/// files point to their zip entries and the columns and the table of the deduplication go.
fn tree_to_index(tree_db: &Path) -> Result<(), String> {
    let conn = rusqlite::Connection::open(tree_db).map_err(|e| e.to_string())?;
    conn.execute_batch(
        "UPDATE files SET zip_entry = 'files/' || path WHERE chunks IS NOT NULL;
         UPDATE backup SET compression = 'deflate:6', stored_bytes = NULL, format_version = 2,
                encryption = NULL;
         DROP TABLE IF EXISTS dedup;
         ALTER TABLE backup DROP COLUMN format;",
    )
    .map_err(|e| e.to_string())?;
    // A tree of an older Arka has no nanoseconds.
    for column in [
        "chunks",
        "inode",
        "dev",
        "reused",
        "mtime_nsec",
        "ctime_nsec",
    ] {
        let there: bool = conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM pragma_table_info('files') WHERE name = ?1)",
                [column],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if there {
            conn.execute_batch(&format!("ALTER TABLE files DROP COLUMN {column};"))
                .map_err(|e| e.to_string())?;
        }
    }
    conn.execute_batch("PRAGMA user_version = 2; VACUUM;")
        .map_err(|e| e.to_string())
}

/// A free file name in `folder`: `name`, else `stem (2).zip`, `stem (3).zip`…
async fn free_name(folder: &Path, name: &str) -> PathBuf {
    let stem = name.strip_suffix(".zip").unwrap_or(name);
    let mut candidate = folder.join(name);
    let mut n = 2;
    while tokio::fs::try_exists(&candidate).await.unwrap_or(true) && n < 10_000 {
        candidate = folder.join(format!("{stem} ({n}).zip"));
        n += 1;
    }
    candidate
}

impl DedupService {
    /// See [`arka_application::storage::dedup::DedupRepositories::export_zip`].
    pub(super) async fn export_zip_impl(
        &self,
        destination: &Destination,
        tree: &RepositoryPath,
        sha256: &Sha256,
        folder: &Path,
        name: &str,
        ctx: &TransferContext,
    ) -> Result<ExportedZip, ArchiveError> {
        if !tokio::fs::metadata(folder).await.is_ok_and(|m| m.is_dir()) {
            return Err(ArchiveError::Io(format!(
                "{} no es una carpeta de este equipo",
                folder.display()
            )));
        }
        // No compaction rewrites the packs of the version until the zip is written.
        let reading = self.read_lease(destination.id()).await;
        let repo = match self.open(destination, false).await {
            Ok(Some(repo)) => repo,
            Ok(None) => {
                return Err(ArchiveError::Corrupt(format!(
                    "{} no tiene repositorio de copias incrementales",
                    destination.name()
                )));
            }
            Err(e) => {
                return Err(match e {
                    arka_application::storage::dedup::DedupOpenError::Store(e) => store(e),
                    other => io(other),
                });
            }
        };
        let scratch = self.scratch_dir(destination.id()).join("export");
        let stored = Self::stored_tree(&repo, tree);
        // The tree, for the manifest and the index.
        let loaded = Self::load_tree(
            &repo,
            &key(stored.as_str()).map_err(store)?,
            &scratch,
            &ctx.cancel,
        )
        .await
        .map_err(store)?;
        if loaded.plain_sha256 != sha256.as_str() {
            return Err(ArchiveError::Corrupt(
                "su SHA-256 no coincide con el registro: el árbol está dañado".into(),
            ));
        }
        let info = Self::describe(&loaded.plain, &scratch)
            .await
            .map_err(ArchiveError::Corrupt)?;
        let index = scratch.join(format!("{}.index.sqlite", uuid::Uuid::now_v7()));
        let _index_guard = Temp(index.clone());
        let (plain, out) = (loaded.plain.clone(), index.clone());
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            let file = std::fs::File::open(&plain).map_err(|e| e.to_string())?;
            arka_dedup::tree::extract(std::io::BufReader::new(file), &out)
                .map_err(|e| e.to_string())?;
            tree_to_index(&out)
        })
        .await
        .map_err(io)?
        .map_err(io)?;
        drop(loaded);
        let keys = self.epoch_keys(&repo).await;
        let entries = DedupEntries::open(
            repo,
            &stored,
            sha256,
            keys,
            &scratch,
            reading,
            ctx.cancel.clone(),
        )
        .await?;

        let target = free_name(folder, name).await;
        let file_name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.to_owned());
        let partial = folder.join(format!(".{file_name}.partial"));
        let _partial_guard = Temp(partial.clone());
        let archiver = ZipArchiver::new();
        let options = ArchiveOptions {
            method: CompressionMethod::Deflate,
            level: CompressionLevel::DEFAULT,
        };
        let mut writer = archiver.begin(&partial, &options).await?;
        let mut written: Vec<(String, u64)> = Vec::new();
        // The entries are read from the tree in place (no clone of the whole list): the
        // tree itself is the cursor of the version.
        for (i, entry) in entries.entries().iter().enumerate() {
            if !matches!(entry.kind, ArchiveEntryKind::File) {
                continue;
            }
            if ctx.is_cancelled() {
                return Err(ArchiveError::Cancelled);
            }
            let reader = entries.read(i).await?;
            let meta = EntryMeta {
                size: Some(entry.size),
                modified: entry.modified,
                unix_mode: entry.unix_mode,
            };
            let stats = writer.add_entry(&entry.path, meta, reader, ctx).await?;
            written.push((entry.path.clone(), stats.bytes));
        }
        writer
            .add_bytes("manifest.json", manifest(&info, &written))
            .await?;
        // The index is streamed from its file into the zip: it can be hundreds of MB and
        // never needs to be in memory whole (issue #57).
        let index_size = tokio::fs::metadata(&index).await.map_err(io)?.len();
        let index_file = tokio::fs::File::open(&index).await.map_err(io)?;
        writer
            .add_entry(
                ".arka/index.sqlite",
                EntryMeta {
                    size: Some(index_size),
                    modified: None,
                    unix_mode: None,
                },
                Box::new(crate::connectors::compat::TokioRead(index_file)),
                ctx,
            )
            .await?;
        writer.finish().await?;
        let verified = archiver.verify(&partial, ctx).await?;
        let sidecar = folder.join(format!("{file_name}.sha256"));
        tokio::fs::write(
            &sidecar,
            format!("{}  {file_name}\n", verified.sha256.as_str()),
        )
        .await
        .map_err(io)?;
        if let Err(e) = tokio::fs::rename(&partial, &target).await {
            let _ = tokio::fs::remove_file(&sidecar).await;
            return Err(io(e));
        }
        tracing::info!(file = %target.display(), files = written.len(), "deduplicated version exported as zip");
        Ok(ExportedZip {
            path: target,
            size: verified.size,
            sha256: verified.sha256,
            files: written.len() as u64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::source_field;

    #[test]
    fn source_fields_are_read_from_flat_and_tagged_json() {
        assert_eq!(
            source_field(r#"{"kind":"files","root":"/var/www"}"#, "root"),
            "/var/www"
        );
        assert_eq!(
            source_field(r#"{"files":{"root":"/srv","access":"sftp"}}"#, "access"),
            "sftp"
        );
        assert_eq!(source_field("not json", "root"), "");
    }

    #[test]
    fn a_tree_without_nanoseconds_becomes_an_index_too() {
        let dir = tempfile::tempdir().unwrap();
        for nanos in ["", ", mtime_nsec INTEGER, ctime_nsec INTEGER"] {
            let path = dir.path().join(format!("{}.sqlite", nanos.len()));
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(&format!(
                "CREATE TABLE files (path TEXT PRIMARY KEY, zip_entry TEXT, chunks BLOB,
                                     inode INTEGER, dev INTEGER, reused INTEGER{nanos});
                 CREATE TABLE backup (compression TEXT, stored_bytes INTEGER,
                                      format_version INTEGER, encryption TEXT, format TEXT);
                 CREATE TABLE dedup (x);
                 INSERT INTO files (path, chunks) VALUES ('a.txt', x'00');"
            ))
            .unwrap();
            drop(conn);
            super::tree_to_index(&path).unwrap();
            let conn = rusqlite::Connection::open(&path).unwrap();
            let (entry, columns): (String, i64) = conn
                .query_row(
                    "SELECT zip_entry, (SELECT count(*) FROM pragma_table_info('files')) FROM files",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!((entry.as_str(), columns), ("files/a.txt", 2));
        }
    }
}
