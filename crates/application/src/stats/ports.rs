//! The read side of the charts (`rm_plan_stats`, `rm_storage_history`).

use arka_domain::shared::{DestinationId, PlanId, RunId, ServerId, VersionId};
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::ports::RepoError;

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunEnd {
    Succeeded,
    Failed,
    Cancelled,
}

impl RunEnd {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// A finished run of a task (`rm_plan_stats`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRunRow {
    pub run_id: RunId,
    pub plan_id: PlanId,
    pub server_id: ServerId,
    pub finished_at: DateTime<Utc>,
    pub outcome: RunEnd,
    /// `manual`, `scheduled` or `retry`.
    pub trigger: String,
    pub duration_ms: u64,
    /// Time spent in each phase (every attempt), in pipeline order.
    pub phases: Vec<(String, u64)>,
    /// Sizes of the version it produced.
    pub original_bytes: Option<u64>,
    pub stored_bytes: Option<u64>,
    pub warnings: u32,
}

/// A version kept (or once kept) in a destination (`rm_storage_history`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCopyRow {
    pub destination_id: DestinationId,
    pub version_id: VersionId,
    pub plan_id: PlanId,
    pub server_id: ServerId,
    pub bytes: u64,
    pub stored_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
}

#[async_trait]
pub trait StatsReader: Send + Sync {
    /// The runs of `plan` finished at or after `since`, oldest first.
    async fn plan_runs(
        &self,
        plan: PlanId,
        since: DateTime<Utc>,
    ) -> Result<Vec<PlanRunRow>, RepoError>;

    /// The copies of `destination` still kept at `since` (never deleted, or deleted after it),
    /// oldest first.
    async fn stored_copies(
        &self,
        destination: DestinationId,
        since: DateTime<Utc>,
    ) -> Result<Vec<StoredCopyRow>, RepoError>;
}
