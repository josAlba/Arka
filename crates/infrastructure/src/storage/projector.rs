//! `StorageProjector`: the copies of each version in `rm_versions.copies_json` and the counts
//! of every destination in `rm_destinations`. Both are recomputed from the write side
//! (`version_copies`, `destinations`, `plans`), so the projection is idempotent and can be
//! rebuilt.

use arka_application::ports::RepoError;
use arka_application::projections::Projector;
use arka_domain::DomainEvent;
use arka_domain::shared::VersionId;
use arka_time::Timestamp;
use async_trait::async_trait;
use sqlx::SqliteConnection;

use crate::persistence::codec::{db_err, from_json, ts};
use crate::persistence::tx::write;
use crate::persistence::{Database, RebuildableProjector};

const NAME: &str = "storage";

/// See the module docs.
#[derive(Debug, Clone)]
pub struct StorageProjector {
    db: Database,
}

impl StorageProjector {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

/// The version whose copies changed.
fn version_of(event: &DomainEvent) -> Option<VersionId> {
    use DomainEvent as E;
    use arka_domain::storage::StorageEvent as S;
    match event {
        // The catalog writes the row of a version once its run succeeded.
        E::RunSucceeded { version_id, .. }
        | E::VersionRecorded { version_id, .. }
        | E::VersionPinned { version_id, .. }
        | E::VersionUnpinned { version_id, .. }
        | E::VersionDeleted { version_id, .. }
        | E::VersionVerified { version_id, .. }
        | E::VersionCorruptDetected { version_id, .. }
        | E::VersionMissingDetected { version_id, .. }
        | E::Storage(
            S::VersionCopyStored { version_id, .. }
            | S::VersionCopyPending { version_id, .. }
            | S::VersionCopyFailed { version_id, .. }
            | S::VersionCopyDeleted { version_id, .. },
        ) => Some(*version_id),
        _ => None,
    }
}

/// Whether the counts of the destinations may have changed.
const fn touches_destinations(event: &DomainEvent) -> bool {
    use DomainEvent as E;
    matches!(
        event,
        E::Storage(_)
            | E::TargetsChanged { .. }
            | E::PlanCreated { .. }
            | E::PlanDeleted { .. }
            | E::VersionRecorded { .. }
            | E::VersionDeleted { .. }
            | E::VersionVerified { .. }
            | E::VersionCorruptDetected { .. }
            | E::VersionMissingDetected { .. }
    )
}

pub(crate) async fn refresh_copies(
    c: &mut SqliteConnection,
    version: &str,
) -> Result<(), RepoError> {
    sqlx::query(
        "UPDATE rm_versions SET copies_json = COALESCE((
            SELECT json_group_array(json_object(
                'destination', c.destination_id, 'role', c.role, 'state', c.state,
                'storedSize', c.stored_size, 'storedAt', c.stored_at,
                'pendingSince', c.pending_since, 'message', c.error_message,
                'sealed', c.key_id IS NOT NULL))
            FROM version_copies c WHERE c.version_id = rm_versions.id), '[]')
         WHERE id = ?",
    )
    .bind(version)
    .execute(&mut *c)
    .await
    .map_err(db_err)?;
    Ok(())
}

#[derive(serde::Deserialize)]
struct TargetJson {
    destination: String,
    role: String,
}

/// Recomputes `rm_destinations` (a few destinations: cheap).
async fn refresh_destinations(c: &mut SqliteConnection) -> Result<(), RepoError> {
    let destinations: Vec<(String,)> = sqlx::query_as(
        "SELECT id FROM destinations WHERE removed = 0
         ORDER BY (kind = 'thisMac') DESC, created_at, id",
    )
    .fetch_all(&mut *c)
    .await
    .map_err(db_err)?;
    let plans: Vec<(String,)> = sqlx::query_as("SELECT targets_json FROM plans WHERE deleted = 0")
        .fetch_all(&mut *c)
        .await
        .map_err(db_err)?;
    let mut usage: std::collections::HashMap<String, (i64, i64)> = std::collections::HashMap::new();
    for (raw,) in plans {
        let targets: Vec<TargetJson> = from_json(&raw)?;
        if targets.is_empty() {
            let e = usage
                .entry(arka_domain::storage::THIS_MAC_DESTINATION.to_string())
                .or_default();
            e.0 += 1;
            e.1 += 1;
        }
        for t in targets {
            let e = usage.entry(t.destination).or_default();
            e.0 += 1;
            if t.role == "primary" {
                e.1 += 1;
            }
        }
    }
    sqlx::query("DELETE FROM rm_destinations")
        .execute(&mut *c)
        .await
        .map_err(db_err)?;
    let now = ts(Timestamp::now());
    for (position, (id,)) in destinations.into_iter().enumerate() {
        let (plans, primary_of) = usage.get(&id).copied().unwrap_or_default();
        sqlx::query(
            "INSERT INTO rm_destinations (id, position, versions, used_bytes, pending, failed,
                                          last_delivery_at, plans, primary_of, updated_at)
             SELECT ?, ?,
                COALESCE(SUM(CASE WHEN c.state = 'available' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN c.state = 'available' THEN c.stored_size ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN c.state = 'pending' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN c.state = 'failed' THEN 1 ELSE 0 END), 0),
                MAX(CASE WHEN c.state = 'available' THEN c.stored_at END),
                ?, ?, ?
             FROM version_copies c JOIN versions v ON v.id = c.version_id
             WHERE c.destination_id = ? AND v.status <> 'deleted'",
        )
        .bind(&id)
        .bind(i64::try_from(position).unwrap_or(i64::MAX))
        .bind(plans)
        .bind(primary_of)
        .bind(&now)
        .bind(&id)
        .execute(&mut *c)
        .await
        .map_err(db_err)?;
    }
    Ok(())
}

#[async_trait]
impl Projector for StorageProjector {
    fn name(&self) -> &'static str {
        NAME
    }

    async fn handle(&self, event: &DomainEvent) -> Result<(), RepoError> {
        let version = version_of(event).map(|v| v.to_string());
        let destinations = touches_destinations(event);
        if version.is_none() && !destinations {
            return Ok(());
        }
        write(&self.db, move |c| {
            Box::pin(async move {
                if let Some(v) = version {
                    refresh_copies(c, &v).await?;
                }
                if destinations {
                    refresh_destinations(c).await?;
                }
                Ok(())
            })
        })
        .await
    }
}

#[async_trait]
impl RebuildableProjector for StorageProjector {
    async fn reset(&self) -> Result<(), RepoError> {
        write(&self.db, |c| {
            Box::pin(async move {
                sqlx::query("DELETE FROM rm_destinations")
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                sqlx::query("UPDATE rm_versions SET copies_json = '[]'")
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }
}
