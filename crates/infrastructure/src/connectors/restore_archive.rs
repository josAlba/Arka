//! `ArchiveReader` over `arka_engines::archive::ZipReader` (SDD §11.5): the entries of a
//! version, checked against *zip slip*, streamed one at a time, and its `manifest.json`.

use std::path::Path;

use arka_application::ports::{
    ArchiveEntries, ArchiveEntryInfo, ArchiveEntryKind, ArchiveError, ArchiveReader, ManifestTable,
    VersionManifest,
};
use arka_engines::EngineError;
use arka_engines::archive::{ZipEntryKind, ZipReader};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::io::{AsyncRead, AsyncReadExt};
use serde_json::Value;

use super::compat::TokioRead;

/// Largest `manifest.json` read.
const MAX_MANIFEST: u64 = 16 * 1024 * 1024;

/// The [`ArchiveReader`] of the app.
#[derive(Debug, Clone, Copy, Default)]
pub struct ZipArchiveReader;

impl ZipArchiveReader {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

fn archive_error(e: EngineError) -> ArchiveError {
    match e {
        EngineError::Cancelled => ArchiveError::Cancelled,
        EngineError::CorruptArchive(m) | EngineError::InvalidInput(m) => ArchiveError::Corrupt(m),
        EngineError::DiskFull(m) => ArchiveError::DiskFull(m),
        other => ArchiveError::Io(other.to_string()),
    }
}

struct OpenedZip {
    reader: ZipReader,
    infos: Vec<ArchiveEntryInfo>,
}

/// Parses the parts of `manifest.json` a restore needs (unknown fields are ignored).
pub(crate) fn parse_manifest(raw: &[u8]) -> Option<VersionManifest> {
    let json: Value = serde_json::from_slice(raw).ok()?;
    let source = json.get("source").cloned().unwrap_or(Value::Null);
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let num = |v: &Value, k: &str| v.get(k).and_then(Value::as_u64);
    Some(VersionManifest {
        kind: text(&json, "kind").unwrap_or_default(),
        database: text(&source, "database"),
        tables: source
            .get("table_list")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|t| {
                        Some(ManifestTable {
                            name: text(t, "name")?,
                            rows: num(t, "rows"),
                            bytes: num(t, "bytes"),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        total_tables: num(&source, "tables"),
        total_rows: num(&source, "rows"),
        excluded_data: source
            .get("excluded_data")
            .and_then(Value::as_array)
            .map(|l| {
                l.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        files: num(&source, "files"),
    })
}

#[async_trait]
impl ArchiveEntries for OpenedZip {
    fn entries(&self) -> &[ArchiveEntryInfo] {
        &self.infos
    }

    async fn read(&self, index: usize) -> Result<Box<dyn AsyncRead + Unpin + Send>, ArchiveError> {
        let reader = self.reader.open_entry(index).map_err(archive_error)?;
        Ok(Box::new(TokioRead(reader)))
    }

    async fn manifest(&self) -> Result<Option<VersionManifest>, ArchiveError> {
        let Some(index) = self.infos.iter().position(|e| e.path == "manifest.json") else {
            return Ok(None);
        };
        let mut raw = Vec::new();
        self.read(index)
            .await?
            .take(MAX_MANIFEST)
            .read_to_end(&mut raw)
            .await
            .map_err(|e| ArchiveError::Corrupt(format!("manifest.json: {e}")))?;
        Ok(parse_manifest(&raw))
    }
}

#[async_trait]
impl ArchiveReader for ZipArchiveReader {
    async fn open(&self, version: &Path) -> Result<Box<dyn ArchiveEntries>, ArchiveError> {
        let reader = ZipReader::open(version).await.map_err(archive_error)?;
        let infos = reader
            .entries()
            .iter()
            .map(|e| ArchiveEntryInfo {
                path: e.path.clone(),
                kind: match &e.kind {
                    ZipEntryKind::File => ArchiveEntryKind::File,
                    ZipEntryKind::Dir => ArchiveEntryKind::Dir,
                    ZipEntryKind::Symlink { target } => ArchiveEntryKind::Symlink {
                        target: target.clone(),
                    },
                },
                size: e.size,
                modified: e.mtime.and_then(|t| DateTime::<Utc>::from_timestamp(t, 0)),
                unix_mode: e.unix_mode,
            })
            .collect();
        Ok(Box::new(OpenedZip { reader, infos }))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use arka_engines::archive::{ArchiveOptions, EntryMeta, ZipBuilder};
    use zip::write::SimpleFileOptions;

    use super::*;

    #[test]
    fn manifests_are_parsed() {
        let m = parse_manifest(
            br#"{"kind":"database","source":{"engine":"mysql","database":"shop","tables":2,"rows":7,
                "excluded_data":["logs"],"table_list":[{"name":"orders","rows":7,"bytes":100},{"name":"logs","rows":0}]}}"#,
        )
        .unwrap();
        assert_eq!(m.kind, "database");
        assert_eq!(m.database.as_deref(), Some("shop"));
        assert_eq!(m.tables.len(), 2);
        assert_eq!(m.tables[0].rows, Some(7));
        assert_eq!(m.total_rows, Some(7));
        assert_eq!(m.excluded_data, vec!["logs".to_owned()]);
        let f = parse_manifest(br#"{"kind":"files","source":{"files":3}}"#).unwrap();
        assert_eq!(f.files, Some(3));
        assert!(parse_manifest(b"not json").is_none());
    }

    #[tokio::test]
    async fn reads_entries_and_the_manifest_and_refuses_zip_slip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.zip");
        let mut b = ZipBuilder::create(&path, ArchiveOptions::default()).unwrap();
        b.add_bytes("manifest.json", br#"{"kind":"files","source":{"files":1}}"#)
            .unwrap();
        b.add_reader(
            "files/a.txt",
            &mut &b"abc"[..],
            EntryMeta {
                mtime: Some(1_700_000_000),
                unix_mode: Some(0o640),
                size_hint: Some(3),
            },
        )
        .unwrap();
        b.finish().unwrap();
        let opened = ZipArchiveReader::new().open(&path).await.unwrap();
        assert_eq!(opened.entries().len(), 2);
        let file = &opened.entries()[1];
        assert_eq!(file.path, "files/a.txt");
        assert_eq!(file.unix_mode, Some(0o640));
        assert_eq!(file.modified.unwrap().timestamp(), 1_700_000_000);
        let mut data = String::new();
        opened
            .read(1)
            .await
            .unwrap()
            .read_to_string(&mut data)
            .await
            .unwrap();
        assert_eq!(data, "abc");
        assert_eq!(opened.manifest().await.unwrap().unwrap().files, Some(1));

        let evil = dir.path().join("evil.zip");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&evil).unwrap());
        w.start_file("files/../../x", SimpleFileOptions::default())
            .unwrap();
        w.write_all(b"x").unwrap();
        w.finish().unwrap();
        let err = ZipArchiveReader::new().open(&evil).await.err().unwrap();
        assert!(matches!(err, ArchiveError::Corrupt(m) if m.contains("unsafe entry")));
    }
}
