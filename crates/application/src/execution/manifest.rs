//! `manifest.json` of a version (SDD §12.2), written by hand (the crate has no serde).

use std::fmt::Write as _;

use arka_domain::execution::PlanSnapshot;
use arka_domain::shared::RunId;
use arka_domain::tasks::SourceKind;
use chrono::{DateTime, Utc};

use crate::dto::{DbEngine, timestamp};
use crate::ports::ArchiveOptions;

/// What the version contains, by kind of source.
pub(crate) enum ManifestSource<'a> {
    Database {
        engine: DbEngine,
        server_version: &'a str,
        database: &'a str,
        tables: u32,
        rows: u64,
        excluded_data: Vec<String>,
        /// Rows and SQL bytes of each table (`table_list`: a restore validates against it).
        per_table: &'a [crate::ports::TableDumpStats],
    },
    Files {
        access: &'a str,
        root: &'a str,
        files: u64,
        directories: u64,
        warnings: u32,
    },
}

pub(crate) struct Manifest<'a> {
    pub run_id: RunId,
    pub plan: &'a PlanSnapshot,
    pub created_at: DateTime<Utc>,
    pub source: ManifestSource<'a>,
    pub options: ArchiveOptions,
    /// Path inside the zip and uncompressed size.
    pub entries: &'a [(String, u64)],
}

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

impl Manifest<'_> {
    pub(crate) fn to_json(&self) -> Vec<u8> {
        let original: u64 = self.entries.iter().map(|(_, s)| *s).sum();
        let mut o = self.head_json(original);
        for (i, (path, size)) in self.entries.iter().enumerate() {
            o.push_str(&Self::entry_json(path, *size, i == 0));
        }
        o.push_str(Self::tail_json(self.entries.is_empty()));
        o.into_bytes()
    }

    /// Everything before the list of entries of a files version, with the original size
    /// already known. The caller streams the entries (they can be millions) from a
    /// temporary row file (issue #57).
    pub(crate) fn head_json(&self, original: u64) -> String {
        let mut o = String::with_capacity(512);
        let p = self.plan;
        o.push_str(
            "{\n  \"format\": \"arka-backup\",\n  \"format_version\": 1,\n  \"app_version\": ",
        );
        string(&mut o, env!("CARGO_PKG_VERSION"));
        o.push_str(",\n  \"run_id\": ");
        string(&mut o, &self.run_id.to_string());
        o.push_str(",\n  \"plan\": { \"id\": ");
        string(&mut o, &p.plan_id().to_string());
        o.push_str(", \"name\": ");
        string(&mut o, p.plan_name().as_str());
        o.push_str(" },\n  \"server\": { \"id\": ");
        string(&mut o, &p.server_id().to_string());
        o.push_str(", \"name\": ");
        string(&mut o, p.server_name().as_str());
        o.push_str(", \"host\": ");
        string(&mut o, &p.host().to_string());
        o.push_str(" },\n  \"kind\": ");
        string(
            &mut o,
            match p.source().kind() {
                SourceKind::Database => "database",
                SourceKind::Files => "files",
            },
        );
        o.push_str(",\n  \"created_at\": ");
        string(&mut o, &timestamp(self.created_at));
        o.push_str(",\n  \"source\": { ");
        match &self.source {
            ManifestSource::Database {
                engine,
                server_version,
                database,
                tables,
                rows,
                excluded_data,
                per_table,
            } => {
                o.push_str("\"engine\": ");
                string(&mut o, engine.as_str());
                o.push_str(", \"server_version\": ");
                string(&mut o, server_version);
                o.push_str(", \"database\": ");
                string(&mut o, database);
                let _ = write!(
                    o,
                    ", \"tables\": {tables}, \"rows\": {rows}, \"excluded_data\": ["
                );
                for (i, t) in excluded_data.iter().enumerate() {
                    if i > 0 {
                        o.push_str(", ");
                    }
                    string(&mut o, t);
                }
                o.push_str("], \"table_list\": [");
                for (i, t) in per_table.iter().enumerate() {
                    if i > 0 {
                        o.push_str(", ");
                    }
                    o.push_str("{ \"name\": ");
                    string(&mut o, &t.name);
                    let _ = write!(o, ", \"rows\": {}, \"bytes\": {} }}", t.rows, t.bytes);
                }
                o.push(']');
            }
            ManifestSource::Files {
                access,
                root,
                files,
                directories,
                warnings,
            } => {
                o.push_str("\"access\": ");
                string(&mut o, access);
                o.push_str(", \"root\": ");
                string(&mut o, root);
                let _ = write!(
                    o,
                    ", \"files\": {files}, \"directories\": {directories}, \"warnings\": {warnings}"
                );
            }
        }
        o.push_str(" },\n  \"compression\": { \"method\": ");
        string(&mut o, self.options.method.as_str());
        let _ = write!(o, ", \"level\": {} }},", self.options.level.get());
        o.push_str("\n  \"encryption\": null,");
        let _ = write!(o, "\n  \"original_size\": {original},\n  \"entries\": [");
        o
    }

    /// One entry of the list, ready to be appended to [`Self::head_json`].
    pub(crate) fn entry_json(path: &str, size: u64, first: bool) -> String {
        let mut o = String::with_capacity(path.len() + 48);
        o.push_str(if first { "\n    " } else { ",\n    " });
        o.push_str("{ \"path\": ");
        string(&mut o, path);
        let _ = write!(o, ", \"size\": {size} }}");
        o
    }

    /// Closes the list of entries and the document.
    pub(crate) const fn tail_json(empty: bool) -> &'static str {
        if empty { "]\n}\n" } else { "\n  ]\n}\n" }
    }
}

/// Writes the `entries` list of a files manifest to a temporary row file of the staging
/// area, so neither the manifest nor its list has to stay in memory (issue #57).
pub(crate) struct ManifestEntries {
    inner: Box<dyn futures::io::AsyncWrite + Unpin + Send>,
    buffer: Vec<u8>,
    entries: u64,
}

impl ManifestEntries {
    pub(crate) fn new(inner: Box<dyn futures::io::AsyncWrite + Unpin + Send>) -> Self {
        Self {
            inner,
            buffer: Vec::with_capacity(64 * 1024),
            entries: 0,
        }
    }

    pub(crate) async fn add(&mut self, path: &str, size: u64) -> std::io::Result<()> {
        use futures::io::AsyncWriteExt as _;
        let first = self.entries == 0;
        self.buffer
            .extend_from_slice(Manifest::entry_json(path, size, first).as_bytes());
        self.entries = self.entries.saturating_add(1);
        if self.buffer.len() >= 64 * 1024 {
            self.inner.write_all(&self.buffer).await?;
            self.buffer.clear();
        }
        Ok(())
    }

    /// Writes what is left and closes the temporary file. Returns how many entries it holds.
    pub(crate) async fn finish(mut self) -> std::io::Result<u64> {
        use futures::io::AsyncWriteExt as _;
        if !self.buffer.is_empty() {
            self.inner.write_all(&self.buffer).await?;
            self.buffer.clear();
        }
        self.inner.close().await?;
        Ok(self.entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_manifests_list_their_tables() {
        use crate::ports::TableDumpStats;
        use crate::testing::{TestEnv, mysql_access};
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let snapshot = PlanSnapshot::capture(&plan, &server).unwrap();
        let per_table = vec![
            TableDumpStats {
                name: "orders".into(),
                rows: 7,
                bytes: 100,
                detail: crate::ports::TableDumpDetail::default(),
            },
            TableDumpStats {
                name: "we\"ird".into(),
                rows: 0,
                bytes: 5,
                detail: crate::ports::TableDumpDetail::default(),
            },
        ];
        let json = Manifest {
            run_id: RunId::new(),
            plan: &snapshot,
            created_at: env.clock.now(),
            source: ManifestSource::Database {
                engine: DbEngine::Mysql,
                server_version: "8.4.3",
                database: "shop",
                tables: 2,
                rows: 7,
                excluded_data: vec![],
                per_table: &per_table,
            },
            options: ArchiveOptions {
                method: arka_domain::tasks::CompressionMethod::default(),
                level: arka_domain::tasks::CompressionLevel::default(),
            },
            entries: &[("db/shop.sql".to_owned(), 105)],
        }
        .to_json();
        let value: serde_json::Value = serde_json::from_slice(&json).unwrap();
        let list = value["source"]["table_list"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["name"], "orders");
        assert_eq!(list[0]["rows"], 7);
        assert_eq!(list[1]["name"], "we\"ird");
    }

    #[test]
    fn escapes_strings() {
        let mut o = String::new();
        string(&mut o, "a\"b\\c\n\u{1}");
        assert_eq!(o, r#""a\"b\\c\n\u0001""#);
    }
}
