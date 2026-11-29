//! `GetVersionContents`: what a version contains, for the step "Dónde" of the wizard: every
//! table of a dump (to restore only some) or one folder of a files version (the tree).
//!
//! With an index (SDD §12.3) everything comes from it: the tree with the real dates and sizes
//! of each file, and every table with its rows and dump size. Versions without index fall
//! back to the zip: the tables come from the `manifest.json` (or, older still, from the
//! markers of the dump, `-- Table structure for table …`) and the tree from its entries.

use std::collections::BTreeMap;
use std::sync::Arc;

use arka_domain::shared::VersionId;
use arka_domain::tasks::SourceKind;
use async_trait::async_trait;
use futures::StreamExt;
use futures::io::{AsyncBufReadExt, BufReader};

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::{VersionContentsDto, VersionEntryDto, VersionTableDto, timestamp};
use crate::error::AppError;
use crate::execution::RestoreContext;
use crate::ports::{
    ArchiveEntries, ArchiveEntryKind, ArchiveReader, DestinationStore, DirScope,
    VersionIndexReader, VersionRepository,
};
use crate::support::{load_version, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetVersionContents {
    pub version_id: String,
    /// Folder to list, relative to the root of the version (`""` or absent = root).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub dir: Option<String>,
}

impl Query for GetVersionContents {
    type Output = VersionContentsDto;
    const NAME: &'static str = "GetVersionContents";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<VersionId>(&self.version_id).map(drop)
    }
}

pub struct GetVersionContentsHandler {
    versions: Arc<dyn VersionRepository>,
    destination: Arc<dyn DestinationStore>,
    archives: Arc<dyn ArchiveReader>,
    index: Arc<dyn VersionIndexReader>,
}

impl GetVersionContentsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, restore: &RestoreContext) -> Self {
        Self {
            versions: ctx.versions.clone(),
            destination: ctx.destination.clone(),
            archives: restore.archives.clone(),
            index: restore.index.clone(),
        }
    }

    /// The contents from the index, if the version has one.
    async fn contents_from_index(
        &self,
        version: &arka_domain::catalog::BackupVersion,
        dir: &str,
    ) -> Result<Option<VersionContentsDto>, AppError> {
        let id = version.id().to_string();
        match version.kind() {
            SourceKind::Database => {
                let Some(report) =
                    super::index_support::or_unavailable(self.index.report(version.file()).await)?
                else {
                    return Ok(None);
                };
                if report.meta.tables.is_empty() {
                    return Ok(None);
                }
                let database = report
                    .meta
                    .tables
                    .iter()
                    .find_map(|t| t.schema.clone())
                    .or_else(|| {
                        report.tree.largest.first().and_then(|f| {
                            f.path
                                .strip_suffix(".sqlite")
                                .or_else(|| f.path.strip_suffix(".sql"))
                                .map(str::to_owned)
                        })
                    });
                Ok(Some(VersionContentsDto {
                    version_id: id,
                    kind: version.kind().into(),
                    database,
                    total_files: 0,
                    total_bytes: version.original_size().bytes(),
                    tables: report
                        .meta
                        .tables
                        .into_iter()
                        .map(|t| VersionTableDto {
                            name: t.name,
                            rows: t.rows,
                            bytes: t.dump_bytes,
                        })
                        .collect(),
                    dir: String::new(),
                    entries: Vec::new(),
                }))
            }
            SourceKind::Files => {
                let listed = super::index_support::or_unavailable(
                    self.index
                        .list_dir(version.file(), dir, DirScope::InZip)
                        .await,
                )?;
                let Some(listed) = listed else {
                    return Ok(None);
                };
                let root = if dir.is_empty() {
                    listed.clone()
                } else {
                    self.index
                        .list_dir(version.file(), "", DirScope::InZip)
                        .await?
                        .unwrap_or_default()
                };
                Ok(Some(VersionContentsDto {
                    version_id: id,
                    kind: version.kind().into(),
                    database: None,
                    tables: Vec::new(),
                    dir: dir.to_owned(),
                    total_files: root.iter().map(|e| e.files).sum(),
                    total_bytes: root.iter().map(|e| e.size).sum(),
                    entries: listed
                        .into_iter()
                        .map(|e| VersionEntryDto {
                            modified_at: e
                                .file
                                .as_ref()
                                .filter(|_| !e.is_dir)
                                .and_then(|f| f.mtime)
                                .map(timestamp),
                            name: e.name,
                            path: e.path,
                            is_dir: e.is_dir,
                            size: e.size,
                            files: e.files,
                        })
                        .collect(),
                }))
            }
        }
    }
}

/// Opens a version stored on this computer.
pub(crate) async fn open_version(
    destination: &dyn DestinationStore,
    archives: &dyn ArchiveReader,
    version: &arka_domain::catalog::BackupVersion,
) -> Result<Box<dyn ArchiveEntries>, AppError> {
    let path = destination.local_file(version.file()).ok_or_else(|| {
        AppError::Unavailable(format!(
            "{} is not on this computer",
            version.file().file_name()
        ))
    })?;
    Ok(archives.open(&path).await?)
}

/// Every table and view of a dump: from the manifest, or from the markers of the `.sql`.
pub(crate) async fn tables_of(
    archive: &dyn ArchiveEntries,
) -> Result<Vec<VersionTableDto>, AppError> {
    if let Some(manifest) = archive.manifest().await?
        && !manifest.tables.is_empty()
    {
        return Ok(manifest
            .tables
            .into_iter()
            .map(|t| VersionTableDto {
                name: t.name,
                rows: t.rows,
                bytes: t.bytes,
            })
            .collect());
    }
    let Some(index) = archive
        .entries()
        .iter()
        .position(|e| e.path.starts_with("db/") && e.path.ends_with(".sql"))
    else {
        return Ok(Vec::new());
    };
    let reader = archive.read(index).await?;
    let mut lines = BufReader::new(reader).lines();
    let mut out: Vec<VersionTableDto> = Vec::new();
    while let Some(line) = lines.next().await {
        let Ok(line) = line else { break };
        let name = line
            .strip_prefix("-- Table structure for table ")
            .or_else(|| line.strip_prefix("-- View structure for view "))
            .and_then(unquote);
        if let Some(name) = name
            && !out.iter().any(|t| t.name == name)
        {
            out.push(VersionTableDto {
                name,
                rows: None,
                bytes: None,
            });
        }
    }
    Ok(out)
}

/// `` `we``ird` `` → `` we`ird ``.
fn unquote(raw: &str) -> Option<String> {
    let inner = raw.trim().strip_prefix('`')?.strip_suffix('`')?;
    Some(inner.replace("``", "`"))
}

/// One level of a files version under `dir`.
pub(crate) fn list_dir(
    archive: &dyn ArchiveEntries,
    dir: &str,
) -> (Vec<VersionEntryDto>, u64, u64) {
    let dir = dir.trim_matches('/');
    let prefix = if dir.is_empty() {
        "files/".to_owned()
    } else {
        format!("files/{dir}/")
    };
    let mut children: BTreeMap<String, VersionEntryDto> = BTreeMap::new();
    let (mut total_files, mut total_bytes) = (0u64, 0u64);
    for entry in archive.entries() {
        if !entry.path.starts_with("files/") {
            continue;
        }
        if entry.kind == ArchiveEntryKind::File {
            total_files += 1;
            total_bytes = total_bytes.saturating_add(entry.size);
        }
        let Some(rest) = entry.path.strip_prefix(&prefix).map(str::to_owned) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        let (name, below) = match rest.split_once('/') {
            Some((name, _)) => (name.to_owned(), true),
            None => (rest.clone(), entry.kind == ArchiveEntryKind::Dir),
        };
        let path = if dir.is_empty() {
            name.clone()
        } else {
            format!("{dir}/{name}")
        };
        let child = children
            .entry(name.clone())
            .or_insert_with(|| VersionEntryDto {
                name,
                path,
                is_dir: below,
                size: 0,
                files: 0,
                modified_at: None,
            });
        child.is_dir |= below;
        if entry.kind == ArchiveEntryKind::File {
            child.size = child.size.saturating_add(entry.size);
            child.files += 1;
            if !below {
                child.modified_at = entry.modified.map(timestamp);
            }
        }
    }
    let mut entries: Vec<VersionEntryDto> = children.into_values().collect();
    entries.sort_by(|a, b| (!a.is_dir, &a.name).cmp(&(!b.is_dir, &b.name)));
    (entries, total_files, total_bytes)
}

#[async_trait]
impl QueryHandler<GetVersionContents> for GetVersionContentsHandler {
    async fn handle(&self, q: GetVersionContents) -> Result<VersionContentsDto, AppError> {
        let id: VersionId = parse_id(&q.version_id)?;
        let version = load_version(&*self.versions, id).await?;
        let dir = q
            .dir
            .clone()
            .unwrap_or_default()
            .trim_matches('/')
            .to_owned();
        if let Some(contents) = self.contents_from_index(&version, &dir).await? {
            return Ok(contents);
        }
        let archive = open_version(&*self.destination, &*self.archives, &version).await?;
        Ok(match version.kind() {
            SourceKind::Database => {
                let manifest = archive.manifest().await?;
                let tables = tables_of(&*archive).await?;
                VersionContentsDto {
                    version_id: id.to_string(),
                    kind: version.kind().into(),
                    database: manifest.and_then(|m| m.database),
                    total_files: 0,
                    total_bytes: version.original_size().bytes(),
                    tables,
                    dir: String::new(),
                    entries: Vec::new(),
                }
            }
            SourceKind::Files => {
                let (entries, total_files, total_bytes) = list_dir(&*archive, &dir);
                VersionContentsDto {
                    version_id: id.to_string(),
                    kind: version.kind().into(),
                    database: None,
                    tables: Vec::new(),
                    dir,
                    entries,
                    total_files,
                    total_bytes,
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::ports::{ManifestTable, VersionManifest};
    use crate::testing::{FakeEntry, TestEnv, mysql_access, sftp_access};

    #[test]
    fn lists_one_folder_of_a_files_version() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![sftp_access(None)]);
        let plan = env.seed_files_plan(&server, "/var/www");
        let v = env.seed_restorable_version(
            &plan,
            &[
                FakeEntry::file("files/index.php", b"<?php"),
                FakeEntry::file("files/src/app/a.php", b"aaaa"),
                FakeEntry::file("files/src/b.js", b"bb"),
                FakeEntry::dir("files/empty"),
            ],
        );
        let ask = |dir: Option<&str>| {
            block_on(env.restore_queries().ask(GetVersionContents {
                version_id: v.id().to_string(),
                dir: dir.map(str::to_owned),
            }))
            .unwrap()
        };
        let root = ask(None);
        assert_eq!(root.total_files, 3);
        assert_eq!(root.total_bytes, 11);
        let names: Vec<(&str, bool, u64)> = root
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.is_dir, e.files))
            .collect();
        assert_eq!(
            names,
            vec![
                ("empty", true, 0),
                ("src", true, 2),
                ("index.php", false, 1)
            ]
        );
        let src = ask(Some("src/"));
        assert_eq!(src.dir, "src");
        assert_eq!(src.entries[0].path, "src/app");
        assert_eq!(src.entries[1].name, "b.js");
        assert_eq!(src.entries[1].size, 2);
    }

    #[test]
    fn tables_come_from_the_manifest_or_the_dump_markers() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let with_manifest = env.seed_restorable_version_with(
            &plan,
            &[FakeEntry::file("db/shop.sql", b"SELECT 1;")],
            Some(VersionManifest {
                kind: "database".into(),
                database: Some("shop".into()),
                tables: vec![ManifestTable {
                    name: "orders".into(),
                    rows: Some(3),
                    bytes: Some(10),
                }],
                ..VersionManifest::default()
            }),
        );
        let c = block_on(env.restore_queries().ask(GetVersionContents {
            version_id: with_manifest.id().to_string(),
            dir: None,
        }))
        .unwrap();
        assert_eq!(c.database.as_deref(), Some("shop"));
        assert_eq!(c.tables.len(), 1);
        assert_eq!(c.tables[0].rows, Some(3));
        let old = env.seed_restorable_version(
            &plan,
            &[FakeEntry::file(
                "db/shop.sql",
                b"--\n-- Table structure for table `orders`\n--\nCREATE TABLE x;\n--\n-- Dumping data for table `orders`\n--\n-- View structure for view `we``ird`\n",
            )],
        );
        let c = block_on(env.restore_queries().ask(GetVersionContents {
            version_id: old.id().to_string(),
            dir: None,
        }))
        .unwrap();
        let names: Vec<&str> = c.tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["orders", "we`ird"]);
    }
}
