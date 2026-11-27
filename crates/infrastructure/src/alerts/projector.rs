//! `AlertsProjector`: `rm_alerts`, the list of the notification centre, from the alert
//! events alone (rebuildable from the outbox: a reinstall with the recovered registry keeps
//! what is pending, SDD §10.10).

use std::collections::BTreeMap;

use arka_application::ports::RepoError;
use arka_application::projections::Projector;
use arka_domain::DomainEvent;
use arka_domain::ops::{AlertEvent, ResolvedBy};
use arka_domain::shared::AlertId;
use async_trait::async_trait;

use crate::persistence::codec::{db_err, to_json, ts};
use crate::persistence::tx::write;
use crate::persistence::{Database, RebuildableProjector};

const NAME: &str = "alerts";

/// See the module docs.
#[derive(Debug, Clone)]
pub struct AlertsProjector {
    db: Database,
}

impl AlertsProjector {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

/// The lowercase names and reason an alert is searched by.
fn search_text(params: &BTreeMap<String, String>) -> String {
    params
        .iter()
        .filter(|(k, _)| !k.ends_with("Id"))
        .map(|(_, v)| v.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ")
}

fn ids(alert_ids: &[AlertId]) -> Vec<String> {
    alert_ids.iter().map(ToString::to_string).collect()
}

#[async_trait]
impl Projector for AlertsProjector {
    fn name(&self) -> &'static str {
        NAME
    }

    #[allow(clippy::too_many_lines)]
    async fn handle(&self, event: &DomainEvent) -> Result<(), RepoError> {
        let DomainEvent::Alert(event) = event else {
            return Ok(());
        };
        match event {
            AlertEvent::AlertRaised {
                alert_id,
                kind,
                severity,
                subject,
                params,
                occurred_at,
            } => {
                let id = alert_id.to_string();
                let (kind, severity) = (kind.as_str(), severity.as_str());
                let subject_kind = subject.kind();
                let subject_id = subject.key();
                let server = subject.server().map(|s| s.to_string());
                let plan = subject.plan().map(|p| p.to_string());
                let destination = subject.destination().map(|d| d.to_string());
                let search = search_text(params);
                let params = to_json(params)?;
                let at = ts(*occurred_at);
                write(&self.db, move |c| {
                    Box::pin(async move {
                        sqlx::query(
                            "INSERT OR REPLACE INTO rm_alerts (id, kind, severity, subject_kind,
                                subject_id, server_id, plan_id, destination_id, params_json,
                                search_text, first_at, last_at, count, state, resolved_at,
                                resolved_by, read_at)
                             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, 'open', NULL, NULL,
                                NULL)",
                        )
                        .bind(&id)
                        .bind(kind)
                        .bind(severity)
                        .bind(subject_kind)
                        .bind(&subject_id)
                        .bind(&server)
                        .bind(&plan)
                        .bind(&destination)
                        .bind(&params)
                        .bind(&search)
                        .bind(&at)
                        .bind(&at)
                        .execute(&mut *c)
                        .await
                        .map_err(db_err)?;
                        Ok(())
                    })
                })
                .await
            }
            AlertEvent::AlertRepeated {
                alert_id,
                severity,
                params,
                count,
                occurred_at,
                ..
            } => {
                let id = alert_id.to_string();
                let severity = severity.as_str();
                let search = search_text(params);
                let params = to_json(params)?;
                let at = ts(*occurred_at);
                let count = i64::from(*count);
                write(&self.db, move |c| {
                    Box::pin(async move {
                        sqlx::query(
                            "UPDATE rm_alerts SET severity = ?, params_json = ?, search_text = ?,
                                last_at = MAX(last_at, ?), count = ?, read_at = NULL
                             WHERE id = ?",
                        )
                        .bind(severity)
                        .bind(&params)
                        .bind(&search)
                        .bind(&at)
                        .bind(count)
                        .bind(&id)
                        .execute(&mut *c)
                        .await
                        .map_err(db_err)?;
                        Ok(())
                    })
                })
                .await
            }
            AlertEvent::AlertResolved {
                alert_id,
                by,
                occurred_at,
                ..
            } => {
                let id = alert_id.to_string();
                let at = ts(*occurred_at);
                let by_str = by.as_str();
                // Resolved by hand: the user saw it.
                let read = (*by == ResolvedBy::Manual).then(|| at.clone());
                write(&self.db, move |c| {
                    Box::pin(async move {
                        sqlx::query(
                            "UPDATE rm_alerts SET state = 'resolved', resolved_at = ?,
                                resolved_by = ?, read_at = COALESCE(read_at, ?)
                             WHERE id = ?",
                        )
                        .bind(&at)
                        .bind(by_str)
                        .bind(&read)
                        .bind(&id)
                        .execute(&mut *c)
                        .await
                        .map_err(db_err)?;
                        Ok(())
                    })
                })
                .await
            }
            AlertEvent::AlertsRead {
                alert_ids,
                occurred_at,
            } => {
                let ids = ids(alert_ids);
                let at = ts(*occurred_at);
                write(&self.db, move |c| {
                    Box::pin(async move {
                        for id in &ids {
                            sqlx::query(
                                "UPDATE rm_alerts SET read_at = COALESCE(read_at, ?) WHERE id = ?",
                            )
                            .bind(&at)
                            .bind(id)
                            .execute(&mut *c)
                            .await
                            .map_err(db_err)?;
                        }
                        Ok(())
                    })
                })
                .await
            }
            AlertEvent::AlertsCleared { alert_ids, .. } => {
                let ids = ids(alert_ids);
                write(&self.db, move |c| {
                    Box::pin(async move {
                        for id in &ids {
                            sqlx::query("DELETE FROM rm_alerts WHERE id = ?")
                                .bind(id)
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
    }
}

#[async_trait]
impl RebuildableProjector for AlertsProjector {
    async fn reset(&self) -> Result<(), RepoError> {
        write(&self.db, |c| {
            Box::pin(async move {
                sqlx::query("DELETE FROM rm_alerts")
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }
}
