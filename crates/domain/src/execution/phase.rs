//! Pipeline phases of a run (SDD §10.2).

use std::fmt;

use chrono::{DateTime, Utc};

use crate::shared::ByteSize;

/// A phase of the backup pipeline, in execution order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RunPhase {
    Preparing,
    Extracting,
    Compressing,
    Verifying,
    /// Delivery of the verified version to the destinations (ADR-011).
    Storing,
    Cataloging,
    Retention,
    Cleanup,
}

impl RunPhase {
    pub const ALL: [Self; 8] = [
        Self::Preparing,
        Self::Extracting,
        Self::Compressing,
        Self::Verifying,
        Self::Storing,
        Self::Cataloging,
        Self::Retention,
        Self::Cleanup,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Extracting => "extracting",
            Self::Compressing => "compressing",
            Self::Verifying => "verifying",
            Self::Storing => "storing",
            Self::Cataloging => "cataloging",
            Self::Retention => "retention",
            Self::Cleanup => "cleanup",
        }
    }
}

impl fmt::Display for RunPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How a phase ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PhaseOutcome {
    Completed,
    Failed,
    Cancelled,
}

impl PhaseOutcome {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// One phase of one attempt: when it ran, how much it moved and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhaseRecord {
    phase: RunPhase,
    attempt: u8,
    started_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
    bytes: ByteSize,
    items: u64,
    outcome: Option<PhaseOutcome>,
}

impl PhaseRecord {
    pub(crate) const fn started(phase: RunPhase, attempt: u8, at: DateTime<Utc>) -> Self {
        Self {
            phase,
            attempt,
            started_at: at,
            finished_at: None,
            bytes: ByteSize::ZERO,
            items: 0,
            outcome: None,
        }
    }

    /// Rehydrates a record from storage. **Only for repositories.**
    #[must_use]
    pub const fn restore(
        phase: RunPhase,
        attempt: u8,
        started_at: DateTime<Utc>,
        finished_at: Option<DateTime<Utc>>,
        bytes: ByteSize,
        items: u64,
        outcome: Option<PhaseOutcome>,
    ) -> Self {
        Self {
            phase,
            attempt,
            started_at,
            finished_at,
            bytes,
            items,
            outcome,
        }
    }

    pub(crate) const fn finish(
        &mut self,
        outcome: PhaseOutcome,
        bytes: ByteSize,
        items: u64,
        at: DateTime<Utc>,
    ) {
        self.outcome = Some(outcome);
        self.bytes = bytes;
        self.items = items;
        self.finished_at = Some(at);
    }

    #[must_use]
    pub const fn phase(&self) -> RunPhase {
        self.phase
    }

    #[must_use]
    pub const fn attempt(&self) -> u8 {
        self.attempt
    }

    #[must_use]
    pub const fn started_at(&self) -> DateTime<Utc> {
        self.started_at
    }

    #[must_use]
    pub const fn finished_at(&self) -> Option<DateTime<Utc>> {
        self.finished_at
    }

    #[must_use]
    pub const fn bytes(&self) -> ByteSize {
        self.bytes
    }

    #[must_use]
    pub const fn items(&self) -> u64 {
        self.items
    }

    #[must_use]
    pub const fn outcome(&self) -> Option<PhaseOutcome> {
        self.outcome
    }

    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.outcome.is_none()
    }

    #[must_use]
    pub fn is_completed(&self) -> bool {
        self.outcome == Some(PhaseOutcome::Completed)
    }
}
