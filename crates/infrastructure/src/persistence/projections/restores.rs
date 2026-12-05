//! `RestoreProjector`: the history of the restores (`rm_restores`, `rm_restore_servers`),
//! refreshed from the write table `restores` whenever one of its `Restore*` events arrives
//! (the row is the summary the Restore screen shows).

use std::collections::HashMap;

use arka_application::ports::RepoError;
use arka_application::projections::Projector;
use arka_application::queries::restore_summary;
use arka_domain::DomainEvent;
use arka_domain::shared::ServerId;
use async_trait::async_trait;
use sqlx::SqliteConnection;

use super::RebuildableProjector;
use crate::persistence::Database;
use crate::persistence::codec::{db_err, to_json, ts};
use crate::persistence::model::restore::SummaryJson;
use crate::persistence::repos::load_restore;
use crate::persistence::tx::write;

const NAME: &str = "restores";

/// Keeps `rm_restores` up to date (see the module docs).
#[derive(Debug, Clone)]
pub struct RestoreProjector {
    db: Database,
}

impl RestoreProjector {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

async fn server_names(
    c: &mut SqliteConnection,
    ids: &[ServerId],
) -> Result<HashMap<ServerId, String>, RepoError> {
    let mut names = HashMap::new();
    for id in ids {
        let name: Option<String> = sqlx::query_scalar("SELECT name FROM servers WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&mut *c)
            .await
            .map_err(db_err)?;
        let name = match name {
            Some(n) => Some(n),
            // A removed server: the name the projectors remembered.
            None => sqlx::query_scalar(
                "SELECT name FROM rm_names WHERE kind = 'server' AND id = ? LIMIT 1",
            )
            .bind(id.to_string())
            .fetch_optional(&mut *c)
            .await
            .map_err(db_err)?,
        };
        if let Some(name) = name {
            names.insert(*id, name);
        }
    }
    Ok(names)
}

async fn refresh(c: &mut SqliteConnection, id: &str) -> Result<(), RepoError> {
    let Some(job) = load_restore(c, id).await? else {
        return Ok(());
    };
    let names = server_names(c, &job.servers()).await?;
    let summary = restore_summary(&job, &names);
    sqlx::query(
        "INSERT INTO rm_restores (id, created_at, state, summary_json, updated_at)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (id) DO UPDATE SET state = excluded.state,
            summary_json = excluded.summary_json, updated_at = excluded.updated_at",
    )
    .bind(id)
    .bind(ts(job.created_at()))
    .bind(job.state().as_str())
    .bind(to_json(&SummaryJson::from(&summary))?)
    .bind(ts(job
        .finished_at()
        .or(job.started_at())
        .unwrap_or(job.created_at())))
    .execute(&mut *c)
    .await
    .map_err(db_err)?;
    sqlx::query("DELETE FROM rm_restore_servers WHERE restore_id = ?")
        .bind(id)
        .execute(&mut *c)
        .await
        .map_err(db_err)?;
    for server in job.servers() {
        sqlx::query("INSERT INTO rm_restore_servers (restore_id, server_id) VALUES (?, ?)")
            .bind(id)
            .bind(server.to_string())
            .execute(&mut *c)
            .await
            .map_err(db_err)?;
    }
    Ok(())
}

#[async_trait]
impl Projector for RestoreProjector {
    fn name(&self) -> &'static str {
        NAME
    }

    async fn handle(&self, event: &DomainEvent) -> Result<(), RepoError> {
        let DomainEvent::Restore(event) = event else {
            return Ok(());
        };
        // Phases only change the detail (read from the write table).
        if matches!(
            event,
            arka_domain::restore::RestoreEvent::RestoreItemPhaseStarted { .. }
                | arka_domain::restore::RestoreEvent::RestoreItemPhaseCompleted { .. }
        ) {
            return Ok(());
        }
        let id = event.restore_id().to_string();
        write(&self.db, move |c| {
            Box::pin(async move { refresh(c, &id).await })
        })
        .await
    }
}

#[async_trait]
impl RebuildableProjector for RestoreProjector {
    async fn reset(&self) -> Result<(), RepoError> {
        write(&self.db, |c| {
            Box::pin(async move {
                for table in ["rm_restores", "rm_restore_servers"] {
                    sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table}")))
                        .execute(&mut *c)
                        .await
                        .map_err(db_err)?;
                }
                Ok(())
            })
        })
        .await
    }
}
