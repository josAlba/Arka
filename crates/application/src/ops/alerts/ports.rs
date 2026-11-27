//! Ports of the notification centre (SDD §10.10, §13 `alerts`, `rm_alerts`).

use std::collections::BTreeMap;

use arka_domain::ops::{Alert, AlertKind, AlertSignal, AlertSubject, ResolvedBy, Severity};
use arka_domain::shared::{AlertId, DestinationId, PlanId, ServerId};
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::error::AppError;
use crate::ports::{PageRequest, RepoError};

/// `Alert` (`alerts`): the aggregate and its events in one transaction.
#[async_trait]
pub trait AlertRepository: Send + Sync {
    async fn get(&self, id: AlertId) -> Result<Option<Alert>, RepoError>;
    /// The open alert of a kind and a subject (at most one: they are grouped).
    async fn find_open(
        &self,
        kind: AlertKind,
        subject: &AlertSubject,
    ) -> Result<Option<Alert>, RepoError>;
    /// Every open alert.
    async fn list_open(&self) -> Result<Vec<Alert>, RepoError>;
    /// Every unread alert (open or resolved).
    async fn list_unread(&self) -> Result<Vec<Alert>, RepoError>;
    /// Resolved alerts, those resolved before `before` if given. Open ones never.
    async fn resolved(&self, before: Option<DateTime<Utc>>) -> Result<Vec<AlertId>, RepoError>;
    async fn save(&self, alert: &mut Alert) -> Result<(), RepoError>;
    /// Deletes resolved alerts (the caller records `AlertsCleared`).
    async fn remove(&self, ids: &[AlertId]) -> Result<(), RepoError>;
}

/// Filters of the list (all optional).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlertFilter {
    /// Only open alerts ("Abiertas").
    pub open_only: bool,
    pub unread_only: bool,
    pub kinds: Vec<AlertKind>,
    pub severities: Vec<Severity>,
    pub server_id: Option<ServerId>,
    /// Only these servers (a server group); `None` = any. An empty list matches nothing.
    pub server_ids: Option<Vec<ServerId>>,
    pub plan_id: Option<PlanId>,
    pub destination_id: Option<DestinationId>,
    /// Case-insensitive, over the names and the reason.
    pub search: Option<String>,
    /// Resolved alerts older than this are not listed (90 days).
    pub resolved_after: Option<DateTime<Utc>>,
}

/// One alert as projected in `rm_alerts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertRow {
    pub id: AlertId,
    pub kind: AlertKind,
    pub severity: Severity,
    pub subject_kind: String,
    pub subject_id: String,
    pub server_id: Option<ServerId>,
    pub plan_id: Option<PlanId>,
    pub destination_id: Option<DestinationId>,
    pub params: BTreeMap<String, String>,
    pub first_at: DateTime<Utc>,
    pub last_at: DateTime<Utc>,
    pub count: u32,
    pub resolved: Option<(DateTime<Utc>, ResolvedBy)>,
    pub read_at: Option<DateTime<Utc>>,
}

/// Counts for the bell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AlertCounts {
    pub unread: u64,
    pub unread_critical: u64,
    pub open: u64,
    pub open_critical: u64,
    pub open_warning: u64,
}

/// `rm_alerts`.
#[async_trait]
pub trait AlertReader: Send + Sync {
    /// Newest (`last_at`) first, and the total.
    async fn list(
        &self,
        filter: &AlertFilter,
        page: PageRequest,
    ) -> Result<(Vec<AlertRow>, u64), RepoError>;
    async fn counts(&self, resolved_after: DateTime<Utc>) -> Result<AlertCounts, RepoError>;
}

/// Applies the signals of the policy (`ApplyAlertSignals` through the bus).
#[async_trait]
pub trait AlertSignalSink: Send + Sync {
    async fn apply(&self, signals: Vec<AlertSignal>) -> Result<(), AppError>;
    /// Deletes the resolved alerts older than the retention.
    async fn purge(&self, older_than_days: u32) -> Result<(), AppError>;
}
