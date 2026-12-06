//! SQLite repositories of the Containers context and the global pause.

use arka_application::containers::ports::{
    ContainerGroupRepository, ContainerInventoryRepository, ContainerMonitoringSwitch,
};
use arka_application::ports::RepoError;
use arka_domain::containers::{
    ContainerGroup, ContainerGroupId, ContainerGroupName, ContainerGroupParts, ContainerInventory,
    ContainerInventoryParts,
};
use arka_domain::shared::ServerId;
use arka_time::Timestamp;
use async_trait::async_trait;
use sqlx::SqliteConnection;
use tokio::sync::watch;

use super::model::{ContainerJson, ReachabilityJson, SelectorJson};
use crate::persistence::Database;
use crate::persistence::codec::{
    conflict_or_backend, db_err, from_json, int, name_key, parse, parse_opt_ts, to_json, ts,
    u32_of, uint, valid,
};
use crate::persistence::model::appearance::{color_from_db, color_to_db, icon_from_db, icon_to_db};
use crate::persistence::repos::outbox::{encode_all, insert_events};
use crate::persistence::tx::{read, write};

#[derive(sqlx::FromRow)]
struct InventoryRow {
    server_id: String,
    reachability_json: String,
    containers_json: String,
    observed_at: Option<String>,
    version: i64,
}

impl InventoryRow {
    fn into_domain(self) -> Result<ContainerInventory, RepoError> {
        let containers: Vec<ContainerJson> = from_json(&self.containers_json)?;
        Ok(ContainerInventory::restore(ContainerInventoryParts {
            server: parse(&self.server_id)?,
            reachability: from_json::<ReachabilityJson>(&self.reachability_json)?.into_domain()?,
            containers: containers
                .into_iter()
                .map(ContainerJson::into_domain)
                .collect::<Result<_, _>>()?,
            observed_at: parse_opt_ts(self.observed_at.as_deref())?,
            version: uint(self.version)?,
        }))
    }
}

/// Loads the inventory of a server inside the caller's connection (projector).
pub(crate) async fn load_inventory(
    c: &mut SqliteConnection,
    server: &str,
) -> Result<Option<ContainerInventory>, RepoError> {
    sqlx::query_as::<_, InventoryRow>(
        "SELECT server_id, reachability_json, containers_json, observed_at, version
         FROM container_inventories WHERE server_id = ?",
    )
    .bind(server)
    .fetch_optional(&mut *c)
    .await
    .map_err(db_err)?
    .map(InventoryRow::into_domain)
    .transpose()
}

/// SQLite implementation of [`ContainerInventoryRepository`].
#[derive(Debug, Clone)]
pub struct SqliteContainerInventoryRepository {
    db: Database,
}

impl SqliteContainerInventoryRepository {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

fn restored(inv: &ContainerInventory, version: u64) -> ContainerInventory {
    ContainerInventory::restore(ContainerInventoryParts {
        server: inv.server(),
        reachability: inv.reachability().clone(),
        containers: inv.containers().to_vec(),
        observed_at: inv.observed_at(),
        version,
    })
}

#[async_trait]
impl ContainerInventoryRepository for SqliteContainerInventoryRepository {
    async fn get(&self, server: ServerId) -> Result<Option<ContainerInventory>, RepoError> {
        let id = server.to_string();
        read(&self.db, move |c| {
            Box::pin(async move { load_inventory(c, &id).await })
        })
        .await
    }

    async fn save(&self, inventory: &mut ContainerInventory) -> Result<(), RepoError> {
        let events = encode_all(&inventory.pull_events())?;
        let expected = inventory.version();
        let current = int(expected)?;
        let next = int(expected + 1)?;
        let id = inventory.server().to_string();
        let reachability = to_json(&ReachabilityJson::from(inventory.reachability()))?;
        let containers = to_json(
            &inventory
                .containers()
                .iter()
                .map(ContainerJson::from)
                .collect::<Vec<_>>(),
        )?;
        let observed_at = inventory.observed_at().map(ts);
        write(&self.db, move |c| {
            Box::pin(async move {
                let done = if current == 0 {
                    sqlx::query(
                        "INSERT INTO container_inventories
                            (server_id, reachability_json, containers_json, observed_at, version)
                         VALUES (?, ?, ?, ?, ?)",
                    )
                    .bind(&id)
                    .bind(&reachability)
                    .bind(&containers)
                    .bind(&observed_at)
                    .bind(next)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "container_inventory", &id))?
                } else {
                    sqlx::query(
                        "UPDATE container_inventories SET reachability_json = ?,
                            containers_json = ?, observed_at = ?, version = ?
                         WHERE server_id = ? AND version = ?",
                    )
                    .bind(&reachability)
                    .bind(&containers)
                    .bind(&observed_at)
                    .bind(next)
                    .bind(&id)
                    .bind(current)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?
                };
                if done.rows_affected() == 0 {
                    return Err(RepoError::Conflict {
                        entity: "container_inventory",
                        id,
                    });
                }
                insert_events(c, &events).await
            })
        })
        .await?;
        *inventory = restored(inventory, expected + 1);
        Ok(())
    }
}

const GROUP_COLUMNS: &str = "id, name, color, icon, position, selectors_json, version";

#[derive(sqlx::FromRow)]
struct GroupRow {
    id: String,
    name: String,
    color: String,
    icon: Option<String>,
    position: i64,
    selectors_json: String,
    version: i64,
}

impl GroupRow {
    fn into_domain(self) -> Result<ContainerGroup, RepoError> {
        let selectors: Vec<SelectorJson> = from_json(&self.selectors_json)?;
        Ok(ContainerGroup::restore(ContainerGroupParts {
            id: parse(&self.id)?,
            name: valid(ContainerGroupName::new(self.name))?,
            color: color_from_db(Some(&self.color))?.ok_or_else(|| {
                crate::persistence::codec::corrupt("container group without colour")
            })?,
            icon: icon_from_db(self.icon.as_deref())?,
            position: u32_of(self.position)?,
            selectors: selectors
                .into_iter()
                .map(SelectorJson::into_domain)
                .collect::<Result<_, _>>()?,
            version: uint(self.version)?,
        }))
    }
}

/// SQLite implementation of [`ContainerGroupRepository`].
#[derive(Debug, Clone)]
pub struct SqliteContainerGroupRepository {
    db: Database,
}

impl SqliteContainerGroupRepository {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    async fn query(
        &self,
        sql: String,
        bind: Option<String>,
    ) -> Result<Vec<ContainerGroup>, RepoError> {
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

fn group_at(g: &ContainerGroup, version: u64) -> ContainerGroup {
    ContainerGroup::restore(ContainerGroupParts {
        id: g.id(),
        name: g.name().clone(),
        color: g.color(),
        icon: g.icon(),
        position: g.position(),
        selectors: g.selectors().to_vec(),
        version,
    })
}

#[async_trait]
impl ContainerGroupRepository for SqliteContainerGroupRepository {
    async fn get(&self, id: ContainerGroupId) -> Result<Option<ContainerGroup>, RepoError> {
        let sql = format!("SELECT {GROUP_COLUMNS} FROM container_groups WHERE id = ?");
        Ok(self.query(sql, Some(id.to_string())).await?.pop())
    }

    async fn find_by_name(
        &self,
        name: &ContainerGroupName,
    ) -> Result<Option<ContainerGroup>, RepoError> {
        let sql = format!("SELECT {GROUP_COLUMNS} FROM container_groups WHERE name_key = ?");
        Ok(self.query(sql, Some(name_key(name.as_str()))).await?.pop())
    }

    async fn list(&self) -> Result<Vec<ContainerGroup>, RepoError> {
        let sql = format!("SELECT {GROUP_COLUMNS} FROM container_groups ORDER BY position, id");
        self.query(sql, None).await
    }

    async fn save(&self, group: &mut ContainerGroup) -> Result<(), RepoError> {
        let events = encode_all(&group.pull_events())?;
        let expected = group.version();
        let current = int(expected)?;
        let next = int(expected + 1)?;
        let id = group.id().to_string();
        let name = group.name().to_string();
        let key = name_key(&name);
        let color = color_to_db(Some(group.color())).unwrap_or_default();
        let icon = icon_to_db(group.icon());
        let position = i64::from(group.position());
        let selectors = to_json(
            &group
                .selectors()
                .iter()
                .map(SelectorJson::from)
                .collect::<Vec<_>>(),
        )?;
        let now = ts(Timestamp::now());
        write(&self.db, move |c| {
            Box::pin(async move {
                let done = if current == 0 {
                    sqlx::query(
                        "INSERT INTO container_groups (id, name, name_key, color, icon, position,
                            selectors_json, created_at, updated_at, version)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&id)
                    .bind(&name)
                    .bind(&key)
                    .bind(&color)
                    .bind(&icon)
                    .bind(position)
                    .bind(&selectors)
                    .bind(&now)
                    .bind(&now)
                    .bind(next)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "container_group", &id))?
                } else {
                    sqlx::query(
                        "UPDATE container_groups SET name = ?, name_key = ?, color = ?, icon = ?,
                            position = ?, selectors_json = ?, updated_at = ?, version = ?
                         WHERE id = ? AND version = ?",
                    )
                    .bind(&name)
                    .bind(&key)
                    .bind(&color)
                    .bind(&icon)
                    .bind(position)
                    .bind(&selectors)
                    .bind(&now)
                    .bind(next)
                    .bind(&id)
                    .bind(current)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "container_group", &id))?
                };
                if done.rows_affected() == 0 {
                    return Err(RepoError::Conflict {
                        entity: "container_group",
                        id,
                    });
                }
                insert_events(c, &events).await
            })
        })
        .await?;
        *group = group_at(group, expected + 1);
        Ok(())
    }

    async fn delete(&self, group: &mut ContainerGroup) -> Result<(), RepoError> {
        let events = encode_all(&group.pull_events())?;
        let id = group.id().to_string();
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query("DELETE FROM container_groups WHERE id = ?")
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

/// The global pause, persisted in `container_settings` and published to the monitor at
/// once ([`SqliteMonitoringSwitch::subscribe`]).
#[derive(Debug, Clone)]
pub struct SqliteMonitoringSwitch {
    db: Database,
    tx: watch::Sender<bool>,
}

impl SqliteMonitoringSwitch {
    /// Reads the stored value.
    pub async fn load(db: Database) -> Result<Self, RepoError> {
        let paused = read(&db, |c| {
            Box::pin(async move {
                sqlx::query_scalar::<_, i64>("SELECT paused FROM container_settings WHERE id = 1")
                    .fetch_optional(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await?
        .unwrap_or(0)
            != 0;
        Ok(Self {
            db,
            tx: watch::Sender::new(paused),
        })
    }

    /// Changes of the pause (the monitor reacts at once).
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.tx.subscribe()
    }
}

#[async_trait]
impl ContainerMonitoringSwitch for SqliteMonitoringSwitch {
    fn paused(&self) -> bool {
        *self.tx.borrow()
    }

    async fn set_paused(&self, paused: bool) -> Result<(), RepoError> {
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query(
                    "INSERT INTO container_settings (id, paused) VALUES (1, ?)
                     ON CONFLICT (id) DO UPDATE SET paused = excluded.paused",
                )
                .bind(i64::from(paused))
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                Ok(())
            })
        })
        .await?;
        self.tx.send_replace(paused);
        Ok(())
    }
}
