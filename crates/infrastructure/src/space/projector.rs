//! `SpaceProjector`: `rm_space`, the last measure of every path, from `SpaceObserved` (a
//! complete observation replaces the rows of its subject). A disabled watch and a removed
//! server leave no rows.

use arka_application::ports::RepoError;
use arka_application::projections::Projector;
use arka_domain::DomainEvent;
use arka_domain::ops::{SpaceEvent, SpaceSubject, WatchedPath};
use async_trait::async_trait;
use sqlx::SqliteConnection;

use super::model::ShortfallJson;
use crate::persistence::codec::{db_err, int, to_json, ts};
use crate::persistence::tx::write;
use crate::persistence::{Database, RebuildableProjector};

const NAME: &str = "space";

/// See the module docs.
#[derive(Debug, Clone)]
pub struct SpaceProjector {
    db: Database,
}

impl SpaceProjector {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

async fn clear(c: &mut SqliteConnection, kind: &str, id: &str) -> Result<(), RepoError> {
    sqlx::query("DELETE FROM rm_space WHERE subject_kind = ? AND subject_id = ?")
        .bind(kind)
        .bind(id)
        .execute(&mut *c)
        .await
        .map_err(db_err)?;
    Ok(())
}

struct Row {
    path: String,
    position: i64,
    total: Option<i64>,
    free: Option<i64>,
    level: &'static str,
    fits: bool,
    shortfall: Option<String>,
    reason: Option<&'static str>,
    reason_message: Option<String>,
    measured_at: Option<String>,
}

fn row(position: usize, p: &WatchedPath) -> Result<Row, RepoError> {
    Ok(Row {
        path: p.path.to_string(),
        position: i64::try_from(position).unwrap_or(i64::MAX),
        total: p
            .reading
            .and_then(|r| r.total())
            .map(|t| int(t.bytes()))
            .transpose()?,
        free: p.reading.map(|r| int(r.free().bytes())).transpose()?,
        level: p.level.as_str(),
        fits: p.shortfall.is_none(),
        shortfall: p
            .shortfall
            .as_ref()
            .map(|s| to_json(&ShortfallJson::from(s)))
            .transpose()?,
        reason: p.unavailable.as_ref().map(|u| u.code()),
        reason_message: p
            .unavailable
            .as_ref()
            .and_then(|u| u.message())
            .map(str::to_owned),
        measured_at: p.measured_at.map(ts),
    })
}

#[async_trait]
impl Projector for SpaceProjector {
    fn name(&self) -> &'static str {
        NAME
    }

    async fn handle(&self, event: &DomainEvent) -> Result<(), RepoError> {
        match event {
            DomainEvent::Space(SpaceEvent::SpaceObserved {
                subject,
                paths,
                occurred_at,
            }) => {
                let (kind, id) = (subject.kind().as_str(), subject.key());
                let observed_at = ts(*occurred_at);
                let rows = paths
                    .iter()
                    .enumerate()
                    .map(|(i, p)| row(i, p))
                    .collect::<Result<Vec<_>, _>>()?;
                write(&self.db, move |c| {
                    Box::pin(async move {
                        clear(c, kind, &id).await?;
                        for r in rows {
                            sqlx::query(
                                "INSERT INTO rm_space (subject_kind, subject_id, path, position,
                                    total, free, level, next_copy_fits, shortfall_json, reason,
                                    reason_message, measured_at, observed_at)
                                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                            )
                            .bind(kind)
                            .bind(&id)
                            .bind(&r.path)
                            .bind(r.position)
                            .bind(r.total)
                            .bind(r.free)
                            .bind(r.level)
                            .bind(r.fits)
                            .bind(&r.shortfall)
                            .bind(r.reason)
                            .bind(&r.reason_message)
                            .bind(&r.measured_at)
                            .bind(&observed_at)
                            .execute(&mut *c)
                            .await
                            .map_err(db_err)?;
                        }
                        Ok(())
                    })
                })
                .await
            }
            DomainEvent::Space(SpaceEvent::SpaceWatchChanged {
                subject,
                enabled: false,
                ..
            }) => {
                let (kind, id) = (subject.kind().as_str(), subject.key());
                write(&self.db, move |c| {
                    Box::pin(async move { clear(c, kind, &id).await })
                })
                .await
            }
            DomainEvent::ServerRemoved { server_id, .. } => {
                let subject = SpaceSubject::Server(*server_id);
                let (kind, id) = (subject.kind().as_str(), subject.key());
                write(&self.db, move |c| {
                    Box::pin(async move { clear(c, kind, &id).await })
                })
                .await
            }
            _ => Ok(()),
        }
    }
}

#[async_trait]
impl RebuildableProjector for SpaceProjector {
    async fn reset(&self) -> Result<(), RepoError> {
        write(&self.db, |c| {
            Box::pin(async move {
                sqlx::query("DELETE FROM rm_space")
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }
}
