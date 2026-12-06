//! `CatalogProjector`: `rm_versions`, the registry of copies.

use arka_application::format;
use arka_application::ports::RepoError;
use arka_application::projections::Projector;
use arka_domain::DomainEvent;
use arka_domain::catalog::ContentsSummary;
use arka_time::Timestamp;
use async_trait::async_trait;
use sqlx::SqliteConnection;

use super::RebuildableProjector;
use super::names::{self, PLAN, SERVER};
use crate::persistence::Database;
use crate::persistence::codec::{db_err, from_json, parse_ts, ts};
use crate::persistence::model::execution::ContentsJson;
use crate::persistence::tx::write;

const NAME: &str = "catalog";

/// Projects every version (deleted ones included) with the names, trigger and duration of
/// its run, and the contents label already formatted.
#[derive(Debug, Clone)]
pub struct CatalogProjector {
    db: Database,
}

impl CatalogProjector {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

enum Work {
    ServerName {
        id: String,
        name: String,
        rename: bool,
    },
    PlanName {
        id: String,
        name: Option<String>,
    },
    Version(String),
    Nothing,
}

fn work(event: &DomainEvent) -> Work {
    use DomainEvent as E;
    match event {
        E::ServerRegistered {
            server_id, name, ..
        } => Work::ServerName {
            id: server_id.to_string(),
            name: name.as_str().to_owned(),
            rename: false,
        },
        E::ServerUpdated {
            server_id, name, ..
        } => Work::ServerName {
            id: server_id.to_string(),
            name: name.as_str().to_owned(),
            rename: true,
        },
        E::PlanCreated { plan_id, name, .. } => Work::PlanName {
            id: plan_id.to_string(),
            name: Some(name.as_str().to_owned()),
        },
        E::PlanUpdated { plan_id, .. } => Work::PlanName {
            id: plan_id.to_string(),
            name: None,
        },
        E::RunSucceeded { version_id, .. }
        | E::VersionRecorded { version_id, .. }
        | E::VersionPinned { version_id, .. }
        | E::VersionUnpinned { version_id, .. }
        | E::VersionDeleted { version_id, .. }
        | E::VersionVerified { version_id, .. }
        | E::VersionCorruptDetected { version_id, .. }
        | E::VersionMissingDetected { version_id, .. } => Work::Version(version_id.to_string()),
        _ => Work::Nothing,
    }
}

#[async_trait]
impl Projector for CatalogProjector {
    fn name(&self) -> &'static str {
        NAME
    }

    async fn handle(&self, event: &DomainEvent) -> Result<(), RepoError> {
        let work = work(event);
        if matches!(work, Work::Nothing) {
            return Ok(());
        }
        write(&self.db, move |c| {
            Box::pin(async move {
                match work {
                    Work::ServerName { id, name, rename } => {
                        names::remember(c, NAME, SERVER, &id, &name, None).await?;
                        if rename {
                            sqlx::query(
                                "UPDATE rm_versions SET server_name = ? WHERE server_id = ?",
                            )
                            .bind(&name)
                            .bind(&id)
                            .execute(&mut *c)
                            .await
                            .map_err(db_err)?;
                        }
                        Ok(())
                    }
                    Work::PlanName { id, name } => {
                        let rename = name.is_none();
                        let name = match name {
                            Some(name) => Some(name),
                            None => names::plan_name(c, &id).await?,
                        };
                        let Some(name) = name else { return Ok(()) };
                        names::remember(c, NAME, PLAN, &id, &name, None).await?;
                        if rename {
                            sqlx::query("UPDATE rm_versions SET plan_name = ? WHERE plan_id = ?")
                                .bind(&name)
                                .bind(&id)
                                .execute(&mut *c)
                                .await
                                .map_err(db_err)?;
                        }
                        Ok(())
                    }
                    Work::Version(id) => refresh_version(c, &id).await,
                    Work::Nothing => Ok(()),
                }
            })
        })
        .await
    }
}

#[async_trait]
impl RebuildableProjector for CatalogProjector {
    async fn reset(&self) -> Result<(), RepoError> {
        write(&self.db, |c| {
            Box::pin(async move {
                sqlx::query("DELETE FROM rm_versions")
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                names::forget_all(c, NAME).await
            })
        })
        .await
    }
}

#[derive(sqlx::FromRow)]
struct VersionSource {
    plan_id: String,
    run_id: String,
    server_id: String,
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
    trigger: Option<String>,
    started_at: Option<String>,
    finished_at: Option<String>,
}

async fn name_of(c: &mut SqliteConnection, kind: &str, id: &str) -> Result<String, RepoError> {
    if let Some((name, _)) = names::recall(c, NAME, kind, id).await? {
        return Ok(name);
    }
    let current = if kind == PLAN {
        names::plan_name(c, id).await?
    } else {
        names::server_name(c, id).await?
    };
    Ok(current.unwrap_or_default())
}

/// Recomputes the `rm_versions` row of a version from `versions` and its run.
async fn refresh_version(c: &mut SqliteConnection, id: &str) -> Result<(), RepoError> {
    let source = sqlx::query_as::<_, VersionSource>(
        "SELECT v.plan_id, v.run_id, v.server_id, v.kind, v.created_at, v.file, v.original_size,
                v.stored_size, v.sha256, v.contents_json, v.warnings, v.pinned, v.status,
                v.deleted_reason, r.trigger, r.started_at, r.finished_at
         FROM versions v LEFT JOIN runs r ON r.id = v.run_id
         WHERE v.id = ?",
    )
    .bind(id)
    .fetch_optional(&mut *c)
    .await
    .map_err(db_err)?;
    let Some(v) = source else {
        return Ok(());
    };
    let plan_name = name_of(c, PLAN, &v.plan_id).await?;
    let server_name = name_of(c, SERVER, &v.server_id).await?;
    let contents: ContentsSummary = from_json::<ContentsJson>(&v.contents_json)?.into();
    let duration_ms = match (v.started_at.as_deref(), v.finished_at.as_deref()) {
        (Some(start), Some(end)) => i64::try_from((parse_ts(end)? - parse_ts(start)?).as_millis())
            .unwrap_or(i64::MAX)
            .max(0),
        _ => 0,
    };
    sqlx::query(
        "INSERT INTO rm_versions (id, plan_id, plan_name, server_id, server_name, kind,
                                  created_at, file, original_size, stored_size, sha256,
                                  duration_ms, contents, pinned, status, deleted_reason,
                                  trigger, warnings, updated_at, run_id)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (id) DO UPDATE SET
            plan_id = excluded.plan_id, plan_name = excluded.plan_name,
            server_id = excluded.server_id, server_name = excluded.server_name,
            kind = excluded.kind, created_at = excluded.created_at, file = excluded.file,
            original_size = excluded.original_size, stored_size = excluded.stored_size,
            sha256 = excluded.sha256, duration_ms = excluded.duration_ms,
            contents = excluded.contents, pinned = excluded.pinned, status = excluded.status,
            deleted_reason = excluded.deleted_reason, trigger = excluded.trigger,
            warnings = excluded.warnings, updated_at = excluded.updated_at,
            run_id = excluded.run_id",
    )
    .bind(id)
    .bind(&v.plan_id)
    .bind(plan_name)
    .bind(&v.server_id)
    .bind(server_name)
    .bind(&v.kind)
    .bind(&v.created_at)
    .bind(&v.file)
    .bind(v.original_size)
    .bind(v.stored_size)
    .bind(&v.sha256)
    .bind(duration_ms)
    .bind(format::contents_label(&contents))
    .bind(v.pinned)
    .bind(&v.status)
    .bind(&v.deleted_reason)
    .bind(v.trigger.as_deref().unwrap_or("manual"))
    .bind(v.warnings)
    .bind(ts(Timestamp::now()))
    .bind(&v.run_id)
    .execute(&mut *c)
    .await
    .map_err(db_err)?;
    // The copies of the version (SDD §6.11) travel with the row.
    crate::storage::projector::refresh_copies(c, id).await
}
