//! `PlanRepository` over the `plans` table (soft delete).

use arka_application::ports::{PlanRepository, RepoError, Versioned};
use arka_domain::shared::{PlanId, ServerId};
use arka_domain::tasks::{BackupPlan, PlanName, PlanParts, RepoSubdir};
use arka_time::Timestamp;
use async_trait::async_trait;

use super::outbox::{encode_all, insert_events};
use crate::persistence::Database;
use crate::persistence::codec::{
    conflict_or_backend, db_err, int, json_err, name_key, parse, to_json, ts, uint, valid,
};
use crate::persistence::model::enums;
use crate::persistence::model::tasks::{
    OptionsJson, RetentionJson, ScheduleJson, SourceJson, TargetJson, targets_json, targets_of,
};
use crate::persistence::tx::{read, write};

const COLUMNS: &str = "id, server_id, name, source_json, schedule_json, misfire, retention_json,
                       options_json, enabled, deleted, repo_subdir, version, targets_json";

#[derive(sqlx::FromRow)]
struct PlanRow {
    id: String,
    server_id: String,
    name: String,
    source_json: String,
    schedule_json: String,
    misfire: String,
    retention_json: String,
    options_json: String,
    enabled: bool,
    deleted: bool,
    repo_subdir: String,
    version: i64,
    targets_json: String,
}

fn json<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, RepoError> {
    serde_json::from_str(raw).map_err(json_err)
}

impl PlanRow {
    fn into_domain(self) -> Result<BackupPlan, RepoError> {
        Ok(BackupPlan::restore(PlanParts {
            id: parse(&self.id)?,
            name: valid(PlanName::new(self.name))?,
            server: parse(&self.server_id)?,
            source: json::<SourceJson>(&self.source_json)?.into_domain()?,
            schedule: json::<ScheduleJson>(&self.schedule_json)?.into_domain()?,
            misfire: enums::misfire(&self.misfire)?,
            retention: json::<RetentionJson>(&self.retention_json)?.into_domain()?,
            options: json::<OptionsJson>(&self.options_json)?.into_domain()?,
            repo_subdir: valid(RepoSubdir::parse(&self.repo_subdir))?,
            enabled: self.enabled,
            deleted: self.deleted,
            version: uint(self.version)?,
            targets: targets_of(json::<Vec<TargetJson>>(&self.targets_json)?)?,
        }))
    }
}

struct PlanRecord {
    id: String,
    server_id: String,
    name: String,
    name_key: String,
    source_json: String,
    schedule_json: String,
    misfire: &'static str,
    retention_json: String,
    options_json: String,
    enabled: bool,
    deleted: bool,
    repo_subdir: String,
    targets_json: String,
}

impl PlanRecord {
    fn of(plan: &BackupPlan) -> Result<Self, RepoError> {
        Ok(Self {
            id: plan.id().to_string(),
            server_id: plan.server_id().to_string(),
            name: plan.name().as_str().to_owned(),
            name_key: name_key(plan.name().as_str()),
            source_json: to_json(&SourceJson::from(plan.source()))?,
            schedule_json: to_json(&ScheduleJson::from(plan.schedule()))?,
            misfire: plan.misfire_policy().as_str(),
            retention_json: to_json(&RetentionJson::from(plan.retention()))?,
            options_json: to_json(&OptionsJson::from(plan.options()))?,
            enabled: plan.is_enabled(),
            deleted: plan.is_deleted(),
            repo_subdir: plan.repo_subdir().as_str().to_owned(),
            targets_json: to_json(&targets_json(plan.targets()))?,
        })
    }
}

/// SQLite implementation of [`PlanRepository`].
#[derive(Debug, Clone)]
pub struct SqlitePlanRepository {
    db: Database,
}

impl SqlitePlanRepository {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    async fn query(&self, sql: String, binds: Vec<String>) -> Result<Vec<BackupPlan>, RepoError> {
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                let mut q = sqlx::query_as::<_, PlanRow>(sqlx::AssertSqlSafe((sql).as_str()));
                for value in binds {
                    q = q.bind(value);
                }
                q.fetch_all(&mut *c).await.map_err(db_err)
            })
        })
        .await?;
        rows.into_iter().map(PlanRow::into_domain).collect()
    }
}

#[async_trait]
impl PlanRepository for SqlitePlanRepository {
    async fn get(&self, id: PlanId) -> Result<Option<BackupPlan>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM plans WHERE id = ?");
        Ok(self.query(sql, vec![id.to_string()]).await?.pop())
    }

    async fn find_by_name(
        &self,
        server: ServerId,
        name: &PlanName,
    ) -> Result<Option<BackupPlan>, RepoError> {
        let sql = format!(
            "SELECT {COLUMNS} FROM plans WHERE server_id = ? AND name_key = ? AND deleted = 0"
        );
        Ok(self
            .query(sql, vec![server.to_string(), name_key(name.as_str())])
            .await?
            .pop())
    }

    async fn list_by_server(&self, server: ServerId) -> Result<Vec<BackupPlan>, RepoError> {
        let sql = format!(
            "SELECT {COLUMNS} FROM plans WHERE server_id = ? AND deleted = 0
             ORDER BY created_at, id"
        );
        self.query(sql, vec![server.to_string()]).await
    }

    async fn list(&self) -> Result<Vec<BackupPlan>, RepoError> {
        let sql = format!("SELECT {COLUMNS} FROM plans WHERE deleted = 0 ORDER BY created_at, id");
        self.query(sql, vec![]).await
    }

    async fn taken_subdirs(&self) -> Result<Vec<RepoSubdir>, RepoError> {
        let raw = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_scalar::<_, String>(
                    "SELECT repo_subdir FROM plans ORDER BY repo_subdir",
                )
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        raw.iter().map(|s| valid(RepoSubdir::parse(s))).collect()
    }

    async fn save(&self, plan: &mut BackupPlan) -> Result<(), RepoError> {
        let events = encode_all(&plan.pull_events())?;
        let expected = plan.version();
        let next = int(expected + 1)?;
        let current = int(expected)?;
        let rec = PlanRecord::of(plan)?;
        let now = ts(Timestamp::now());
        write(&self.db, move |c| {
            Box::pin(async move {
                if current == 0 {
                    sqlx::query(
                        "INSERT INTO plans (id, server_id, name, name_key, source_json,
                                            schedule_json, misfire, retention_json, options_json,
                                            enabled, deleted, repo_subdir, created_at,
                                            updated_at, version)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&rec.id)
                    .bind(&rec.server_id)
                    .bind(&rec.name)
                    .bind(&rec.name_key)
                    .bind(&rec.source_json)
                    .bind(&rec.schedule_json)
                    .bind(rec.misfire)
                    .bind(&rec.retention_json)
                    .bind(&rec.options_json)
                    .bind(rec.enabled)
                    .bind(rec.deleted)
                    .bind(&rec.repo_subdir)
                    .bind(&now)
                    .bind(&now)
                    .bind(next)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "plan", &rec.id))?;
                } else {
                    let done = sqlx::query(
                        "UPDATE plans SET server_id = ?, name = ?, name_key = ?, source_json = ?,
                                schedule_json = ?, misfire = ?, retention_json = ?,
                                options_json = ?, enabled = ?, deleted = ?, repo_subdir = ?,
                                updated_at = ?, version = ?
                         WHERE id = ? AND version = ?",
                    )
                    .bind(&rec.server_id)
                    .bind(&rec.name)
                    .bind(&rec.name_key)
                    .bind(&rec.source_json)
                    .bind(&rec.schedule_json)
                    .bind(rec.misfire)
                    .bind(&rec.retention_json)
                    .bind(&rec.options_json)
                    .bind(rec.enabled)
                    .bind(rec.deleted)
                    .bind(&rec.repo_subdir)
                    .bind(&now)
                    .bind(next)
                    .bind(&rec.id)
                    .bind(current)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "plan", &rec.id))?;
                    if done.rows_affected() == 0 {
                        return Err(RepoError::Conflict {
                            entity: "plan",
                            id: rec.id,
                        });
                    }
                }
                sqlx::query("UPDATE plans SET targets_json = ? WHERE id = ?")
                    .bind(&rec.targets_json)
                    .bind(&rec.id)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                insert_events(c, &events).await
            })
        })
        .await?;
        *plan = plan.clone().with_version(expected + 1);
        Ok(())
    }
}
