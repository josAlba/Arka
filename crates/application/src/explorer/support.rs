//! Pure helpers of the explorer: the version header, its engine, the size estimate, the cells
//! for the UI and the exports.

use std::fmt::Write as _;

use arka_domain::catalog::BackupVersion;
use arka_domain::inventory::AccessKind;
use arka_domain::tasks::Source;

use crate::dto::{
    ColumnKindDto, DbEngine, ExplorerCellDto, ExplorerQueryStatusDto, ExplorerVersionDto, timestamp,
};
use crate::ports::{
    ColumnKind, IndexReport, PlanRepository, QueryOutcome, ServerRepository, SqlCell, SqlValue,
};

/// SQLite takes a bit more than the `INSERT`s of a dump (pages, the primary key index).
pub const SQLITE_FACTOR_PERCENT: u64 = 120;

/// Estimated size in SQLite of a table whose section of the dump has `dump_bytes`.
#[must_use]
pub fn estimate_table(dump_bytes: u64, rows: Option<u64>, sample: Option<u64>) -> u64 {
    let full = dump_bytes.saturating_mul(SQLITE_FACTOR_PERCENT) / 100;
    match (sample, rows) {
        (Some(sample), Some(rows)) if rows > sample && rows > 0 => {
            // u128: big dumps × big samples overflow u64.
            u64::try_from(u128::from(full) * u128::from(sample) / u128::from(rows)).unwrap_or(full)
        }
        _ => full,
    }
}

/// The engine of a database version: its plan, else the index, else `None`.
pub(crate) async fn version_engine(
    plans: &dyn PlanRepository,
    version: &BackupVersion,
    report: Option<&IndexReport>,
) -> Option<DbEngine> {
    if let Ok(Some(plan)) = plans.get(version.plan_id()).await
        && let Source::Database { access, file, .. } = plan.source()
    {
        if file.is_some() {
            return Some(DbEngine::Sqlite);
        }
        return engine_of(*access);
    }
    let kind = report?.meta.server.access_kind.to_ascii_lowercase();
    match kind.as_str() {
        "mysql" | "mariadb" => Some(DbEngine::Mysql),
        "postgres" | "postgresql" => Some(DbEngine::Postgres),
        // A database version read through a file access is a SQLite file.
        "local" | "sftp" => Some(DbEngine::Sqlite),
        _ => None,
    }
}

const fn engine_of(access: AccessKind) -> Option<DbEngine> {
    match access {
        AccessKind::MySql => Some(DbEngine::Mysql),
        AccessKind::Postgres => Some(DbEngine::Postgres),
        _ => None,
    }
}

/// The header of an explorer: names from the inventory, or from the index of the version
/// when its plan or server no longer exist.
pub(crate) async fn version_header(
    plans: &dyn PlanRepository,
    servers: &dyn ServerRepository,
    version: &BackupVersion,
    report: Option<&IndexReport>,
    engine: DbEngine,
) -> ExplorerVersionDto {
    let plan = plans.get(version.plan_id()).await.ok().flatten();
    let server = servers.get(version.server_id()).await.ok().flatten();
    let database = plan
        .as_ref()
        .and_then(|p| match p.source() {
            Source::Database { database, .. } => Some(database.to_string()),
            Source::Files { .. } => None,
        })
        .or_else(|| report.and_then(|r| r.meta.tables.iter().find_map(|t| t.schema.clone())));
    ExplorerVersionDto {
        version_id: version.id().to_string(),
        plan_id: version.plan_id().to_string(),
        plan_name: plan.as_ref().map_or_else(
            || report.map(|r| r.meta.plan.name.clone()).unwrap_or_default(),
            |p| p.name().to_string(),
        ),
        server_id: version.server_id().to_string(),
        server_name: server.as_ref().map_or_else(
            || {
                report
                    .map(|r| r.meta.server.name.clone())
                    .unwrap_or_default()
            },
            |s| s.name().to_string(),
        ),
        database,
        engine,
        created_at: timestamp(version.created_at()),
        dump_bytes: version.original_size().bytes(),
    }
}

#[must_use]
pub const fn kind_dto(kind: ColumnKind) -> ColumnKindDto {
    match kind {
        ColumnKind::Integer => ColumnKindDto::Integer,
        ColumnKind::Real => ColumnKindDto::Real,
        ColumnKind::Decimal => ColumnKindDto::Decimal,
        ColumnKind::Boolean => ColumnKindDto::Boolean,
        ColumnKind::Text => ColumnKindDto::Text,
        ColumnKind::Date => ColumnKindDto::Date,
        ColumnKind::DateTime => ColumnKindDto::DateTime,
        ColumnKind::Time => ColumnKindDto::Time,
        ColumnKind::Json => ColumnKindDto::Json,
        ColumnKind::Enum => ColumnKindDto::Enum,
        ColumnKind::Binary => ColumnKindDto::Binary,
        ColumnKind::Bit => ColumnKindDto::Bit,
        ColumnKind::Uuid => ColumnKindDto::Uuid,
        ColumnKind::Array => ColumnKindDto::Array,
        ColumnKind::Other => ColumnKindDto::Other,
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(char::from(HEX[usize::from(b >> 4)]));
        out.push(char::from(HEX[usize::from(b & 0x0f)]));
    }
    out
}

/// Standard base64 (with padding).
#[must_use]
pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[((n >> (18 - 6 * i)) & 0x3f) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The image type of some bytes, by their signature (PNG, JPEG, GIF, WebP, BMP, ICO).
#[must_use]
pub fn sniff_image(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if head.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        Some("image/webp")
    } else if head.starts_with(b"BM") && head.len() >= 14 {
        Some("image/bmp")
    } else if head.starts_with(&[0, 0, 1, 0]) && head.len() >= 6 {
        Some("image/x-icon")
    } else {
        None
    }
}

/// Shortest text of a float that reads back the same.
#[must_use]
pub fn real_text(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}

#[must_use]
pub fn cell_dto(cell: SqlCell) -> ExplorerCellDto {
    match cell {
        SqlCell::Null => ExplorerCellDto::Null,
        SqlCell::Integer(i) => ExplorerCellDto::Integer {
            value: i.to_string(),
        },
        SqlCell::Real(r) => ExplorerCellDto::Real {
            value: real_text(r),
        },
        SqlCell::Text { value, full_chars } => ExplorerCellDto::Text {
            value,
            full_length: full_chars,
        },
        SqlCell::Blob { head, size } => ExplorerCellDto::Blob {
            size,
            mime: sniff_image(&head).map(str::to_owned),
            head: hex(&head),
        },
    }
}

#[must_use]
pub const fn status_dto(outcome: &QueryOutcome) -> ExplorerQueryStatusDto {
    match outcome {
        QueryOutcome::Rows => ExplorerQueryStatusDto::Ok,
        QueryOutcome::ReadOnly(_) => ExplorerQueryStatusDto::ReadOnly,
        QueryOutcome::Error(_) => ExplorerQueryStatusDto::Error,
        QueryOutcome::Timeout => ExplorerQueryStatusDto::Timeout,
        QueryOutcome::Stopped => ExplorerQueryStatusDto::Stopped,
    }
}

#[must_use]
pub fn outcome_message(outcome: &QueryOutcome) -> Option<String> {
    match outcome {
        QueryOutcome::ReadOnly(m) | QueryOutcome::Error(m) => Some(m.clone()),
        _ => None,
    }
}

/// A whole value as text for the exports (`None` = NULL). BLOBs as `0x…`.
fn export_text(value: &SqlCell) -> Option<String> {
    match value {
        SqlCell::Null => None,
        SqlCell::Integer(i) => Some(i.to_string()),
        SqlCell::Real(r) => Some(real_text(*r)),
        SqlCell::Text { value, .. } => Some(value.clone()),
        SqlCell::Blob { head, .. } => Some(format!("0x{}", hex(head))),
    }
}

fn csv_field(out: &mut String, text: &str) {
    if text.contains([',', '"', '\n', '\r']) || text.starts_with(' ') || text.ends_with(' ') {
        out.push('"');
        out.push_str(&text.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(text);
    }
}

/// CSV (RFC 4180, `\r\n`): a header and one line per row; NULL is an empty field.
#[must_use]
pub fn to_csv(columns: &[String], rows: &[Vec<SqlCell>]) -> String {
    let mut out = String::new();
    for (i, c) in columns.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        csv_field(&mut out, c);
    }
    out.push_str("\r\n");
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            if let Some(text) = export_text(cell) {
                csv_field(&mut out, &text);
            }
        }
        out.push_str("\r\n");
    }
    out
}

fn json_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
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

/// JSON: an array of objects (`column → value`). Integers outside ±2^53 and BLOBs are
/// strings so nothing is lost.
#[must_use]
pub fn to_json(columns: &[String], rows: &[Vec<SqlCell>]) -> String {
    const SAFE: i64 = 9_007_199_254_740_991;
    let mut out = String::from("[");
    for (r, row) in rows.iter().enumerate() {
        out.push_str(if r == 0 { "\n  {" } else { ",\n  {" });
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            json_string(&mut out, columns.get(i).map_or("", String::as_str));
            out.push_str(": ");
            match cell {
                SqlCell::Null => out.push_str("null"),
                SqlCell::Integer(v) if (-SAFE..=SAFE).contains(v) => {
                    let _ = write!(out, "{v}");
                }
                SqlCell::Real(v) if v.is_finite() => out.push_str(&real_text(*v)),
                other => json_string(&mut out, &export_text(other).unwrap_or_default()),
            }
        }
        out.push('}');
    }
    out.push_str(if rows.is_empty() { "]\n" } else { "\n]\n" });
    out
}

/// A whole value of the inspector.
#[must_use]
pub fn value_parts(value: &SqlValue) -> (&'static str, Option<String>, Option<&[u8]>) {
    match value {
        SqlValue::Null => ("null", None, None),
        SqlValue::Integer(i) => ("integer", Some(i.to_string()), None),
        SqlValue::Real(r) => ("real", Some(real_text(*r)), None),
        SqlValue::Text(t) => ("text", Some(t.clone()), None),
        SqlValue::Blob(b) => ("blob", None, Some(b.as_slice())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_rfc_vectors() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), expected);
        }
    }

    #[test]
    fn images_are_recognised_by_their_signature() {
        assert_eq!(
            sniff_image(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"),
            Some("image/png")
        );
        assert_eq!(sniff_image(&[0xff, 0xd8, 0xff, 0xe0]), Some("image/jpeg"));
        assert_eq!(sniff_image(b"GIF89a.."), Some("image/gif"));
        assert_eq!(sniff_image(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff_image(b"hello"), None);
    }

    #[test]
    fn the_estimate_scales_with_the_sample() {
        assert_eq!(estimate_table(1000, Some(100), None), 1200);
        assert_eq!(estimate_table(1000, Some(100), Some(10)), 120);
        assert_eq!(estimate_table(1000, Some(5), Some(10)), 1200);
        assert_eq!(estimate_table(1000, None, Some(10)), 1200);
        // No overflow with huge dumps.
        assert!(estimate_table(u64::MAX / 2, Some(u64::MAX), Some(u64::MAX / 4)) > 0);
    }

    #[test]
    fn exports_keep_every_value() {
        let columns = vec![
            "id".to_owned(),
            "note, \"quoted\"".to_owned(),
            "blob".to_owned(),
        ];
        let rows = vec![
            vec![
                SqlCell::Integer(i64::MAX),
                SqlCell::Text {
                    value: "a,\"b\"\nc 🚀".into(),
                    full_chars: None,
                },
                SqlCell::Blob {
                    head: vec![0, 255],
                    size: 2,
                },
            ],
            vec![SqlCell::Real(1.5), SqlCell::Null, SqlCell::Integer(7)],
        ];
        let csv = to_csv(&columns, &rows);
        assert_eq!(
            csv,
            "id,\"note, \"\"quoted\"\"\",blob\r\n9223372036854775807,\"a,\"\"b\"\"\nc 🚀\",0x00ff\r\n1.5,,7\r\n"
        );
        let json = to_json(&columns, &rows);
        assert!(json.contains("\"id\": \"9223372036854775807\""), "{json}");
        assert!(json.contains("\"blob\": \"0x00ff\""), "{json}");
        assert!(json.contains("\"id\": 1.5"), "{json}");
        assert!(json.contains("\"note, \\\"quoted\\\"\": null"), "{json}");
        assert!(json.contains("a,\\\"b\\\"\\nc 🚀"), "{json}");
        assert_eq!(to_json(&columns, &[]), "[]\n");
    }
}
