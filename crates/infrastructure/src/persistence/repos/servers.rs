//! `ServerRepository` over the `servers` table.

use arka_application::ports::{RepoError, ServerRepository, Versioned};
use arka_domain::inventory::{Host, Server, ServerName, ServerParts, Tag};
use arka_domain::shared::ServerId;
use arka_time::Timestamp;
use async_trait::async_trait;

use super::outbox::{encode_all, insert_events};
use crate::persistence::Database;
use crate::persistence::codec::{
    conflict_or_backend, db_err, int, json_err, name_key, parse, ts, uint, valid,
};
use crate::persistence::model::appearance::{appearance_from_db, color_to_db, icon_to_db};
use crate::persistence::model::dedup::{server_bandwidth_from_db, server_bandwidth_to_db};
use crate::persistence::model::enums;
use crate::persistence::model::inventory::AccessJson;
use crate::persistence::tx::{read, write};

const COLUMNS: &str = "id, name, host, accesses_json, tags_json, group_id, color, icon, bandwidth_json, health, version";

#[derive(sqlx::FromRow)]
struct ServerRow {
    id: String,
    name: String,
    host: String,
    accesses_json: String,
    tags_json: String,
    group_id: Option<String>,
    color: Option<String>,
    icon: Option<String>,
    bandwidth_json: Option<String>,
    health: String,
    version: i64,
}

impl ServerRow {
    fn into_domain(self) -> Result<Server, RepoError> {
        let accesses: Vec<AccessJson> =
            serde_json::from_str(&self.accesses_json).map_err(json_err)?;
        let tags: Vec<String> = serde_json::from_str(&self.tags_json).map_err(json_err)?;
        Ok(Server::restore(ServerParts {
            id: parse(&self.id)?,
            name: valid(ServerName::new(self.name))?,
            host: valid(Host::parse(&self.host))?,
            accesses: accesses
                .into_iter()
                .map(AccessJson::into_domain)
                .collect::<Result<_, _>>()?,
            tags: tags
                .into_iter()
                .map(|t| valid(Tag::new(t)))
                .collect::<Result<_, _>>()?,
            group: self.group_id.as_deref().map(parse).transpose()?,
            appearance: appearance_from_db(self.color.as_deref(), self.icon.as_deref())?,
            bandwidth: server_bandwidth_from_db(self.bandwidth_json.as_deref())?,
            health: enums::server_health(&self.health)?,
            version: uint(self.version)?,
        }))
    }
}

/// What `save` writes.
struct ServerRecord {
    id: String,
    name: String,
    name_key: String,
    host: String,
    accesses_json: String,
    tags_json: String,
    group_id: Option<String>,
    color: Option<String>,
    icon: Option<String>,
    bandwidth_json: Option<String>,
    health: &'static str,
}

impl ServerRecord {
    fn of(server: &Server) -> Result<Self, RepoError> {
        let accesses: Vec<AccessJson> = server.accesses().iter().map(Into::into).collect();
        let tags: Vec<&str> = server.tags().iter().map(Tag::as_str).collect();
        Ok(Self {
            id: server.id().to_string(),
            name: server.name().as_str().to_owned(),
            name_key: name_key(server.name().as_str()),
            host: server.host().to_string(),
            accesses_json: serde_json::to_string(&accesses).map_err(json_err)?,
            tags_json: serde_json::to_string(&tags).map_err(json_err)?,
            group_id: server.group().map(|g| g.to_string()),
            color: color_to_db(server.appearance().color),
            icon: icon_to_db(server.appearance().icon),
            bandwidth_json: server_bandwidth_to_db(server.bandwidth())?,
            health: server.health().as_str(),
        })
    }
}

/// SQLite implementation of [`ServerRepository`].
#[derive(Debug, Clone)]
pub struct SqliteServerRepository {
    db: Database,
}

impl SqliteServerRepository {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    async fn query(&self, sql: String, bind: Option<String>) -> Result<Vec<Server>, RepoError> {
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                let mut q = sqlx::query_as::<_, ServerRow>(sqlx::AssertSqlSafe((sql).as_str()));
                if let Some(value) = bind {
                    q = q.bind(value);
                }
                q.fetch_all(&mut *c).await.map_err(db_err)
            })
        })
        .await?;
        rows.into_iter().map(ServerRow::into_domain).collect()
    }
}

#[async_trait]
impl ServerRepository for SqliteServerRepository {
    async fn get(&self, id: ServerId) -> Result<Option<Server>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM servers WHERE id = ?");
        Ok(self.query(sql, Some(id.to_string())).await?.pop())
    }

    async fn find_by_name(&self, name: &ServerName) -> Result<Option<Server>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM servers WHERE name_key = ?");
        Ok(self.query(sql, Some(name_key(name.as_str()))).await?.pop())
    }

    async fn list(&self) -> Result<Vec<Server>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM servers ORDER BY created_at, id");
        self.query(sql, None).await
    }

    async fn save(&self, server: &mut Server) -> Result<(), RepoError> {
        let events = encode_all(&server.pull_events())?;
        let expected = server.version();
        let next = int(expected + 1)?;
        let current = int(expected)?;
        let rec = ServerRecord::of(server)?;
        let now = ts(Timestamp::now());
        write(&self.db, move |c| {
            Box::pin(async move {
                if current == 0 {
                    sqlx::query(
                        "INSERT INTO servers (id, name, name_key, host, accesses_json, tags_json,
                                              group_id, color, icon, bandwidth_json, health,
                                              created_at, updated_at, version)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&rec.id)
                    .bind(&rec.name)
                    .bind(&rec.name_key)
                    .bind(&rec.host)
                    .bind(&rec.accesses_json)
                    .bind(&rec.tags_json)
                    .bind(&rec.group_id)
                    .bind(&rec.color)
                    .bind(&rec.icon)
                    .bind(&rec.bandwidth_json)
                    .bind(rec.health)
                    .bind(&now)
                    .bind(&now)
                    .bind(next)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "server", &rec.id))?;
                } else {
                    let done = sqlx::query(
                        "UPDATE servers SET name = ?, name_key = ?, host = ?, accesses_json = ?,
                                tags_json = ?, group_id = ?, color = ?, icon = ?,
                                bandwidth_json = ?, health = ?,
                                updated_at = ?, version = ?
                         WHERE id = ? AND version = ?",
                    )
                    .bind(&rec.name)
                    .bind(&rec.name_key)
                    .bind(&rec.host)
                    .bind(&rec.accesses_json)
                    .bind(&rec.tags_json)
                    .bind(&rec.group_id)
                    .bind(&rec.color)
                    .bind(&rec.icon)
                    .bind(&rec.bandwidth_json)
                    .bind(rec.health)
                    .bind(&now)
                    .bind(next)
                    .bind(&rec.id)
                    .bind(current)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "server", &rec.id))?;
                    if done.rows_affected() == 0 {
                        return Err(RepoError::Conflict {
                            entity: "server",
                            id: rec.id,
                        });
                    }
                }
                insert_events(c, &events).await
            })
        })
        .await?;
        *server = server.clone().with_version(expected + 1);
        Ok(())
    }

    async fn delete(&self, server: &mut Server) -> Result<(), RepoError> {
        let events = encode_all(&server.pull_events())?;
        let id = server.id().to_string();
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query("DELETE FROM servers WHERE id = ?")
                    .bind(&id)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                insert_events(c, &events).await
            })
        })
        .await
    }
}
