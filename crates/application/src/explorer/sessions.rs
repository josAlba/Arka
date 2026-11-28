//! The open explorers, in memory (they are ephemeral: nothing is persisted, and their
//! temporary databases are deleted when they close and at start-up).
//!
//! Like the live progress of the runs, this is telemetry of the runtime, not domain state:
//! the conversion writes its progress here, the sampler of the app turns it into
//! `explorer://progress` and the queries read the report and the path of the database.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Utc};
use tokio_util::sync::CancellationToken;

use crate::dto::{
    ExplorerProgressDto, ExplorerStateDto, ExplorerTableProgressDto, ExplorerTableStateDto,
    ExplorerVersionDto,
};
use crate::ports::{ConversionReport, ConvertOptions, Transfer};

/// What an explorer is made of.
#[derive(Debug, Clone)]
pub struct NewSession {
    pub id: String,
    pub version: ExplorerVersionDto,
    pub options: ConvertOptions,
    /// The selected tables with the rows the index expects, in dump order.
    pub expected: Vec<(String, Option<u64>)>,
    pub opened_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
struct TableProgress {
    name: String,
    state: ExplorerTableStateDto,
    rows: u64,
    rows_expected: Option<u64>,
    /// Cumulative rows of the conversion when this table started.
    start: u64,
}

#[derive(Debug)]
struct Session {
    new: NewSession,
    state: ExplorerStateDto,
    error: Option<String>,
    tables: Vec<TableProgress>,
    current: Option<usize>,
    rows_done: u64,
    bytes_done: u64,
    bytes_total: Option<u64>,
    report: Option<ConversionReport>,
    db: Option<PathBuf>,
    queries: HashMap<String, CancellationToken>,
    /// Changed since the sampler last looked.
    dirty: bool,
}

impl Session {
    fn table_index(&mut self, name: &str) -> usize {
        if let Some(i) = self.tables.iter().position(|t| t.name == name) {
            return i;
        }
        // A table the index did not know (a version without index).
        self.tables.push(TableProgress {
            name: name.to_owned(),
            state: ExplorerTableStateDto::Pending,
            rows: 0,
            rows_expected: None,
            start: 0,
        });
        self.tables.len() - 1
    }

    fn progress(&self) -> ExplorerProgressDto {
        let tables_done = self
            .tables
            .iter()
            .filter(|t| t.state == ExplorerTableStateDto::Done)
            .count();
        ExplorerProgressDto {
            explorer_id: self.new.id.clone(),
            state: self.state,
            current_table: self.current.map(|i| self.tables[i].name.clone()),
            tables_done: u32::try_from(tables_done).unwrap_or(u32::MAX),
            tables_total: u32::try_from(self.tables.len()).unwrap_or(u32::MAX),
            rows_done: self.rows_done,
            bytes_done: self.bytes_done,
            bytes_total: self.bytes_total,
            tables: self
                .tables
                .iter()
                .map(|t| ExplorerTableProgressDto {
                    name: t.name.clone(),
                    state: t.state,
                    rows: t.rows,
                    rows_expected: t.rows_expected,
                })
                .collect(),
        }
    }
}

/// A snapshot of an explorer for the queries.
#[derive(Debug, Clone)]
pub struct SessionView {
    pub id: String,
    pub version: ExplorerVersionDto,
    pub options: ConvertOptions,
    pub opened_at: DateTime<Utc>,
    pub state: ExplorerStateDto,
    pub error: Option<String>,
    pub progress: ExplorerProgressDto,
    pub report: Option<ConversionReport>,
    pub db: Option<PathBuf>,
}

/// The registry of open explorers.
#[derive(Debug, Default)]
pub struct ExplorerSessions {
    inner: Mutex<HashMap<String, Session>>,
}

impl ExplorerSessions {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Session>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers a queued explorer.
    pub fn open(&self, new: NewSession) {
        let tables = new
            .expected
            .iter()
            .map(|(name, rows)| TableProgress {
                name: name.clone(),
                state: ExplorerTableStateDto::Pending,
                rows: 0,
                rows_expected: rows.map(|r| new.options.sample_rows.map_or(r, |s| r.min(s))),
                start: 0,
            })
            .collect();
        let id = new.id.clone();
        self.lock().insert(
            id,
            Session {
                new,
                state: ExplorerStateDto::Queued,
                error: None,
                tables,
                current: None,
                rows_done: 0,
                bytes_done: 0,
                bytes_total: None,
                report: None,
                db: None,
                queries: HashMap::new(),
                dirty: true,
            },
        );
    }

    /// Forgets an explorer (closed). Stops its running statements. Returns whether it existed.
    pub fn forget(&self, id: &str) -> bool {
        let Some(session) = self.lock().remove(id) else {
            return false;
        };
        for token in session.queries.values() {
            token.cancel();
        }
        true
    }

    #[must_use]
    pub fn contains(&self, id: &str) -> bool {
        self.lock().contains_key(id)
    }

    /// The conversion started: the SQL to read and where the database goes.
    pub fn start(&self, id: &str, bytes_total: Option<u64>, db: PathBuf) {
        if let Some(s) = self.lock().get_mut(id) {
            s.state = ExplorerStateDto::Preparing;
            s.bytes_total = bytes_total;
            s.db = Some(db);
            s.dirty = true;
        }
    }

    /// A progress sample of the converter (see `DumpConverter`).
    pub fn advance(&self, id: &str, transfer: &Transfer) {
        let mut all = self.lock();
        let Some(s) = all.get_mut(id) else {
            return;
        };
        s.bytes_done = transfer.bytes;
        s.rows_done = transfer.items;
        if let Some(name) = transfer.current_item.as_deref() {
            let same = s.current.is_some_and(|i| s.tables[i].name == name);
            if !same {
                if let Some(prev) = s.current {
                    let t = &mut s.tables[prev];
                    t.rows = transfer.items.saturating_sub(t.start);
                    t.state = ExplorerTableStateDto::Done;
                }
                let i = s.table_index(name);
                s.tables[i].start = transfer.items;
                s.tables[i].state = ExplorerTableStateDto::Converting;
                s.current = Some(i);
            }
        }
        if let Some(i) = s.current {
            let t = &mut s.tables[i];
            t.rows = transfer.items.saturating_sub(t.start);
        }
        s.dirty = true;
    }

    /// The database is ready: the report replaces the live progress.
    pub fn ready(&self, id: &str, report: ConversionReport) {
        let mut all = self.lock();
        let Some(s) = all.get_mut(id) else {
            return;
        };
        s.tables = report
            .tables
            .iter()
            .map(|t| TableProgress {
                name: t.name.clone(),
                state: ExplorerTableStateDto::Done,
                rows: t.rows,
                rows_expected: s
                    .tables
                    .iter()
                    .find(|p| p.name == t.name)
                    .and_then(|p| p.rows_expected),
                start: 0,
            })
            .collect();
        s.current = None;
        s.rows_done = report.tables.iter().map(|t| t.rows).sum();
        s.bytes_done = report.bytes_read;
        s.state = ExplorerStateDto::Ready;
        s.report = Some(report);
        s.dirty = true;
    }

    /// The conversion failed or was cancelled.
    pub fn end(&self, id: &str, state: ExplorerStateDto, error: Option<String>) {
        if let Some(s) = self.lock().get_mut(id) {
            s.state = state;
            s.error = error;
            s.current = None;
            s.db = None;
            s.dirty = true;
        }
    }

    #[must_use]
    pub fn view(&self, id: &str) -> Option<SessionView> {
        self.lock().get(id).map(|s| SessionView {
            id: s.new.id.clone(),
            version: s.new.version.clone(),
            options: s.new.options.clone(),
            opened_at: s.new.opened_at,
            state: s.state,
            error: s.error.clone(),
            progress: s.progress(),
            report: s.report.clone(),
            db: s.db.clone(),
        })
    }

    /// The database of a ready explorer.
    #[must_use]
    pub fn database(&self, id: &str) -> Option<(PathBuf, ConversionReport)> {
        let all = self.lock();
        let s = all.get(id)?;
        match (&s.db, &s.report) {
            (Some(db), Some(report)) if s.state == ExplorerStateDto::Ready => {
                Some((db.clone(), report.clone()))
            }
            _ => None,
        }
    }

    /// An open explorer of a version (not failed nor cancelled), to reuse it.
    #[must_use]
    pub fn of_version(&self, version_id: &str) -> Option<String> {
        self.lock()
            .values()
            .filter(|s| s.new.version.version_id == version_id)
            .filter(|s| {
                !matches!(
                    s.state,
                    ExplorerStateDto::Failed | ExplorerStateDto::Cancelled
                )
            })
            .max_by_key(|s| s.new.opened_at)
            .map(|s| s.new.id.clone())
    }

    /// Every open explorer.
    #[must_use]
    pub fn ids(&self) -> Vec<String> {
        self.lock().keys().cloned().collect()
    }

    /// The progress of the explorers that changed since the last call (the sampler).
    #[must_use]
    pub fn changed(&self) -> Vec<ExplorerProgressDto> {
        let mut all = self.lock();
        all.values_mut()
            .filter(|s| s.dirty)
            .map(|s| {
                s.dirty = false;
                s.progress()
            })
            .collect()
    }

    /// A statement starts: its "Detener" token (replaces a previous one with the same id).
    pub fn begin_query(&self, id: &str, query: &str) -> Option<CancellationToken> {
        let mut all = self.lock();
        let s = all.get_mut(id)?;
        let token = CancellationToken::new();
        if let Some(old) = s.queries.insert(query.to_owned(), token.clone()) {
            old.cancel();
        }
        Some(token)
    }

    pub fn end_query(&self, id: &str, query: &str) {
        if let Some(s) = self.lock().get_mut(id) {
            s.queries.remove(query);
        }
    }

    /// "Detener". `false` if the statement already ended.
    pub fn stop_query(&self, id: &str, query: &str) -> bool {
        self.lock()
            .get(id)
            .and_then(|s| s.queries.get(query))
            .map(CancellationToken::cancel)
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::DbEngine;

    fn version() -> ExplorerVersionDto {
        ExplorerVersionDto {
            version_id: "v1".into(),
            plan_id: "p".into(),
            plan_name: "shop".into(),
            server_id: "s".into(),
            server_name: "web-01".into(),
            database: Some("shop".into()),
            engine: DbEngine::Mysql,
            created_at: "2026-11-27T03:00:00Z".into(),
            dump_bytes: 100,
        }
    }

    fn transfer(bytes: u64, items: u64, table: &str) -> Transfer {
        Transfer {
            bytes,
            items,
            current_item: Some(table.into()),
        }
    }

    #[test]
    fn progress_by_table_follows_the_cumulative_rows() {
        let sessions = ExplorerSessions::new();
        sessions.open(NewSession {
            id: "e1".into(),
            version: version(),
            options: ConvertOptions {
                sample_rows: Some(50),
                ..ConvertOptions::default()
            },
            expected: vec![("a".into(), Some(10)), ("b".into(), Some(500))],
            opened_at: chrono::DateTime::UNIX_EPOCH,
        });
        assert_eq!(sessions.changed().len(), 1);
        assert!(sessions.changed().is_empty());
        sessions.start("e1", Some(100), PathBuf::from("/tmp/e1.sqlite"));
        sessions.advance("e1", &transfer(10, 0, "a"));
        sessions.advance("e1", &transfer(40, 10, "a"));
        sessions.advance("e1", &transfer(60, 10, "b"));
        sessions.advance("e1", &transfer(90, 35, "b"));
        let p = sessions.view("e1").unwrap().progress;
        assert_eq!(p.state, ExplorerStateDto::Preparing);
        assert_eq!(p.current_table.as_deref(), Some("b"));
        assert_eq!(p.tables_done, 1);
        assert_eq!(p.tables[0].rows, 10);
        assert_eq!(p.tables[1].rows, 25);
        // The sample caps what is expected.
        assert_eq!(p.tables[1].rows_expected, Some(50));
        assert_eq!(sessions.changed().len(), 1);
        // A query of a ready explorer can be stopped; a closed one stops its statements.
        let token = sessions.begin_query("e1", "q1").unwrap();
        assert!(sessions.stop_query("e1", "q1"));
        assert!(token.is_cancelled());
        let token = sessions.begin_query("e1", "q2").unwrap();
        assert!(sessions.forget("e1"));
        assert!(token.is_cancelled());
        assert!(!sessions.stop_query("e1", "q2"));
    }
}
