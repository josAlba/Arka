//! What the pipeline gathers for the index of a version (SDD §12.3): one row per file (with
//! its metadata, fingerprint and status), the warnings and a summary of the log, plus the
//! snapshot of the task as JSON.

use std::fmt::Write as _;

use arka_domain::execution::{BackupRun, PlanSnapshot};
use arka_domain::tasks::{RetentionPolicy, Source, TableFilter};
use chrono::{DateTime, Utc};

use crate::dto::EntryKind;
use crate::ports::{
    EntryStats, IndexFile, IndexFileKind, IndexFileStatus, IndexLogLine, IndexPhase, IndexPlan,
    IndexWarning, RemoteEntry,
};

/// Lines of the log kept in the index at most (the full log stays in `runs/<id>.log`).
const LOG_LINES: usize = 500;
/// Warnings kept in the index at most.
const WARNINGS: usize = 10_000;

/// Warnings and log of one attempt, for the index.
#[derive(Debug, Default)]
pub(crate) struct Journal {
    pub warnings: Vec<IndexWarning>,
    pub log: Vec<IndexLogLine>,
}

impl Journal {
    pub(crate) fn log(&mut self, at: DateTime<Utc>, level: &str, message: impl Into<String>) {
        if self.log.len() < LOG_LINES {
            self.log.push(IndexLogLine {
                at,
                level: level.to_owned(),
                message: message.into(),
            });
        }
    }

    pub(crate) fn warn(
        &mut self,
        at: DateTime<Utc>,
        code: &str,
        path: Option<&str>,
        message: impl Into<String>,
    ) {
        let message = message.into();
        self.log(
            at,
            "warn",
            path.map_or_else(|| message.clone(), |p| format!("{p}: {message}")),
        );
        if self.warnings.len() < WARNINGS {
            self.warnings.push(IndexWarning {
                at,
                code: code.to_owned(),
                path: path.map(str::to_owned),
                message,
            });
        }
    }
}

/// Lowercase hex of a digest.
pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// The row of an entry of the listing.
pub(crate) fn file_row(entry: &RemoteEntry, status: IndexFileStatus) -> IndexFile {
    let kind = match entry.kind {
        EntryKind::File => IndexFileKind::File,
        EntryKind::Directory => IndexFileKind::Dir,
        EntryKind::Symlink => IndexFileKind::Symlink,
    };
    let s = &entry.stat;
    IndexFile {
        size: entry.size,
        mode: s.mode.or(entry.mode),
        uid: s.uid,
        gid: s.gid,
        owner: s.owner.clone(),
        group_name: s.group.clone(),
        mtime: entry.modified,
        ctime: s.changed,
        btime: s.created,
        atime: s.accessed,
        symlink_target: s.symlink_target.clone(),
        ..IndexFile::new(entry.relative.clone(), kind, status)
    }
}

/// Completes a row with what the archiver computed.
pub(crate) fn with_stats(mut row: IndexFile, zip_entry: &str, stats: &EntryStats) -> IndexFile {
    row.zip_entry = Some(zip_entry.to_owned());
    row.crc32 = stats.crc32;
    row.sha256 = stats.sha256.as_ref().map(|d| hex(d));
    if row.kind == IndexFileKind::File {
        row.size = stats.bytes;
    }
    row
}

/// The phases of the run so far (`Compressing` is still open when the index closes).
pub(crate) fn phases(run: &BackupRun) -> Vec<IndexPhase> {
    run.phases()
        .iter()
        .map(|p| IndexPhase {
            phase: p.phase().as_str().to_owned(),
            attempt: p.attempt(),
            started_at: p.started_at(),
            finished_at: p.finished_at(),
            bytes: p.bytes().bytes(),
            items: p.items(),
            outcome: p.outcome().map(|o| o.as_str().to_owned()),
        })
        .collect()
}

// --- JSON of the snapshot (the crate has no serde) ------------------------------------------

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

fn list<T: AsRef<str>>(out: &mut String, items: &[T]) {
    out.push('[');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        string(out, item.as_ref());
    }
    out.push(']');
}

fn source_json(source: &Source) -> String {
    let mut o = String::from("{");
    match source {
        Source::Database {
            access,
            database,
            selection,
            ..
        } => {
            o.push_str("\"kind\": \"database\", \"access\": ");
            string(&mut o, access.as_str());
            o.push_str(", \"database\": ");
            string(&mut o, database.as_str());
            let names = |tables: &[arka_domain::tasks::TableName]| {
                tables.iter().map(ToString::to_string).collect::<Vec<_>>()
            };
            match selection.tables() {
                TableFilter::All => o.push_str(", \"tables\": \"all\""),
                TableFilter::Only(t) => {
                    o.push_str(", \"only\": ");
                    list(&mut o, &names(t));
                }
            }
            o.push_str(", \"exclude_data\": ");
            list(&mut o, &names(selection.exclude_data()));
        }
        Source::Files {
            access,
            root,
            include,
            exclude,
            follow_symlinks,
            preserve_metadata,
            ..
        } => {
            o.push_str("\"kind\": \"files\", \"access\": ");
            string(&mut o, access.as_str());
            o.push_str(", \"root\": ");
            string(&mut o, root.as_str());
            o.push_str(", \"include\": ");
            list(
                &mut o,
                &include.iter().map(|g| g.as_str()).collect::<Vec<_>>(),
            );
            o.push_str(", \"exclude\": ");
            list(
                &mut o,
                &exclude.iter().map(|g| g.as_str()).collect::<Vec<_>>(),
            );
            let _ = write!(
                o,
                ", \"follow_symlinks\": {follow_symlinks}, \"preserve_metadata\": {preserve_metadata}"
            );
        }
    }
    o.push('}');
    o
}

fn retention_json(r: &RetentionPolicy) -> String {
    let mut o = String::from("{");
    let num = |v: Option<u64>| v.map_or_else(|| "null".to_owned(), |n| n.to_string());
    let _ = write!(
        o,
        "\"keep_last\": {}, \"keep_within_days\": {}, \"max_total_bytes\": {}, \"min_keep\": {}",
        num(r.keep_last().map(|n| u64::from(n.get()))),
        num(r.keep_within_days().map(|n| u64::from(n.get()))),
        num(r.max_total_size().map(|s| s.bytes())),
        r.min_keep().get()
    );
    match r.gfs() {
        Some(g) => {
            let _ = write!(
                o,
                ", \"gfs\": {{\"daily\": {}, \"weekly\": {}, \"monthly\": {}, \"yearly\": {}}}",
                g.daily(),
                g.weekly(),
                g.monthly(),
                g.yearly()
            );
        }
        None => o.push_str(", \"gfs\": null"),
    }
    o.push('}');
    o
}

/// The `plan_snapshot` row.
pub(crate) fn plan_row(p: &PlanSnapshot) -> IndexPlan {
    let o = p.options();
    let options = format!(
        "{{\"compression\": \"{}\", \"level\": {}, \"connect_timeout_s\": {}, \"run_timeout_s\": {}, \"max_retries\": {}}}",
        o.compression().as_str(),
        o.level().get(),
        o.connect_timeout().as_secs(),
        o.run_timeout()
            .map_or_else(|| "null".to_owned(), |t| t.as_secs().to_string()),
        o.max_retries()
    );
    IndexPlan {
        id: p.plan_id().to_string(),
        name: p.plan_name().as_str().to_owned(),
        source_json: source_json(p.source()),
        schedule_json: None,
        retention_json: retention_json(p.retention()),
        options_json: options,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn json_of_the_snapshot_is_valid() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let snapshot = PlanSnapshot::capture(&plan, &server).unwrap();
        let row = plan_row(&snapshot);
        for json in [&row.source_json, &row.retention_json, &row.options_json] {
            serde_json::from_str::<serde_json::Value>(json)
                .unwrap_or_else(|e| panic!("{json}: {e}"));
        }
        assert!(row.source_json.contains("\"database\": \"shop\""));
        assert_eq!(hex(&[0, 15, 255]), "000fff");
    }

    #[test]
    fn the_journal_is_bounded() {
        let mut j = Journal::default();
        let at = chrono::DateTime::<Utc>::UNIX_EPOCH;
        for i in 0..(LOG_LINES + 10) {
            j.log(at, "info", format!("{i}"));
        }
        j.warn(at, "FileVanished", Some("a.txt"), "gone");
        assert_eq!(j.log.len(), LOG_LINES);
        assert_eq!(j.warnings.len(), 1);
    }
}
