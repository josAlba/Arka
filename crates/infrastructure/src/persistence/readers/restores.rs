//! `RestoreReader` over `rm_restores` (the history of the Restore screen).

use arka_application::dto::RestoreSummaryDto;
use arka_application::ports::{PageRequest, RepoError, RestoreReader};
use arka_domain::shared::{RestoreId, ServerId};
use async_trait::async_trait;

use crate::persistence::Database;
use crate::persistence::codec::{db_err, from_json, uint};
use crate::persistence::model::restore::SummaryJson;
use crate::persistence::tx::read;

/// SQLite implementation of [`RestoreReader`].
#[derive(Debug, Clone)]
pub struct SqliteRestoreReader {
    db: Database,
}

impl SqliteRestoreReader {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

fn decode(rows: Vec<String>) -> Result<Vec<RestoreSummaryDto>, RepoError> {
    rows.iter()
        .map(|raw| from_json::<SummaryJson>(raw)?.into_dto())
        .collect()
}

#[async_trait]
impl RestoreReader for SqliteRestoreReader {
    async fn list(
        &self,
        server: Option<ServerId>,
        page: PageRequest,
    ) -> Result<(Vec<RestoreSummaryDto>, u64), RepoError> {
        let server = server.map(|s| s.to_string());
        let limit = i64::from(page.page_size.clamp(1, PageRequest::MAX_PAGE_SIZE));
        let offset = i64::from(page.page).saturating_mul(limit);
        let (rows, total) = read(&self.db, move |c| {
            Box::pin(async move {
                let filter = "(?1 IS NULL OR id IN
                     (SELECT restore_id FROM rm_restore_servers WHERE server_id = ?1))";
                let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                    "SELECT summary_json FROM rm_restores WHERE {filter}
                     ORDER BY created_at DESC, id DESC LIMIT ?2 OFFSET ?3"
                )))
                .bind(&server)
                .bind(limit)
                .bind(offset)
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)?;
                let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                    "SELECT COUNT(*) FROM rm_restores WHERE {filter}"
                )))
                .bind(&server)
                .fetch_one(&mut *c)
                .await
                .map_err(db_err)?;
                Ok((rows, total))
            })
        })
        .await?;
        Ok((decode(rows)?, uint(total)?))
    }

    async fn get(&self, id: RestoreId) -> Result<Option<RestoreSummaryDto>, RepoError> {
        let id = id.to_string();
        let row: Option<String> = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_scalar("SELECT summary_json FROM rm_restores WHERE id = ?")
                    .bind(&id)
                    .fetch_optional(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await?;
        Ok(decode(row.into_iter().collect())?.pop())
    }
}
