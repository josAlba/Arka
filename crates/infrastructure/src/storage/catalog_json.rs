//! `.arka/catalog.json` (SDD §16.2): the versions a destination keeps, with what
//! `RebuildCatalog` needs of an encrypted copy (its manifest and index are inside the
//! encryption). Ids, sizes and hashes only: no names, no secrets.

use std::collections::HashMap;

use arka_application::ports::StoreError;
use arka_application::storage::ports::{CatalogSnapshotCodec, SnapshotEntry};
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{ByteSize, Sha256};
use arka_domain::storage::KeyId;
use arka_domain::tasks::SourceKind;
use serde::{Deserialize, Serialize};

const FORMAT: &str = "arka-catalog";
const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct CatalogJson {
    format: String,
    format_version: u32,
    versions: Vec<EntryJson>,
}

#[derive(Debug, Serialize, Deserialize)]
struct EntryJson {
    file: String,
    version_id: String,
    run_id: String,
    plan_id: String,
    server_id: String,
    kind: String,
    created_at: String,
    original_size: u64,
    stored_size: u64,
    sha256: String,
    #[serde(default)]
    warnings: u32,
    #[serde(default)]
    key: Option<String>,
    copy_size: u64,
    copy_sha256: String,
}

fn bad(e: impl std::fmt::Display) -> StoreError {
    StoreError::Io(format!("catalog.json: {e}"))
}

fn entry(e: EntryJson) -> Result<SnapshotEntry, StoreError> {
    Ok(SnapshotEntry {
        file: RepositoryPath::new(&e.file).map_err(bad)?,
        version_id: e.version_id.parse().map_err(bad)?,
        run_id: e.run_id.parse().map_err(bad)?,
        plan_id: e.plan_id.parse().map_err(bad)?,
        server_id: e.server_id.parse().map_err(bad)?,
        kind: match e.kind.as_str() {
            "database" => SourceKind::Database,
            "files" => SourceKind::Files,
            other => return Err(bad(format!("unknown kind {other}"))),
        },
        created_at: chrono::DateTime::parse_from_rfc3339(&e.created_at)
            .map_err(bad)?
            .with_timezone(&chrono::Utc),
        original_size: ByteSize::new(e.original_size),
        stored_size: ByteSize::new(e.stored_size),
        sha256: Sha256::new(&e.sha256).map_err(bad)?,
        warnings: e.warnings,
        key: e.key.map(KeyId::new).transpose().map_err(bad)?,
        copy_size: ByteSize::new(e.copy_size),
        copy_sha256: Sha256::new(&e.copy_sha256).map_err(bad)?,
    })
}

/// See the module docs.
#[derive(Debug, Clone, Copy, Default)]
pub struct JsonCatalogSnapshot;

impl CatalogSnapshotCodec for JsonCatalogSnapshot {
    fn encode(&self, entries: &[SnapshotEntry]) -> Result<Vec<u8>, StoreError> {
        let doc = CatalogJson {
            format: FORMAT.to_owned(),
            format_version: FORMAT_VERSION,
            versions: entries
                .iter()
                .map(|e| EntryJson {
                    file: e.file.as_str().to_owned(),
                    version_id: e.version_id.to_string(),
                    run_id: e.run_id.to_string(),
                    plan_id: e.plan_id.to_string(),
                    server_id: e.server_id.to_string(),
                    kind: e.kind.as_str().to_owned(),
                    created_at: e
                        .created_at
                        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    original_size: e.original_size.bytes(),
                    stored_size: e.stored_size.bytes(),
                    sha256: e.sha256.as_str().to_owned(),
                    warnings: e.warnings,
                    key: e.key.as_ref().map(|k| k.as_str().to_owned()),
                    copy_size: e.copy_size.bytes(),
                    copy_sha256: e.copy_sha256.as_str().to_owned(),
                })
                .collect(),
        };
        serde_json::to_vec_pretty(&doc).map_err(bad)
    }

    fn decode(&self, bytes: &[u8]) -> Result<Vec<SnapshotEntry>, StoreError> {
        let doc: CatalogJson = serde_json::from_slice(bytes).map_err(bad)?;
        if doc.format != FORMAT || doc.format_version > FORMAT_VERSION {
            return Err(bad("not a catalog of this version of Arka"));
        }
        doc.versions.into_iter().map(entry).collect()
    }
}

/// The entries of a catalog by their clear file (empty if it cannot be read).
#[must_use]
pub fn entries_by_file(bytes: Option<&[u8]>) -> HashMap<String, SnapshotEntry> {
    bytes.and_then(decode_entries).unwrap_or_default()
}

/// The entries of a catalog by file, or `None` if it cannot be read.
#[must_use]
pub fn decode_entries(bytes: &[u8]) -> Option<HashMap<String, SnapshotEntry>> {
    JsonCatalogSnapshot.decode(bytes).ok().map(|entries| {
        entries
            .into_iter()
            .map(|e| (e.file.as_str().to_owned(), e))
            .collect()
    })
}

/// An entry of a deduplicated version (its tree, ADR-013): the scan of its repository
/// describes it (with its statistics), never the catalog.
#[must_use]
pub fn is_tree(e: &SnapshotEntry) -> bool {
    arka_dedup::repo::version_of_tree(e.file.file_name()).is_some()
}

/// A scanned version described by its catalog entry (an encrypted copy, or a destination
/// that cannot be scanned file by file).
#[must_use]
pub fn scanned(e: &SnapshotEntry) -> arka_application::ops::ports::ScannedVersion {
    use arka_application::ops::ports::{ScanOrigin, ScannedVersion, SealedScan};
    ScannedVersion {
        file: e.file.clone(),
        stored_size: e.stored_size,
        sha256: e.sha256.clone(),
        version_id: Some(e.version_id),
        run_id: Some(e.run_id),
        plan_id: Some(e.plan_id),
        plan_name: None,
        server_id: Some(e.server_id),
        server_name: None,
        kind: e.kind,
        created_at: Some(e.created_at),
        original_size: e.original_size,
        contents: arka_domain::catalog::ContentsSummary::empty(e.kind),
        warnings: e.warnings,
        origin: ScanOrigin::Catalog,
        destination: None,
        sealed: e.key.as_ref().map(|key| SealedScan {
            key: key.clone(),
            size: e.copy_size,
            sha256: e.copy_sha256.clone(),
        }),
        dedup: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let e = SnapshotEntry {
            file: RepositoryPath::new("web/db-shop/2026-11-26_031500.zip").unwrap(),
            version_id: arka_domain::shared::VersionId::new(),
            run_id: arka_domain::shared::RunId::new(),
            plan_id: arka_domain::shared::PlanId::new(),
            server_id: arka_domain::shared::ServerId::new(),
            kind: SourceKind::Database,
            created_at: chrono::DateTime::parse_from_rfc3339("2026-11-26T03:15:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            original_size: ByteSize::new(10),
            stored_size: ByteSize::new(5),
            sha256: Sha256::new("a".repeat(64)).unwrap(),
            warnings: 1,
            key: Some(KeyId::new("0123456789abcdef").unwrap()),
            copy_size: ByteSize::new(6),
            copy_sha256: Sha256::new("b".repeat(64)).unwrap(),
        };
        let bytes = JsonCatalogSnapshot
            .encode(std::slice::from_ref(&e))
            .unwrap();
        assert_eq!(JsonCatalogSnapshot.decode(&bytes).unwrap(), vec![e.clone()]);
        let by = entries_by_file(Some(&bytes));
        let s = scanned(by.get(e.file.as_str()).unwrap());
        assert_eq!(s.sealed.unwrap().size, ByteSize::new(6));
        assert!(JsonCatalogSnapshot.decode(b"{}").is_err());
    }
}
