//! In-memory `AlertRepository` that is also its own `AlertReader` (the read model follows
//! the aggregates at once).

use std::sync::Mutex;

use arka_domain::DomainEvent;
use arka_domain::ops::{Alert, AlertKind, AlertParts, AlertState, AlertSubject};
use arka_domain::shared::AlertId;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::super::alerts::ports::{
    AlertCounts, AlertFilter, AlertReader, AlertRepository, AlertRow,
};
use super::super::lock;
use crate::ports::{PageRequest, RepoError};

/// See the module docs.
#[derive(Debug, Default)]
pub struct MemoryAlertRepository {
    items: Mutex<Vec<Alert>>,
    events: Mutex<Vec<DomainEvent>>,
}

fn copy(a: &Alert, version: u64) -> Alert {
    Alert::restore(AlertParts {
        id: a.id(),
        kind: a.kind(),
        severity: a.severity(),
        subject: a.subject().clone(),
        params: a.params().clone(),
        first_at: a.first_at(),
        last_at: a.last_at(),
        count: a.count(),
        state: a.state(),
        read_at: a.read_at(),
        version,
    })
}

impl MemoryAlertRepository {
    #[must_use]
    pub fn all(&self) -> Vec<Alert> {
        lock(&self.items)
            .iter()
            .map(|a| copy(a, a.version()))
            .collect()
    }

    /// The events the saves stored, by name.
    #[must_use]
    pub fn events_named(&self, name: &str) -> usize {
        lock(&self.events)
            .iter()
            .filter(|e| e.name() == name)
            .count()
    }

    /// The open alert of a kind, if any.
    #[must_use]
    pub fn open(&self, kind: AlertKind) -> Option<Alert> {
        self.all()
            .into_iter()
            .find(|a| a.kind() == kind && a.is_open())
    }
}

#[async_trait]
impl AlertRepository for MemoryAlertRepository {
    async fn get(&self, id: AlertId) -> Result<Option<Alert>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .find(|a| a.id() == id)
            .map(|a| copy(a, a.version())))
    }

    async fn find_open(
        &self,
        kind: AlertKind,
        subject: &AlertSubject,
    ) -> Result<Option<Alert>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .find(|a| a.kind() == kind && a.subject() == subject && a.is_open())
            .map(|a| copy(a, a.version())))
    }

    async fn list_open(&self) -> Result<Vec<Alert>, RepoError> {
        Ok(self.all().into_iter().filter(Alert::is_open).collect())
    }

    async fn list_unread(&self) -> Result<Vec<Alert>, RepoError> {
        Ok(self
            .all()
            .into_iter()
            .filter(|a| a.read_at().is_none())
            .collect())
    }

    async fn resolved(&self, before: Option<DateTime<Utc>>) -> Result<Vec<AlertId>, RepoError> {
        Ok(self
            .all()
            .into_iter()
            .filter(|a| match a.state() {
                AlertState::Resolved { at, .. } => before.is_none_or(|b| at < b),
                AlertState::Open => false,
            })
            .map(|a| a.id())
            .collect())
    }

    async fn save(&self, alert: &mut Alert) -> Result<(), RepoError> {
        let mut items = lock(&self.items);
        let version = alert.version() + 1;
        let stored = copy(alert, version);
        match items.iter_mut().find(|a| a.id() == alert.id()) {
            Some(existing) => {
                if existing.version() != alert.version() {
                    return Err(RepoError::Conflict {
                        entity: "alert",
                        id: alert.id().to_string(),
                    });
                }
                *existing = stored;
            }
            None => items.push(stored),
        }
        alert.set_version(version);
        lock(&self.events).extend(alert.pull_events());
        Ok(())
    }

    async fn remove(&self, ids: &[AlertId]) -> Result<(), RepoError> {
        lock(&self.items).retain(|a| !ids.contains(&a.id()));
        Ok(())
    }
}

fn row(a: &Alert) -> AlertRow {
    AlertRow {
        id: a.id(),
        kind: a.kind(),
        severity: a.severity(),
        subject_kind: a.subject().kind().to_owned(),
        subject_id: a.subject().key(),
        server_id: a.subject().server(),
        plan_id: a.subject().plan(),
        destination_id: a.subject().destination(),
        params: a.params().clone(),
        first_at: a.first_at(),
        last_at: a.last_at(),
        count: a.count(),
        resolved: match a.state() {
            AlertState::Resolved { at, by } => Some((at, by)),
            AlertState::Open => None,
        },
        read_at: a.read_at(),
    }
}

#[async_trait]
impl AlertReader for MemoryAlertRepository {
    async fn list(
        &self,
        filter: &AlertFilter,
        page: PageRequest,
    ) -> Result<(Vec<AlertRow>, u64), RepoError> {
        let mut rows: Vec<AlertRow> = self
            .all()
            .iter()
            .map(row)
            .filter(|r| !filter.open_only || r.resolved.is_none())
            .filter(|r| !filter.unread_only || r.read_at.is_none())
            .filter(|r| filter.kinds.is_empty() || filter.kinds.contains(&r.kind))
            .filter(|r| filter.severities.is_empty() || filter.severities.contains(&r.severity))
            .filter(|r| filter.server_id.is_none() || r.server_id == filter.server_id)
            .filter(|r| {
                filter
                    .server_ids
                    .as_ref()
                    .is_none_or(|ids| r.server_id.is_some_and(|s| ids.contains(&s)))
            })
            .filter(|r| filter.plan_id.is_none() || r.plan_id == filter.plan_id)
            .filter(|r| {
                filter.destination_id.is_none() || r.destination_id == filter.destination_id
            })
            .filter(|r| {
                filter.search.as_ref().is_none_or(|q| {
                    let q = q.to_lowercase();
                    r.params.values().any(|v| v.to_lowercase().contains(&q))
                })
            })
            .filter(|r| match (r.resolved, filter.resolved_after) {
                (Some((at, _)), Some(after)) => at >= after,
                _ => true,
            })
            .collect();
        rows.sort_by(|a, b| b.last_at.cmp(&a.last_at).then(b.id.cmp(&a.id)));
        let total = rows.len() as u64;
        let skip = usize::try_from(page.offset()).unwrap_or(usize::MAX);
        let take = usize::try_from(page.page_size).unwrap_or(usize::MAX);
        Ok((rows.into_iter().skip(skip).take(take).collect(), total))
    }

    async fn counts(&self, resolved_after: DateTime<Utc>) -> Result<AlertCounts, RepoError> {
        let mut c = AlertCounts::default();
        for r in self.all().iter().map(row) {
            if r.resolved.is_some_and(|(at, _)| at < resolved_after) {
                continue;
            }
            let critical = r.severity == arka_domain::ops::Severity::Critical;
            if r.read_at.is_none() {
                c.unread += 1;
                c.unread_critical += u64::from(critical);
            }
            if r.resolved.is_none() {
                c.open += 1;
                c.open_critical += u64::from(critical);
                c.open_warning += u64::from(r.severity == arka_domain::ops::Severity::Warning);
            }
        }
        Ok(c)
    }
}
