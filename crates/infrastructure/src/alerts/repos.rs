//! SQLite adapters of the notification centre: `alerts` (write side) and `rm_alerts` (reader).

use std::collections::BTreeMap;

use arka_application::ops::alerts::ports::{
    AlertCounts, AlertFilter, AlertReader, AlertRepository, AlertRow,
};
use arka_application::ports::{PageRequest, RepoError};
use arka_domain::ops::{Alert, AlertKind, AlertParts, AlertState, AlertSubject};
use arka_domain::shared::AlertId;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::model::SubjectJson;
use crate::persistence::Database;
use crate::persistence::codec::{
    conflict_or_backend, db_err, from_json, int, parse, parse_opt_ts, parse_ts, to_json, ts,
    u32_of, uint,
};
use crate::persistence::repos::outbox::{encode_all, insert_events};
use crate::persistence::tx::{read, write};

const COLUMNS: &str = "id, kind, severity, subject_json, params_json, first_at, last_at, count,
    state, resolved_at, resolved_by, read_at, version";

#[derive(sqlx::FromRow)]
struct AlertDbRow {
    id: String,
    kind: String,
    severity: String,
    subject_json: String,
    params_json: String,
    first_at: String,
    last_at: String,
    count: i64,
    state: String,
    resolved_at: Option<String>,
    resolved_by: Option<String>,
    read_at: Option<String>,
    version: i64,
}

fn resolved_state(
    state: &str,
    at: Option<&str>,
    by: Option<&str>,
) -> Result<AlertState, RepoError> {
    Ok(match (state, at, by) {
        ("resolved", Some(at), Some(by)) => AlertState::Resolved {
            at: parse_ts(at)?,
            by: parse(by)?,
        },
        ("open", _, _) => AlertState::Open,
        (other, _, _) => {
            return Err(crate::persistence::codec::corrupt(format!(
                "alert state {other}"
            )));
        }
    })
}

impl AlertDbRow {
    fn into_domain(self) -> Result<Alert, RepoError> {
        Ok(Alert::restore(AlertParts {
            id: parse(&self.id)?,
            kind: parse(&self.kind)?,
            severity: parse(&self.severity)?,
            subject: from_json::<SubjectJson>(&self.subject_json)?.into_domain()?,
            params: from_json(&self.params_json)?,
            first_at: parse_ts(&self.first_at)?,
            last_at: parse_ts(&self.last_at)?,
            count: u32_of(self.count)?,
            state: resolved_state(
                &self.state,
                self.resolved_at.as_deref(),
                self.resolved_by.as_deref(),
            )?,
            read_at: parse_opt_ts(self.read_at.as_deref())?,
            version: uint(self.version)?,
        }))
    }
}

/// SQLite implementation of [`AlertRepository`].
#[derive(Debug, Clone)]
pub struct SqliteAlertRepository {
    db: Database,
}

impl SqliteAlertRepository {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    async fn query(
        &self,
        filter: &'static str,
        binds: Vec<String>,
    ) -> Result<Vec<Alert>, RepoError> {
        read(&self.db, move |c| {
            Box::pin(async move {
                let sql = format!("SELECT {COLUMNS} FROM alerts WHERE {filter} ORDER BY last_at");
                let mut q = sqlx::query_as::<_, AlertDbRow>(sqlx::AssertSqlSafe((sql).as_str()));
                for b in &binds {
                    q = q.bind(b);
                }
                q.fetch_all(&mut *c)
                    .await
                    .map_err(db_err)?
                    .into_iter()
                    .map(AlertDbRow::into_domain)
                    .collect()
            })
        })
        .await
    }
}

fn restored(a: &Alert, version: u64) -> Alert {
    Alert::restore(AlertParts {
        id: a.id(),
        kind: a.kind(),
        severity: a.severity(),
        subject: a.subject().clone(),
        params: a.params().clone(),
        first_at: a.first_at(),
        last_at: a.last_at(),
        count: a.count(),
        state: a.state(),
        read_at: a.read_at(),
        version,
    })
}

#[async_trait]
impl AlertRepository for SqliteAlertRepository {
    async fn get(&self, id: AlertId) -> Result<Option<Alert>, RepoError> {
        Ok(self
            .query("id = ?", vec![id.to_string()])
            .await?
            .into_iter()
            .next())
    }

    async fn find_open(
        &self,
        kind: AlertKind,
        subject: &AlertSubject,
    ) -> Result<Option<Alert>, RepoError> {
        Ok(self
            .query(
                "kind = ? AND subject_kind = ? AND subject_id = ? AND state = 'open'",
                vec![
                    kind.as_str().to_owned(),
                    subject.kind().to_owned(),
                    subject.key(),
                ],
            )
            .await?
            .into_iter()
            .next())
    }

    async fn list_open(&self) -> Result<Vec<Alert>, RepoError> {
        self.query("state = 'open'", Vec::new()).await
    }

    async fn list_unread(&self) -> Result<Vec<Alert>, RepoError> {
        self.query("read_at IS NULL", Vec::new()).await
    }

    async fn resolved(&self, before: Option<DateTime<Utc>>) -> Result<Vec<AlertId>, RepoError> {
        let alerts = match before {
            Some(before) => {
                self.query("state = 'resolved' AND resolved_at < ?", vec![ts(before)])
                    .await?
            }
            None => self.query("state = 'resolved'", Vec::new()).await?,
        };
        Ok(alerts.iter().map(Alert::id).collect())
    }

    async fn save(&self, alert: &mut Alert) -> Result<(), RepoError> {
        let events = encode_all(&alert.pull_events())?;
        let expected = alert.version();
        let current = int(expected)?;
        let next = int(expected + 1)?;
        let id = alert.id().to_string();
        let kind = alert.kind().as_str();
        let severity = alert.severity().as_str();
        let subject_kind = alert.subject().kind();
        let subject_id = alert.subject().key();
        let subject = to_json(&SubjectJson::from(alert.subject()))?;
        let title_key = alert.kind().title_key();
        let params = to_json(alert.params())?;
        let (first_at, last_at) = (ts(alert.first_at()), ts(alert.last_at()));
        let count = i64::from(alert.count());
        let (state, resolved_at, resolved_by) = match alert.state() {
            AlertState::Open => ("open", None, None),
            AlertState::Resolved { at, by } => ("resolved", Some(ts(at)), Some(by.as_str())),
        };
        let read_at = alert.read_at().map(ts);
        write(&self.db, move |c| {
            Box::pin(async move {
                let done = if current == 0 {
                    sqlx::query(
                        "INSERT INTO alerts (id, kind, severity, subject_kind, subject_id,
                            subject_json, title_key, params_json, first_at, last_at, count, state,
                            resolved_at, resolved_by, read_at, version)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&id)
                    .bind(kind)
                    .bind(severity)
                    .bind(subject_kind)
                    .bind(&subject_id)
                    .bind(&subject)
                    .bind(&title_key)
                    .bind(&params)
                    .bind(&first_at)
                    .bind(&last_at)
                    .bind(count)
                    .bind(state)
                    .bind(&resolved_at)
                    .bind(resolved_by)
                    .bind(&read_at)
                    .bind(next)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "alert", &id))?
                } else {
                    sqlx::query(
                        "UPDATE alerts SET severity = ?, params_json = ?, last_at = ?, count = ?,
                            state = ?, resolved_at = ?, resolved_by = ?, read_at = ?, version = ?
                         WHERE id = ? AND version = ?",
                    )
                    .bind(severity)
                    .bind(&params)
                    .bind(&last_at)
                    .bind(count)
                    .bind(state)
                    .bind(&resolved_at)
                    .bind(resolved_by)
                    .bind(&read_at)
                    .bind(next)
                    .bind(&id)
                    .bind(current)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?
                };
                if done.rows_affected() == 0 {
                    return Err(RepoError::Conflict {
                        entity: "alert",
                        id,
                    });
                }
                insert_events(c, &events).await
            })
        })
        .await?;
        *alert = restored(alert, expected + 1);
        Ok(())
    }

    async fn remove(&self, ids: &[AlertId]) -> Result<(), RepoError> {
        let ids: Vec<String> = ids.iter().map(ToString::to_string).collect();
        write(&self.db, move |c| {
            Box::pin(async move {
                for id in &ids {
                    sqlx::query("DELETE FROM alerts WHERE id = ? AND state = 'resolved'")
                        .bind(id)
                        .execute(&mut *c)
                        .await
                        .map_err(db_err)?;
                }
                Ok(())
            })
        })
        .await
    }
}

#[derive(sqlx::FromRow)]
struct ReadRow {
    id: String,
    kind: String,
    severity: String,
    subject_kind: String,
    subject_id: String,
    server_id: Option<String>,
    plan_id: Option<String>,
    destination_id: Option<String>,
    params_json: String,
    first_at: String,
    last_at: String,
    count: i64,
    state: String,
    resolved_at: Option<String>,
    resolved_by: Option<String>,
    read_at: Option<String>,
}

impl ReadRow {
    fn into_row(self) -> Result<AlertRow, RepoError> {
        let resolved = match resolved_state(
            &self.state,
            self.resolved_at.as_deref(),
            self.resolved_by.as_deref(),
        )? {
            AlertState::Open => None,
            AlertState::Resolved { at, by } => Some((at, by)),
        };
        Ok(AlertRow {
            id: parse(&self.id)?,
            kind: parse(&self.kind)?,
            severity: parse(&self.severity)?,
            subject_kind: self.subject_kind,
            subject_id: self.subject_id,
            server_id: self.server_id.as_deref().map(parse).transpose()?,
            plan_id: self.plan_id.as_deref().map(parse).transpose()?,
            destination_id: self.destination_id.as_deref().map(parse).transpose()?,
            params: from_json::<BTreeMap<String, String>>(&self.params_json)?,
            first_at: parse_ts(&self.first_at)?,
            last_at: parse_ts(&self.last_at)?,
            count: u32_of(self.count)?,
            resolved,
            read_at: parse_opt_ts(self.read_at.as_deref())?,
        })
    }
}

/// SQLite implementation of [`AlertReader`] over `rm_alerts`.
#[derive(Debug, Clone)]
pub struct SqliteAlertReader {
    db: Database,
}

impl SqliteAlertReader {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

/// The `WHERE` of a filter and its values.
fn where_clause(filter: &AlertFilter) -> (String, Vec<String>) {
    let mut parts: Vec<String> = Vec::new();
    let mut binds: Vec<String> = Vec::new();
    if filter.open_only {
        parts.push("state = 'open'".into());
    }
    if filter.unread_only {
        parts.push("read_at IS NULL".into());
    }
    let mut any_of = |column: &str, values: Vec<String>, parts: &mut Vec<String>| {
        if values.is_empty() {
            return;
        }
        parts.push(format!(
            "{column} IN ({})",
            vec!["?"; values.len()].join(", ")
        ));
        binds.extend(values);
    };
    any_of(
        "kind",
        filter.kinds.iter().map(|k| k.as_str().to_owned()).collect(),
        &mut parts,
    );
    any_of(
        "severity",
        filter
            .severities
            .iter()
            .map(|s| s.as_str().to_owned())
            .collect(),
        &mut parts,
    );
    if let Some(ids) = &filter.server_ids {
        if ids.is_empty() {
            parts.push("0".into());
        } else {
            any_of(
                "server_id",
                ids.iter().map(ToString::to_string).collect(),
                &mut parts,
            );
        }
    }
    if let Some(id) = filter.server_id {
        parts.push("server_id = ?".into());
        binds.push(id.to_string());
    }
    if let Some(id) = filter.plan_id {
        parts.push("plan_id = ?".into());
        binds.push(id.to_string());
    }
    if let Some(id) = filter.destination_id {
        parts.push("destination_id = ?".into());
        binds.push(id.to_string());
    }
    if let Some(q) = &filter.search {
        parts.push("search_text LIKE ? ESCAPE '\\'".into());
        let escaped = q
            .to_lowercase()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        binds.push(format!("%{escaped}%"));
    }
    if let Some(after) = filter.resolved_after {
        parts.push("(state = 'open' OR resolved_at >= ?)".into());
        binds.push(ts(after));
    }
    let clause = if parts.is_empty() {
        "1".to_owned()
    } else {
        parts.join(" AND ")
    };
    (clause, binds)
}

#[async_trait]
impl AlertReader for SqliteAlertReader {
    async fn list(
        &self,
        filter: &AlertFilter,
        page: PageRequest,
    ) -> Result<(Vec<AlertRow>, u64), RepoError> {
        let (clause, binds) = where_clause(filter);
        let limit = i64::from(page.page_size);
        let offset = int(page.offset())?;
        read(&self.db, move |c| {
            Box::pin(async move {
                let count_sql = format!("SELECT COUNT(*) FROM rm_alerts WHERE {clause}");
                let mut q = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe((count_sql).as_str()));
                for b in &binds {
                    q = q.bind(b);
                }
                let total = uint(q.fetch_one(&mut *c).await.map_err(db_err)?)?;
                let sql = format!(
                    "SELECT id, kind, severity, subject_kind, subject_id, server_id, plan_id,
                        destination_id, params_json, first_at, last_at, count, state, resolved_at,
                        resolved_by, read_at
                     FROM rm_alerts WHERE {clause}
                     ORDER BY last_at DESC, id DESC LIMIT ? OFFSET ?"
                );
                let mut q = sqlx::query_as::<_, ReadRow>(sqlx::AssertSqlSafe((sql).as_str()));
                for b in &binds {
                    q = q.bind(b);
                }
                let rows = q
                    .bind(limit)
                    .bind(offset)
                    .fetch_all(&mut *c)
                    .await
                    .map_err(db_err)?
                    .into_iter()
                    .map(ReadRow::into_row)
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((rows, total))
            })
        })
        .await
    }

    async fn counts(&self, resolved_after: DateTime<Utc>) -> Result<AlertCounts, RepoError> {
        let after = ts(resolved_after);
        read(&self.db, move |c| {
            Box::pin(async move {
                let row: (i64, i64, i64, i64, i64) = sqlx::query_as(
                    "SELECT
                        COALESCE(SUM(read_at IS NULL), 0),
                        COALESCE(SUM(read_at IS NULL AND severity = 'critical'), 0),
                        COALESCE(SUM(state = 'open'), 0),
                        COALESCE(SUM(state = 'open' AND severity = 'critical'), 0),
                        COALESCE(SUM(state = 'open' AND severity = 'warning'), 0)
                     FROM rm_alerts WHERE state = 'open' OR resolved_at >= ?",
                )
                .bind(&after)
                .fetch_one(&mut *c)
                .await
                .map_err(db_err)?;
                Ok(AlertCounts {
                    unread: uint(row.0)?,
                    unread_critical: uint(row.1)?,
                    open: uint(row.2)?,
                    open_critical: uint(row.3)?,
                    open_warning: uint(row.4)?,
                })
            })
        })
        .await
    }
}
