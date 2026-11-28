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
        let mut o = String::with_capacity(512 + self.entries.len() * 64);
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
        let original: u64 = self.entries.iter().map(|(_, s)| *s).sum();
        let _ = write!(o, "\n  \"original_size\": {original},\n  \"entries\": [");
        for (i, (path, size)) in self.entries.iter().enumerate() {
            o.push_str(if i == 0 { "\n    " } else { ",\n    " });
            o.push_str("{ \"path\": ");
            string(&mut o, path);
            let _ = write!(o, ", \"size\": {size} }}");
        }
        o.push_str(if self.entries.is_empty() {
            "]\n}\n"
        } else {
            "\n  ]\n}\n"
        });
        o.into_bytes()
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
