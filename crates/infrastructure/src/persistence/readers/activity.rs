//! `ActivityReader` over `activity` (filters + keyset pagination by `(ts, id)`).

use arka_application::dto::{ActivityCursor, ActivityDto, ActivityPage, timestamp};
use arka_application::ports::{ActivityFilter, ActivityPageRequest, ActivityReader, RepoError};
use async_trait::async_trait;
use sqlx::{QueryBuilder, Sqlite};

use super::like_pattern;
use crate::persistence::Database;
use crate::persistence::codec::{corrupt, db_err, parse_ts, ts, uint};
use crate::persistence::projections::messages::{category_of, category_str, level_int, level_of};
use crate::persistence::tx::read;

#[derive(sqlx::FromRow)]
struct ActivityRow {
    id: i64,
    ts: String,
    category: String,
    level: i64,
    server_id: Option<String>,
    plan_id: Option<String>,
    run_id: Option<String>,
    version_id: Option<String>,
    message: String,
}

impl ActivityRow {
    fn into_dto(self) -> Result<ActivityDto, RepoError> {
        Ok(ActivityDto {
            id: uint(self.id)?,
            ts: timestamp(parse_ts(&self.ts)?),
            category: category_of(&self.category)
                .ok_or_else(|| corrupt(format!("unknown category '{}'", self.category)))?,
            level: level_of(self.level)
                .ok_or_else(|| corrupt(format!("unknown level {}", self.level)))?,
            server_id: self.server_id,
            plan_id: self.plan_id,
            run_id: self.run_id,
            version_id: self.version_id,
            message: self.message,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<'_, Sqlite>, f: &ActivityFilter) {
    qb.push(" WHERE 1 = 1");
    if !f.categories.is_empty() {
        qb.push(" AND category IN (");
        let mut list = qb.separated(", ");
        for c in &f.categories {
            list.push_bind(category_str(*c));
        }
        qb.push(")");
    }
    if let Some(level) = f.min_level {
        qb.push(" AND level >= ").push_bind(level_int(level));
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
    if let Some(plan) = f.plan_id {
        qb.push(" AND plan_id = ").push_bind(plan.to_string());
    }
    if let Some(run) = f.run_id {
        qb.push(" AND run_id = ").push_bind(run.to_string());
    }
    if let Some(from) = f.from {
        qb.push(" AND ts >= ").push_bind(ts(from));
    }
    if let Some(to) = f.to {
        qb.push(" AND ts <= ").push_bind(ts(to));
    }
    if let Some(search) = &f.search {
        qb.push(" AND message LIKE ")
            .push_bind(like_pattern(search))
            .push(" ESCAPE '\\'");
    }
}

/// SQLite implementation of [`ActivityReader`]. Newest first.
#[derive(Debug, Clone)]
pub struct SqliteActivityReader {
    db: Database,
}

impl SqliteActivityReader {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

#[async_trait]
impl ActivityReader for SqliteActivityReader {
    async fn list_activity(
        &self,
        filter: &ActivityFilter,
        page: ActivityPageRequest,
    ) -> Result<ActivityPage, RepoError> {
        let filter = filter.clone();
        let limit = i64::from(page.limit.clamp(1, ActivityPageRequest::MAX_PAGE_SIZE));
        let cursor = page.cursor.clone();
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                let mut select = QueryBuilder::<Sqlite>::new(
                    "SELECT id, ts, category, level, server_id, plan_id, run_id, version_id,
                            message
                     FROM activity",
                );
                push_filters(&mut select, &filter);
                if let Some(cursor) = cursor {
                    // `ActivityDto.ts` has second precision: compare and order by the same
                    // second so a duplicate timestamp still breaks ties by id without gaps.
                    let second = cursor
                        .ts
                        .get(..19)
                        .map_or_else(|| cursor.ts.clone(), std::borrow::ToOwned::to_owned);
                    select
                        .push(" AND (substr(ts, 1, 19) < ")
                        .push_bind(second.clone())
                        .push(" OR (substr(ts, 1, 19) = ")
                        .push_bind(second)
                        .push(" AND id < ")
                        .push_bind(i64::try_from(cursor.id).unwrap_or(i64::MAX))
                        .push("))");
                }
                select
                    .push(" ORDER BY substr(ts, 1, 19) DESC, id DESC LIMIT ")
                    .push_bind(limit.saturating_add(1));
                select
                    .build_query_as::<ActivityRow>()
                    .fetch_all(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await?;
        let mut rows = rows;
        let has_more = rows.len() > usize::try_from(limit).unwrap_or(usize::MAX);
        if has_more {
            rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        }
        let next_cursor = if has_more {
            rows.last()
                .map(|row| {
                    Ok(ActivityCursor {
                        ts: timestamp(parse_ts(&row.ts)?),
                        id: uint(row.id)?,
                    })
                })
                .transpose()?
        } else {
            None
        };
        Ok(ActivityPage {
            items: rows
                .into_iter()
                .map(ActivityRow::into_dto)
                .collect::<Result<_, _>>()?,
            has_more,
            next_cursor,
        })
    }
}
