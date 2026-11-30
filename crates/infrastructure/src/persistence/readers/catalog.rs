//! `CatalogReader` over `rm_versions` (filters + pagination), plus the finished runs of the
//! heatmap (`runs` + the warnings of their versions).

use arka_application::dto::{
    DedupStatsDto, FinishedOutcomeDto, FinishedRunDto, Page, SourceKindDto, TriggerDto, VersionDto,
    VersionFormatDto, VersionStatusDto, timestamp,
};
use arka_application::ports::{
    CatalogReader, FinishedRunFilter, PageRequest, RepoError, VersionFilter,
};
use arka_application::storage::dto::{DestinationKindDto, VersionCopyDto};
use async_trait::async_trait;
use sqlx::{QueryBuilder, Sqlite};

use super::{like_pattern, page_of};
use crate::persistence::Database;
use crate::persistence::codec::{corrupt, db_err, from_json, parse_ts, ts, u32_of, uint};
use crate::persistence::model::execution::RunErrorJson;
use crate::persistence::tx::read;

#[derive(sqlx::FromRow)]
struct VersionRmRow {
    id: String,
    plan_id: String,
    run_id: Option<String>,
    plan_name: String,
    server_id: String,
    server_name: String,
    kind: String,
    created_at: String,
    file: String,
    original_size: i64,
    stored_size: i64,
    sha256: String,
    duration_ms: i64,
    contents: String,
    pinned: bool,
    status: String,
    deleted_reason: Option<String>,
    trigger: String,
    warnings: i64,
    copies_json: String,
    /// From `versions` (`'zip'` | `'dedup'`; absent for a row without its version).
    format: Option<String>,
    dedup_json: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopyJson {
    destination: String,
    role: String,
    state: String,
    stored_size: Option<i64>,
    stored_at: Option<String>,
    pending_since: Option<String>,
    message: Option<String>,
    /// Encrypted with `age` (SDD §16.1): `1`/`0` from SQLite.
    #[serde(default)]
    sealed: Option<i64>,
}

/// `id → (name, kind)` of every destination (removed ones included: history).
type DestinationNames = std::collections::HashMap<String, (String, String)>;

fn copies(raw: &str, names: &DestinationNames) -> Result<Vec<VersionCopyDto>, RepoError> {
    let list: Vec<CopyJson> = crate::persistence::codec::from_json(raw)?;
    list.into_iter()
        .map(|c| {
            let (name, kind) = names
                .get(&c.destination)
                .cloned()
                .unwrap_or_else(|| ("—".to_owned(), "thisMac".to_owned()));
            Ok(VersionCopyDto {
                destination_id: c.destination,
                destination_name: name,
                kind: arka_domain::storage::DestinationKind::parse(&kind)
                    .map_or(DestinationKindDto::ThisMac, Into::into),
                role: c.role,
                state: c.state,
                stored_bytes: c.stored_size.map(uint).transpose()?,
                stored_at: c
                    .stored_at
                    .as_deref()
                    .map(parse_ts)
                    .transpose()?
                    .map(timestamp),
                pending_since: c
                    .pending_since
                    .as_deref()
                    .map(parse_ts)
                    .transpose()?
                    .map(timestamp),
                message: c.message,
                encrypted: c.sealed.unwrap_or(0) != 0,
                local_path: None,
            })
        })
        .collect()
}

const fn status_str(s: VersionStatusDto) -> &'static str {
    match s {
        VersionStatusDto::Available => "available",
        VersionStatusDto::Missing => "missing",
        VersionStatusDto::Corrupt => "corrupt",
        VersionStatusDto::Deleted => "deleted",
    }
}

const fn kind_str(k: SourceKindDto) -> &'static str {
    match k {
        SourceKindDto::Database => "database",
        SourceKindDto::Files => "files",
    }
}

impl VersionRmRow {
    fn into_dto(self, names: &DestinationNames) -> Result<VersionDto, RepoError> {
        Ok(VersionDto {
            copies: copies(&self.copies_json, names)?,
            id: self.id,
            plan_id: self.plan_id,
            run_id: self.run_id.unwrap_or_default(),
            plan_name: self.plan_name,
            server_id: self.server_id,
            server_name: self.server_name,
            kind: match self.kind.as_str() {
                "database" => SourceKindDto::Database,
                "files" => SourceKindDto::Files,
                other => return Err(corrupt(format!("unknown kind '{other}'"))),
            },
            created_at: timestamp(parse_ts(&self.created_at)?),
            file: self.file,
            absolute_path: String::new(),
            original_size: uint(self.original_size)?,
            stored_size: uint(self.stored_size)?,
            sha256: self.sha256,
            duration_ms: uint(self.duration_ms)?,
            contents: self.contents,
            pinned: self.pinned,
            status: match self.status.as_str() {
                "available" => VersionStatusDto::Available,
                "missing" => VersionStatusDto::Missing,
                "corrupt" => VersionStatusDto::Corrupt,
                "deleted" => VersionStatusDto::Deleted,
                other => return Err(corrupt(format!("unknown status '{other}'"))),
            },
            deleted_reason: self.deleted_reason,
            trigger: match self.trigger.as_str() {
                "scheduled" => TriggerDto::Scheduled,
                "retry" => TriggerDto::Retry,
                _ => TriggerDto::Manual,
            },
            warnings: u32_of(self.warnings)?,
            drill: None,
            format: match self.format.as_deref() {
                Some("dedup") => VersionFormatDto::Dedup,
                _ => VersionFormatDto::Zip,
            },
            dedup: crate::persistence::model::dedup::dedup_from_db(self.dedup_json.as_deref())?
                .as_ref()
                .map(DedupStatsDto::from),
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<'_, Sqlite>, f: &VersionFilter) {
    qb.push(" WHERE 1 = 1");
    if let Some(plan) = f.plan_id {
        qb.push(" AND plan_id = ").push_bind(plan.to_string());
    }
    if let Some(server) = f.server_id {
        qb.push(" AND server_id = ").push_bind(server.to_string());
    }
    if let Some(servers) = &f.server_ids {
        if servers.is_empty() {
            qb.push(" AND 0");
        } else {
            qb.push(" AND server_id IN (");
            let mut list = qb.separated(", ");
            for id in servers {
                list.push_bind(id.to_string());
            }
            qb.push(")");
        }
    }
    if let Some(kind) = f.kind {
        qb.push(" AND kind = ").push_bind(kind_str(kind));
    }
    if !f.statuses.is_empty() {
        qb.push(" AND status IN (");
        let mut list = qb.separated(", ");
        for s in &f.statuses {
            list.push_bind(status_str(*s));
        }
        qb.push(")");
    }
    if let Some(from) = f.from {
        qb.push(" AND created_at >= ").push_bind(ts(from));
    }
    if let Some(to) = f.to {
        qb.push(" AND created_at <= ").push_bind(ts(to));
    }
    if f.pinned_only {
        qb.push(" AND pinned = 1");
    }
    if let Some(search) = &f.search {
        let pattern = like_pattern(search);
        qb.push(" AND (plan_name LIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\' OR server_name LIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\' OR file LIKE ")
            .push_bind(pattern)
            .push(" ESCAPE '\\')");
    }
}

/// SQLite implementation of [`CatalogReader`]. Newest first; `absolute_path` is left empty
/// (the query handler fills it from the repository root).
#[derive(Debug, Clone)]
pub struct SqliteCatalogReader {
    db: Database,
}

impl SqliteCatalogReader {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

#[async_trait]
impl CatalogReader for SqliteCatalogReader {
    async fn list_versions(
        &self,
        filter: &VersionFilter,
        page: PageRequest,
    ) -> Result<Page<VersionDto>, RepoError> {
        let filter = filter.clone();
        let (total, rows, names, drills) = read(&self.db, move |c| {
            Box::pin(async move {
                let mut count = QueryBuilder::<Sqlite>::new("SELECT COUNT(*) FROM rm_versions");
                push_filters(&mut count, &filter);
                let total: i64 = count
                    .build_query_scalar()
                    .fetch_one(&mut *c)
                    .await
                    .map_err(db_err)?;
                let mut select = QueryBuilder::<Sqlite>::new(
                    "SELECT id, plan_id, run_id, plan_name, server_id, server_name, kind, created_at,
                            file, original_size, stored_size, sha256, duration_ms, contents,
                            pinned, status, deleted_reason, trigger, warnings, copies_json,
                            (SELECT v.format FROM versions v WHERE v.id = rm_versions.id) AS format,
                            (SELECT v.dedup_json FROM versions v WHERE v.id = rm_versions.id)
                                AS dedup_json
                     FROM rm_versions",
                );
                push_filters(&mut select, &filter);
                select
                    .push(" ORDER BY created_at DESC, id DESC LIMIT ")
                    .push_bind(i64::from(page.page_size))
                    .push(" OFFSET ")
                    .push_bind(i64::try_from(page.offset()).unwrap_or(i64::MAX));
                let rows = select
                    .build_query_as::<VersionRmRow>()
                    .fetch_all(&mut *c)
                    .await
                    .map_err(db_err)?;
                let names: Vec<(String, String, String)> =
                    sqlx::query_as("SELECT id, name, kind FROM destinations")
                        .fetch_all(&mut *c)
                        .await
                        .map_err(db_err)?;
                // the last restore drill of each version of the page.
                let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
                let drills = crate::drill::latest_by_version(c, &ids).await?;
                Ok((total, rows, names, drills))
            })
        })
        .await?;
        let names: DestinationNames = names
            .into_iter()
            .map(|(id, name, kind)| (id, (name, kind)))
            .collect();
        let mut drills = drills;
        Ok(page_of(
            rows.into_iter()
                .map(|r| {
                    let drill = drills.remove(&r.id);
                    r.into_dto(&names).map(|mut v| {
                        v.drill = drill;
                        v
                    })
                })
                .collect::<Result<_, _>>()?,
            total,
            page,
        ))
    }

    async fn finished_runs(
        &self,
        filter: &FinishedRunFilter,
    ) -> Result<Vec<FinishedRunDto>, RepoError> {
        let filter = filter.clone();
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                let mut q = QueryBuilder::<Sqlite>::new(
                    "SELECT r.id, r.plan_id, r.server_id, r.state, r.started_at, r.finished_at,
                            COALESCE((SELECT MAX(v.warnings) FROM versions v
                                      WHERE v.run_id = r.id), 0) AS warnings,
                            r.error_json
                     FROM runs r
                     WHERE r.state IN ('succeeded', 'failed', 'cancelled')
                       AND r.finished_at IS NOT NULL AND r.finished_at >= ",
                );
                q.push_bind(ts(filter.from));
                if !filter.server_ids.is_empty() {
                    q.push(" AND r.server_id IN (");
                    let mut ids = q.separated(", ");
                    for id in &filter.server_ids {
                        ids.push_bind(id.to_string());
                    }
                    q.push(")");
                }
                if !filter.plan_ids.is_empty() {
                    q.push(" AND r.plan_id IN (");
                    let mut ids = q.separated(", ");
                    for id in &filter.plan_ids {
                        ids.push_bind(id.to_string());
                    }
                    q.push(")");
                }
                q.push(" ORDER BY r.finished_at, r.id");
                q.build_query_as::<FinishedRunRow>()
                    .fetch_all(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await?;
        rows.into_iter()
            .map(|r| {
                let outcome = match r.state.as_str() {
                    "succeeded" if r.warnings > 0 => FinishedOutcomeDto::Warnings,
                    "succeeded" => FinishedOutcomeDto::Succeeded,
                    "failed" => FinishedOutcomeDto::Failed,
                    "cancelled" => FinishedOutcomeDto::Cancelled,
                    other => return Err(corrupt(format!("unknown run state '{other}'"))),
                };
                let ended = parse_ts(&r.finished_at)?;
                let started = r.started_at.as_deref().map(parse_ts).transpose()?;
                let duration_ms = started.map_or(0, |s| {
                    u64::try_from((ended - s).num_milliseconds().max(0)).unwrap_or(0)
                });
                let error = r
                    .error_json
                    .as_deref()
                    .map(from_json::<RunErrorJson>)
                    .transpose()?
                    .map(|e| e.message);
                Ok(FinishedRunDto {
                    run_id: r.id,
                    plan_id: r.plan_id,
                    server_id: r.server_id,
                    started_at: started.map(timestamp),
                    ended_at: timestamp(ended),
                    duration_ms,
                    outcome,
                    error,
                })
            })
            .collect()
    }
}

/// A row of `finished_runs`.
#[derive(sqlx::FromRow)]
struct FinishedRunRow {
    id: String,
    plan_id: String,
    server_id: String,
    state: String,
    started_at: Option<String>,
    finished_at: String,
    warnings: i64,
    error_json: Option<String>,
}
