//! `DestinationRepository` (`destinations`) and the reader of `rm_destinations` and the copies
//! of `rm_versions`.

use arka_application::ports::RepoError;
use arka_application::storage::ports::{
    CopyRow, DestinationReader, DestinationRepository, DestinationRow,
};
use arka_domain::shared::DestinationId;
use arka_domain::storage::{Destination, DestinationName, DestinationParts};
use arka_domain::tasks::TargetRole;
use arka_time::Timestamp;
use async_trait::async_trait;

use super::model::{EncryptionJson, LocationJson, QuotaJson, StatusJson, kind};
use crate::persistence::Database;
use crate::persistence::codec::{
    conflict_or_backend, db_err, from_json, int, name_key, parse, parse_opt_ts, parse_ts, to_json,
    ts, u32_of, uint, valid,
};
use crate::persistence::model::dedup::{bandwidth_from_db, bandwidth_to_db};
use crate::persistence::repos::outbox::{encode_all, insert_events};
use crate::persistence::tx::{read, write};

const COLUMNS: &str = "id, name, kind, location_json, status_json, enabled, removed, version, \
                       quota_json, quota_exceeded, encryption_json, bandwidth_json";

#[derive(sqlx::FromRow)]
struct DestinationRecord {
    id: String,
    name: String,
    kind: String,
    location_json: String,
    status_json: String,
    enabled: bool,
    removed: bool,
    version: i64,
    quota_json: Option<String>,
    quota_exceeded: bool,
    encryption_json: Option<String>,
    bandwidth_json: Option<String>,
}

impl DestinationRecord {
    fn into_domain(self) -> Result<Destination, RepoError> {
        Ok(Destination::restore(DestinationParts {
            id: parse(&self.id)?,
            name: valid(DestinationName::new(self.name))?,
            kind: kind(&self.kind)?,
            location: from_json::<LocationJson>(&self.location_json)?.into_domain()?,
            encryption: self
                .encryption_json
                .as_deref()
                .map(|raw| from_json::<EncryptionJson>(raw)?.into_domain())
                .transpose()?,
            quota: self
                .quota_json
                .as_deref()
                .map(|raw| from_json::<QuotaJson>(raw)?.into_domain())
                .transpose()?,
            quota_exceeded: self.quota_exceeded,
            bandwidth: bandwidth_from_db(self.bandwidth_json.as_deref())?,
            status: from_json::<StatusJson>(&self.status_json)?.into_domain()?,
            enabled: self.enabled,
            removed: self.removed,
            version: uint(self.version)?,
        }))
    }
}

/// SQLite implementation of [`DestinationRepository`] and [`DestinationReader`].
#[derive(Debug, Clone)]
pub struct SqliteDestinationRepository {
    db: Database,
}

impl SqliteDestinationRepository {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    async fn query(&self, sql: String, binds: Vec<String>) -> Result<Vec<Destination>, RepoError> {
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                let mut q =
                    sqlx::query_as::<_, DestinationRecord>(sqlx::AssertSqlSafe((sql).as_str()));
                for b in binds {
                    q = q.bind(b);
                }
                q.fetch_all(&mut *c).await.map_err(db_err)
            })
        })
        .await?;
        rows.into_iter()
            .map(DestinationRecord::into_domain)
            .collect()
    }
}

/// *Este Mac* first, then by creation.
const ORDER: &str = "ORDER BY (kind = 'thisMac') DESC, created_at, id";

#[async_trait]
impl DestinationRepository for SqliteDestinationRepository {
    async fn get(&self, id: DestinationId) -> Result<Option<Destination>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM destinations WHERE id = ?");
        Ok(self.query(sql, vec![id.to_string()]).await?.pop())
    }

    async fn list(&self) -> Result<Vec<Destination>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM destinations WHERE removed = 0 {ORDER}");
        self.query(sql, vec![]).await
    }

    async fn find_by_name(&self, name: &DestinationName) -> Result<Option<Destination>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM destinations WHERE removed = 0 AND name_key = ?");
        Ok(self.query(sql, vec![name.key()]).await?.pop())
    }

    async fn save(&self, d: &mut Destination) -> Result<(), RepoError> {
        let events = encode_all(&d.pull_events())?;
        let expected = d.version();
        let (current, next) = (int(expected)?, int(expected + 1)?);
        let id = d.id().to_string();
        let name = d.name().as_str().to_owned();
        let key = name_key(&name);
        let kind = d.kind().as_str();
        let location = to_json(&LocationJson::from(d.location()))?;
        let status = to_json(&StatusJson::from(d.status()))?;
        let quota = d
            .quota()
            .map(|q| to_json(&QuotaJson::from(q)))
            .transpose()?;
        let quota_exceeded = d.is_quota_exceeded();
        let encryption = d
            .encryption()
            .map(|e| to_json(&EncryptionJson::from(e)))
            .transpose()?;
        let bandwidth = bandwidth_to_db(d.bandwidth())?;
        let (enabled, removed) = (d.is_enabled(), d.is_removed());
        let now = ts(Timestamp::now());
        write(&self.db, move |c| {
            Box::pin(async move {
                if current == 0 {
                    sqlx::query(
                        "INSERT INTO destinations (id, name, name_key, kind, location_json,
                                encryption_json, status_json, enabled, removed, created_at,
                                updated_at, version, quota_json, quota_exceeded, bandwidth_json)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&id)
                    .bind(&name)
                    .bind(&key)
                    .bind(kind)
                    .bind(&location)
                    .bind(&encryption)
                    .bind(&status)
                    .bind(enabled)
                    .bind(removed)
                    .bind(&now)
                    .bind(&now)
                    .bind(next)
                    .bind(&quota)
                    .bind(quota_exceeded)
                    .bind(&bandwidth)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "destination", &id))?;
                } else {
                    let done = sqlx::query(
                        "UPDATE destinations SET name = ?, name_key = ?, kind = ?,
                                location_json = ?, status_json = ?, enabled = ?, removed = ?,
                                updated_at = ?, version = ?, quota_json = ?, quota_exceeded = ?,
                                encryption_json = ?, bandwidth_json = ?
                         WHERE id = ? AND version = ?",
                    )
                    .bind(&name)
                    .bind(&key)
                    .bind(kind)
                    .bind(&location)
                    .bind(&status)
                    .bind(enabled)
                    .bind(removed)
                    .bind(&now)
                    .bind(next)
                    .bind(&quota)
                    .bind(quota_exceeded)
                    .bind(&encryption)
                    .bind(&bandwidth)
                    .bind(&id)
                    .bind(current)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "destination", &id))?;
                    if done.rows_affected() == 0 {
                        return Err(RepoError::Conflict {
                            entity: "destination",
                            id,
                        });
                    }
                }
                insert_events(c, &events).await
            })
        })
        .await?;
        *d = Destination::restore(DestinationParts {
            id: d.id(),
            name: d.name().clone(),
            kind: d.kind(),
            location: d.location().clone(),
            encryption: d.encryption().cloned(),
            quota: d.quota().copied(),
            quota_exceeded: d.is_quota_exceeded(),
            bandwidth: d.bandwidth().cloned(),
            status: d.status().clone(),
            enabled: d.is_enabled(),
            removed: d.is_removed(),
            version: expected + 1,
        });
        Ok(())
    }
}

#[derive(sqlx::FromRow)]
struct CountsRow {
    id: String,
    versions: Option<i64>,
    used_bytes: Option<i64>,
    pending: Option<i64>,
    failed: Option<i64>,
    last_delivery_at: Option<String>,
    plans: Option<i64>,
    primary_of: Option<i64>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopyJson {
    destination: String,
    role: String,
    state: String,
    stored_size: Option<i64>,
    pending_since: Option<String>,
    message: Option<String>,
}

#[derive(sqlx::FromRow)]
struct VersionCopiesRow {
    id: String,
    plan_id: String,
    plan_name: String,
    server_name: String,
    created_at: String,
    file: String,
    stored_size: i64,
    copies_json: String,
}

#[async_trait]
impl DestinationReader for SqliteDestinationRepository {
    async fn list(&self) -> Result<Vec<DestinationRow>, RepoError> {
        let destinations = DestinationRepository::list(self).await?;
        let counts = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_as::<_, CountsRow>(
                    "SELECT id, versions, used_bytes, pending, failed, last_delivery_at, plans,
                            primary_of
                     FROM rm_destinations",
                )
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        destinations
            .into_iter()
            .map(|d| {
                let id = d.id().to_string();
                let row = counts.iter().find(|r| r.id == id);
                let n = |v: Option<i64>| v.map_or(Ok(0), u32_of);
                Ok(DestinationRow {
                    versions: n(row.and_then(|r| r.versions))?,
                    used_bytes: row.and_then(|r| r.used_bytes).map_or(Ok(0), uint)?,
                    pending: n(row.and_then(|r| r.pending))?,
                    failed: n(row.and_then(|r| r.failed))?,
                    last_delivery_at: parse_opt_ts(
                        row.and_then(|r| r.last_delivery_at.as_deref()),
                    )?,
                    plans: n(row.and_then(|r| r.plans))?,
                    primary_of: n(row.and_then(|r| r.primary_of))?,
                    destination: d,
                })
            })
            .collect()
    }

    async fn get(&self, id: DestinationId) -> Result<Option<DestinationRow>, RepoError> {
        Ok(DestinationReader::list(self)
            .await?
            .into_iter()
            .find(|r| r.destination.id() == id))
    }

    async fn copies(&self, destination: DestinationId) -> Result<Vec<CopyRow>, RepoError> {
        let wanted = destination.to_string();
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as::<_, VersionCopiesRow>(
                    "SELECT v.id, v.plan_id, v.plan_name, v.server_name, v.created_at, v.file,
                            v.stored_size, v.copies_json
                     FROM rm_versions v
                     WHERE v.status <> 'deleted'
                       AND EXISTS (SELECT 1 FROM json_each(v.copies_json) j
                                   WHERE json_extract(j.value, '$.destination') = ?)
                     ORDER BY v.created_at DESC, v.id DESC",
                )
                .bind(wanted)
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let copies: Vec<CopyJson> = from_json(&row.copies_json)?;
            let Some(copy) = copies
                .into_iter()
                .find(|c| c.destination == destination.to_string())
            else {
                continue;
            };
            out.push(CopyRow {
                version_id: parse(&row.id)?,
                plan_id: parse(&row.plan_id)?,
                plan_name: row.plan_name,
                server_name: row.server_name,
                created_at: parse_ts(&row.created_at)?,
                file: row.file,
                role: valid(TargetRole::parse(&copy.role))?,
                state: copy.state,
                bytes: copy
                    .stored_size
                    .map_or_else(|| uint(row.stored_size), uint)?,
                pending_since: parse_opt_ts(copy.pending_since.as_deref())?,
                message: copy.message,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use arka_application::storage::ports::DestinationRepository;
    use arka_domain::shared::{BandwidthPolicy, DestinationId, RateLimit};
    use arka_domain::storage::{
        Destination, DestinationKind, DestinationLocation, DestinationName, RelativePath,
        VolumeUuid,
    };
    use arka_time::Timestamp;

    use super::SqliteDestinationRepository;
    use crate::persistence::Database;

    #[tokio::test]
    async fn the_bandwidth_limit_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path().join("arka.db")).await.unwrap();
        let repo = SqliteDestinationRepository::new(db);
        let mut d = Destination::add(
            DestinationId::new(),
            DestinationName::new("Pendrive azul").unwrap(),
            DestinationKind::UsbStick,
            DestinationLocation::Volume {
                volume: VolumeUuid::new("1234-ABCD").unwrap(),
                root: RelativePath::new("Arka").unwrap(),
                share: None,
            },
            Timestamp::now(),
        )
        .unwrap();
        repo.save(&mut d).await.unwrap();
        assert_eq!(repo.get(d.id()).await.unwrap().unwrap().bandwidth(), None);
        let limit =
            BandwidthPolicy::new(Some(RateLimit::new(1_000_000).unwrap()), None, vec![]).unwrap();
        d.set_bandwidth(Some(limit.clone()), Timestamp::now())
            .unwrap();
        repo.save(&mut d).await.unwrap();
        let loaded = repo.get(d.id()).await.unwrap().unwrap();
        assert_eq!(loaded.bandwidth(), Some(&limit));
        assert_eq!(loaded, d);
    }
}
