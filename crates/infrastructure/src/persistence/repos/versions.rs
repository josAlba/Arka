//! `VersionRepository` over the `versions` table (rows are never deleted).

use arka_application::ports::{RepoError, VersionRepository, Versioned};
use arka_domain::catalog::{
    BackupVersion, RepositoryPath, VersionCopy, VersionParts, VersionStatus,
};
use arka_domain::shared::{ByteSize, PlanId, Sha256, VersionId};
use async_trait::async_trait;

use super::outbox::{encode_all, insert_events};
use crate::persistence::Database;
use crate::persistence::codec::{
    corrupt, db_err, from_json, int, opt_ts, parse, parse_opt_ts, parse_ts, to_json, ts, u32_of,
    uint, valid,
};
use crate::persistence::model::dedup::{dedup_from_db, dedup_to_db};
use crate::persistence::model::enums;
use crate::persistence::model::execution::ContentsJson;
use crate::persistence::tx::{read, write};
use crate::storage::model::CopyRecord;

const COLUMNS: &str = "id, plan_id, server_id, run_id, kind, created_at, file, original_size,
                       stored_size, sha256, contents_json, warnings, pinned, status,
                       deleted_reason, deleted_at, last_verified_at, dedup_json, version";

#[derive(sqlx::FromRow)]
struct VersionRow {
    id: String,
    plan_id: String,
    server_id: String,
    run_id: String,
    kind: String,
    created_at: String,
    file: String,
    original_size: i64,
    stored_size: i64,
    sha256: String,
    contents_json: String,
    warnings: i64,
    pinned: bool,
    status: String,
    deleted_reason: Option<String>,
    deleted_at: Option<String>,
    last_verified_at: Option<String>,
    dedup_json: Option<String>,
    version: i64,
}

impl VersionRow {
    fn status(&self) -> Result<VersionStatus, RepoError> {
        Ok(match self.status.as_str() {
            "available" => VersionStatus::Available,
            "missing" => VersionStatus::Missing,
            "corrupt" => VersionStatus::Corrupt,
            "deleted" => VersionStatus::Deleted {
                reason: enums::deletion_reason(
                    self.deleted_reason
                        .as_deref()
                        .ok_or_else(|| corrupt("deleted version without reason"))?,
                )?,
                at: parse_ts(
                    self.deleted_at
                        .as_deref()
                        .ok_or_else(|| corrupt("deleted version without date"))?,
                )?,
            },
            other => return Err(corrupt(format!("unknown version status '{other}'"))),
        })
    }

    fn into_domain(self) -> Result<BackupVersion, RepoError> {
        let status = self.status()?;
        Ok(BackupVersion::restore(VersionParts {
            id: parse(&self.id)?,
            plan: parse(&self.plan_id)?,
            server: parse(&self.server_id)?,
            run: parse(&self.run_id)?,
            kind: enums::source_kind(&self.kind)?,
            created_at: parse_ts(&self.created_at)?,
            file: valid(RepositoryPath::new(&self.file))?,
            original_size: ByteSize::new(uint(self.original_size)?),
            stored_size: ByteSize::new(uint(self.stored_size)?),
            sha256: valid(Sha256::new(&self.sha256))?,
            contents: from_json::<ContentsJson>(&self.contents_json)?.into(),
            warnings: u32_of(self.warnings)?,
            pinned: self.pinned,
            status,
            last_verified_at: parse_opt_ts(self.last_verified_at.as_deref())?,
            copies: Vec::new(),
            dedup: dedup_from_db(self.dedup_json.as_deref())?,
            version: uint(self.version)?,
        }))
    }
}

const COPY_COLUMNS: &str = "version_id, destination_id, role, state, key_id, stored_size,
                            sha256, stored_at, pending_since, last_verified_at, deleted_reason,
                            deleted_at, error_code, error_message, content_verified";

/// Loads the copies of `versions` (`version_copies`) into them.
async fn with_copies(
    db: &Database,
    versions: Vec<BackupVersion>,
) -> Result<Vec<BackupVersion>, RepoError> {
    if versions.is_empty() {
        return Ok(versions);
    }
    let ids: Vec<String> = versions.iter().map(|v| v.id().to_string()).collect();
    let ids = to_json(&ids)?;
    let sql = format!(
        "SELECT {COPY_COLUMNS} FROM version_copies
         WHERE version_id IN (SELECT value FROM json_each(?))
         ORDER BY (role = 'primary') DESC, destination_id"
    );
    let records = read(db, move |c| {
        Box::pin(async move {
            sqlx::query_as::<_, CopyRecord>(sqlx::AssertSqlSafe((sql).as_str()))
                .bind(ids)
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
        })
    })
    .await?;
    let mut by_version: std::collections::HashMap<String, Vec<VersionCopy>> =
        std::collections::HashMap::new();
    for r in records {
        let version = r.version_id.clone();
        by_version
            .entry(version)
            .or_default()
            .push(r.into_domain()?);
    }
    Ok(versions
        .into_iter()
        .map(|v| {
            let copies = by_version.remove(&v.id().to_string()).unwrap_or_default();
            BackupVersion::restore(parts_with(&v, copies))
        })
        .collect())
}

fn parts_with(v: &BackupVersion, copies: Vec<VersionCopy>) -> VersionParts {
    VersionParts {
        id: v.id(),
        plan: v.plan_id(),
        server: v.server_id(),
        run: v.run_id(),
        kind: v.kind(),
        created_at: v.created_at(),
        file: v.file().clone(),
        original_size: v.original_size(),
        stored_size: v.stored_size(),
        sha256: v.sha256().clone(),
        contents: v.contents().clone(),
        warnings: v.warnings(),
        pinned: v.is_pinned(),
        status: v.status(),
        last_verified_at: v.last_verified_at(),
        copies,
        dedup: v.dedup().copied(),
        version: v.version(),
    }
}

struct VersionRecord {
    id: String,
    plan_id: String,
    server_id: String,
    run_id: String,
    kind: &'static str,
    created_at: String,
    file: String,
    original_size: i64,
    stored_size: i64,
    sha256: String,
    contents_json: String,
    warnings: i64,
    pinned: bool,
    status: &'static str,
    deleted_reason: Option<String>,
    deleted_at: Option<String>,
    last_verified_at: Option<String>,
    format: &'static str,
    dedup_json: Option<String>,
}

impl VersionRecord {
    fn of(v: &BackupVersion) -> Result<Self, RepoError> {
        let (deleted_reason, deleted_at) = match v.status() {
            VersionStatus::Deleted { reason, at } => (Some(reason.code()), Some(ts(at))),
            _ => (None, None),
        };
        Ok(Self {
            id: v.id().to_string(),
            plan_id: v.plan_id().to_string(),
            server_id: v.server_id().to_string(),
            run_id: v.run_id().to_string(),
            kind: v.kind().as_str(),
            created_at: ts(v.created_at()),
            file: v.file().as_str().to_owned(),
            original_size: int(v.original_size().bytes())?,
            stored_size: int(v.stored_size().bytes())?,
            sha256: v.sha256().as_str().to_owned(),
            contents_json: to_json(&ContentsJson::from(v.contents()))?,
            warnings: i64::from(v.warnings()),
            pinned: v.is_pinned(),
            status: v.status().as_str(),
            deleted_reason,
            deleted_at,
            last_verified_at: opt_ts(v.last_verified_at()),
            format: v.format().as_str(),
            dedup_json: dedup_to_db(v.dedup())?,
        })
    }
}

/// SQLite implementation of [`VersionRepository`].
#[derive(Debug, Clone)]
pub struct SqliteVersionRepository {
    db: Database,
}

impl SqliteVersionRepository {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    async fn query(&self, sql: String, bind: String) -> Result<Vec<BackupVersion>, RepoError> {
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as::<_, VersionRow>(sqlx::AssertSqlSafe((sql).as_str()))
                    .bind(bind)
                    .fetch_all(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await?;
        let versions = rows
            .into_iter()
            .map(VersionRow::into_domain)
            .collect::<Result<Vec<_>, _>>()?;
        with_copies(&self.db, versions).await
    }
}

#[async_trait]
impl VersionRepository for SqliteVersionRepository {
    async fn get(&self, id: VersionId) -> Result<Option<BackupVersion>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM versions WHERE id = ?");
        Ok(self.query(sql, id.to_string()).await?.pop())
    }

    async fn list_by_plan(&self, plan: PlanId) -> Result<Vec<BackupVersion>, RepoError> {
        let sql =
            format!("SELECT {COLUMNS} FROM versions WHERE plan_id = ? ORDER BY created_at, id");
        self.query(sql, plan.to_string()).await
    }

    async fn list_by_destination(
        &self,
        destination: arka_domain::shared::DestinationId,
    ) -> Result<Vec<BackupVersion>, RepoError> {
        // The index `version_copies_by_destination` narrows the copies first; deleted
        // versions never count for the maximum space or the shared repository.
        let sql = format!(
            "SELECT {COLUMNS} FROM versions
             WHERE status <> 'deleted'
               AND EXISTS (SELECT 1 FROM version_copies c
                           WHERE c.version_id = versions.id AND c.destination_id = ?)
             ORDER BY created_at, id"
        );
        self.query(sql, destination.to_string()).await
    }

    async fn has_dedup_versions(
        &self,
        destination: arka_domain::shared::DestinationId,
    ) -> Result<bool, RepoError> {
        let wanted = destination.to_string();
        let found = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_scalar::<_, i64>(
                    "SELECT EXISTS (
                        SELECT 1 FROM versions v
                        JOIN version_copies c ON c.version_id = v.id
                        WHERE c.destination_id = ? AND v.format = 'dedup'
                          AND v.status <> 'deleted')",
                )
                .bind(wanted)
                .fetch_one(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        Ok(found != 0)
    }

    async fn save(&self, version: &mut BackupVersion) -> Result<(), RepoError> {
        let expected = version.version();
        let events = encode_all(&version.pull_events())?;
        let rec = VersionRecord::of(version)?;
        let copies = version
            .copies()
            .iter()
            .map(|c| CopyRecord::of(&rec.id, c))
            .collect::<Result<Vec<_>, _>>()?;
        let next = int(expected + 1)?;
        let expected_db = int(expected)?;
        let conflict = RepoError::Conflict {
            entity: "version",
            id: rec.id.clone(),
        };
        write(&self.db, move |c| {
            Box::pin(async move {
                let written = if expected == 0 {
                    sqlx::query(
                        "INSERT INTO versions (id, plan_id, server_id, run_id, kind, created_at,
                                               file, original_size, stored_size, sha256,
                                               contents_json, warnings, pinned, status,
                                               deleted_reason, deleted_at, last_verified_at,
                                               format, dedup_json, version)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                         ON CONFLICT (id) DO NOTHING",
                    )
                    .bind(&rec.id)
                    .bind(&rec.plan_id)
                    .bind(&rec.server_id)
                    .bind(&rec.run_id)
                    .bind(rec.kind)
                    .bind(&rec.created_at)
                    .bind(&rec.file)
                    .bind(rec.original_size)
                    .bind(rec.stored_size)
                    .bind(&rec.sha256)
                    .bind(&rec.contents_json)
                    .bind(rec.warnings)
                    .bind(rec.pinned)
                    .bind(rec.status)
                    .bind(&rec.deleted_reason)
                    .bind(&rec.deleted_at)
                    .bind(&rec.last_verified_at)
                    .bind(rec.format)
                    .bind(&rec.dedup_json)
                    .bind(next)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?
                    .rows_affected()
                } else {
                    sqlx::query(
                        "UPDATE versions SET plan_id = ?, server_id = ?, run_id = ?, kind = ?,
                            created_at = ?, file = ?, original_size = ?, stored_size = ?,
                            sha256 = ?, contents_json = ?, warnings = ?, pinned = ?, status = ?,
                            deleted_reason = ?, deleted_at = ?, last_verified_at = ?,
                            format = ?, dedup_json = ?, version = ?
                         WHERE id = ? AND version = ?",
                    )
                    .bind(&rec.plan_id)
                    .bind(&rec.server_id)
                    .bind(&rec.run_id)
                    .bind(rec.kind)
                    .bind(&rec.created_at)
                    .bind(&rec.file)
                    .bind(rec.original_size)
                    .bind(rec.stored_size)
                    .bind(&rec.sha256)
                    .bind(&rec.contents_json)
                    .bind(rec.warnings)
                    .bind(rec.pinned)
                    .bind(rec.status)
                    .bind(&rec.deleted_reason)
                    .bind(&rec.deleted_at)
                    .bind(&rec.last_verified_at)
                    .bind(rec.format)
                    .bind(&rec.dedup_json)
                    .bind(next)
                    .bind(&rec.id)
                    .bind(expected_db)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?
                    .rows_affected()
                };
                if written != 1 {
                    return Err(conflict);
                }
                sqlx::query("DELETE FROM version_copies WHERE version_id = ?")
                    .bind(&rec.id)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                for cp in &copies {
                    sqlx::query(
                        "INSERT INTO version_copies (version_id, destination_id, role, state,
                            key_id, stored_size, sha256, stored_at, pending_since,
                            last_verified_at, deleted_reason, deleted_at, error_code,
                            error_message, content_verified)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&cp.version_id)
                    .bind(&cp.destination_id)
                    .bind(&cp.role)
                    .bind(&cp.state)
                    .bind(&cp.key_id)
                    .bind(cp.stored_size)
                    .bind(&cp.sha256)
                    .bind(&cp.stored_at)
                    .bind(&cp.pending_since)
                    .bind(&cp.last_verified_at)
                    .bind(&cp.deleted_reason)
                    .bind(&cp.deleted_at)
                    .bind(&cp.error_code)
                    .bind(&cp.error_message)
                    .bind(cp.content_verified)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                }
                insert_events(c, &events).await
            })
        })
        .await?;
        *version = version.clone().with_version(expected + 1);
        Ok(())
    }
}
/// Every version of the registry (`RebuildCatalog`, the verification pass).
#[async_trait]
impl arka_application::ops::ports::VersionCatalog for SqliteVersionRepository {
    async fn all(&self) -> Result<Vec<BackupVersion>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM versions ORDER BY created_at, id");
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as::<_, VersionRow>(sqlx::AssertSqlSafe((sql).as_str()))
                    .fetch_all(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await?;
        let versions = rows
            .into_iter()
            .map(VersionRow::into_domain)
            .collect::<Result<Vec<_>, _>>()?;
        with_copies(&self.db, versions).await
    }
}

#[cfg(test)]
mod tests {
    use arka_application::ports::{ServerRepository, VersionRepository, Versioned};
    use arka_domain::shared::VersionFormat;
    use arka_time::Timestamp;

    use crate::persistence::{Database, SqliteServerRepository, SqliteVersionRepository};

    /// Rows written before the incremental copies and the bandwidth limits (migration
    /// 0020) load with the defaults: a zip version, a server without limits.
    #[tokio::test]
    async fn rows_from_before_the_migration_load_with_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path().join("arka.db")).await.unwrap();
        let version = arka_domain::shared::VersionId::new();
        let server = arka_domain::shared::ServerId::new();
        let statements = [
            format!(
                "INSERT INTO versions (id, plan_id, server_id, run_id, kind, created_at, file,
                     original_size, stored_size, sha256, contents_json, warnings, pinned, status)
                 VALUES ('{version}', '{}', '{server}', '{}', 'files',
                     '2026-11-26T03:15:00.000000000Z', 'web-01/files-www/a.zip', 100, 40,
                     '{}', '{{\"kind\":\"files\",\"files\":1,\"directories\":0}}', 0, 0, 'available')",
                arka_domain::shared::PlanId::new(),
                arka_domain::shared::RunId::new(),
                "a".repeat(64)
            ),
            format!(
                "INSERT INTO servers (id, name, name_key, host, accesses_json, tags_json, health,
                     created_at, updated_at, version)
                 VALUES ('{server}', 'web-01', 'web-01', '10.0.0.12', '[{{\"kind\":\"local\"}}]',
                     '[]', 'unknown', '2026-11-26T03:15:00.000000000Z',
                     '2026-11-26T03:15:00.000000000Z', 1)"
            ),
        ];
        for sql in statements {
            sqlx::query(sqlx::AssertSqlSafe((sql).as_str()))
                .execute(&db.write)
                .await
                .unwrap();
        }
        let loaded = SqliteVersionRepository::new(db.clone())
            .get(version)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(loaded.format(), VersionFormat::Zip);
        assert_eq!(loaded.dedup(), None);
        assert_eq!(
            loaded.version(),
            1,
            "rows saved before migration 0021 were saved once"
        );
        let server = SqliteServerRepository::new(db)
            .get(server)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(server.bandwidth(), None);
    }

    /// Optimistic concurrency (migration 0021): a save made with a stale read is refused, so
    /// a pin made meanwhile is never overwritten.
    #[tokio::test]
    async fn a_stale_save_is_a_conflict_and_keeps_the_pin() {
        use arka_application::ports::RepoError;
        use arka_domain::catalog::{
            BackupVersion, ContentsSummary, DeletionReason, NewVersion, RepositoryPath,
        };
        use arka_domain::shared::{ByteSize, PlanId, RunId, ServerId, Sha256, VersionId};
        use arka_domain::tasks::SourceKind;

        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path().join("arka.db")).await.unwrap();
        let repo = SqliteVersionRepository::new(db);
        let now = Timestamp::now();
        let mut v = BackupVersion::record(
            NewVersion {
                id: VersionId::new(),
                plan: PlanId::new(),
                server: ServerId::new(),
                run: RunId::new(),
                kind: SourceKind::Files,
                created_at: now,
                file: RepositoryPath::new("web-01/files-www/a.zip").unwrap(),
                original_size: ByteSize::new(10),
                stored_size: ByteSize::new(5),
                sha256: Sha256::new("a".repeat(64)).unwrap(),
                contents: ContentsSummary::Files {
                    files: 1,
                    directories: 0,
                    breakdown: vec![],
                },
                warnings: 0,
                dedup: None,
            },
            now,
        );
        repo.save(&mut v).await.unwrap();
        assert_eq!(v.version(), 1);
        // A second insert of the same id is a conflict, not an overwrite.
        let mut again = v.clone().with_version(0);
        assert!(matches!(
            repo.save(&mut again).await,
            Err(RepoError::Conflict { .. })
        ));
        // Two readers: the pin lands first, the retention's stale delete is refused.
        let mut pinning = repo.get(v.id()).await.unwrap().unwrap();
        let mut retention = repo.get(v.id()).await.unwrap().unwrap();
        pinning.pin(now).unwrap();
        repo.save(&mut pinning).await.unwrap();
        assert_eq!(pinning.version(), 2);
        retention.delete(DeletionReason::Manual, now).unwrap();
        assert!(matches!(
            repo.save(&mut retention).await,
            Err(RepoError::Conflict { .. })
        ));
        let stored = repo.get(v.id()).await.unwrap().unwrap();
        assert!(stored.is_pinned());
        assert!(stored.status().is_available());
        assert_eq!(stored.version(), 2);
    }
}
