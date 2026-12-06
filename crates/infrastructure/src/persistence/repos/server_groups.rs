//! `ServerGroupRepository` over the `server_groups` table.

use arka_application::ports::{RepoError, ServerGroupRepository, Versioned};
use arka_domain::inventory::{ServerGroup, ServerGroupName, ServerGroupParts};
use arka_domain::shared::ServerGroupId;
use arka_time::Timestamp;
use async_trait::async_trait;

use super::outbox::{encode_all, insert_events};
use crate::persistence::Database;
use crate::persistence::codec::{
    conflict_or_backend, db_err, int, name_key, parse, ts, u32_of, uint, valid,
};
use crate::persistence::model::appearance::{appearance_from_db, color_to_db, icon_to_db};
use crate::persistence::tx::{read, write};

const COLUMNS: &str = "id, name, color, icon, position, version";

#[derive(sqlx::FromRow)]
struct GroupRow {
    id: String,
    name: String,
    color: Option<String>,
    icon: Option<String>,
    position: i64,
    version: i64,
}

impl GroupRow {
    fn into_domain(self) -> Result<ServerGroup, RepoError> {
        Ok(ServerGroup::restore(ServerGroupParts {
            id: parse(&self.id)?,
            name: valid(ServerGroupName::new(self.name))?,
            appearance: appearance_from_db(self.color.as_deref(), self.icon.as_deref())?,
            position: u32_of(self.position)?,
            version: uint(self.version)?,
        }))
    }
}

/// SQLite implementation of [`ServerGroupRepository`].
#[derive(Debug, Clone)]
pub struct SqliteServerGroupRepository {
    db: Database,
}

impl SqliteServerGroupRepository {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    async fn query(
        &self,
        sql: String,
        bind: Option<String>,
    ) -> Result<Vec<ServerGroup>, RepoError> {
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                let mut q = sqlx::query_as::<_, GroupRow>(sqlx::AssertSqlSafe((sql).as_str()));
                if let Some(value) = bind {
                    q = q.bind(value);
                }
                q.fetch_all(&mut *c).await.map_err(db_err)
            })
        })
        .await?;
        rows.into_iter().map(GroupRow::into_domain).collect()
    }
}

#[async_trait]
impl ServerGroupRepository for SqliteServerGroupRepository {
    async fn get(&self, id: ServerGroupId) -> Result<Option<ServerGroup>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM server_groups WHERE id = ?");
        Ok(self.query(sql, Some(id.to_string())).await?.pop())
    }

    async fn find_by_name(&self, name: &ServerGroupName) -> Result<Option<ServerGroup>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM server_groups WHERE name_key = ?");
        Ok(self.query(sql, Some(name_key(name.as_str()))).await?.pop())
    }

    async fn list(&self) -> Result<Vec<ServerGroup>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM server_groups ORDER BY position, id");
        self.query(sql, None).await
    }

    async fn save(&self, group: &mut ServerGroup) -> Result<(), RepoError> {
        let events = encode_all(&group.pull_events())?;
        let expected = group.version();
        let next = int(expected + 1)?;
        let current = int(expected)?;
        let id = group.id().to_string();
        let name = group.name().as_str().to_owned();
        let key = name_key(&name);
        let color = color_to_db(group.appearance().color);
        let icon = icon_to_db(group.appearance().icon);
        let position = i64::from(group.position());
        let now = ts(Timestamp::now());
        write(&self.db, move |c| {
            Box::pin(async move {
                if current == 0 {
                    sqlx::query(
                        "INSERT INTO server_groups (id, name, name_key, color, icon, position,
                                                    created_at, updated_at, version)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&id)
                    .bind(&name)
                    .bind(&key)
                    .bind(&color)
                    .bind(&icon)
                    .bind(position)
                    .bind(&now)
                    .bind(&now)
                    .bind(next)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "server_group", &id))?;
                } else {
                    let done = sqlx::query(
                        "UPDATE server_groups SET name = ?, name_key = ?, color = ?, icon = ?,
                                position = ?, updated_at = ?, version = ?
                         WHERE id = ? AND version = ?",
                    )
                    .bind(&name)
                    .bind(&key)
                    .bind(&color)
                    .bind(&icon)
                    .bind(position)
                    .bind(&now)
                    .bind(next)
                    .bind(&id)
                    .bind(current)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "server_group", &id))?;
                    if done.rows_affected() == 0 {
                        return Err(RepoError::Conflict {
                            entity: "server_group",
                            id,
                        });
                    }
                }
                insert_events(c, &events).await
            })
        })
        .await?;
        *group = group.clone().with_version(expected + 1);
        Ok(())
    }

    async fn delete(&self, group: &mut ServerGroup) -> Result<(), RepoError> {
        let events = encode_all(&group.pull_events())?;
        let id = group.id().to_string();
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query("DELETE FROM server_groups WHERE id = ?")
                    .bind(&id)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "server_group", &id))?;
                insert_events(c, &events).await
            })
        })
        .await
    }
}
