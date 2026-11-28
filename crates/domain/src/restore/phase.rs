//! Phases of a restore item (SDD §10.7).

use std::fmt;

use chrono::{DateTime, Utc};

use crate::execution::PhaseOutcome;
use crate::shared::ByteSize;

/// A phase of the restore pipeline, in execution order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RestorePhase {
    /// The version exists and is readable; the destination is reachable and writable.
    Preparing,
    /// A backup of the current state of the resource, before touching it.
    SafetyBackup,
    /// The version is read from its destination (or downloaded to the staging area).
    Fetching,
    /// SHA-256 against the registry and CRC of every entry, before touching the target.
    Verifying,
    /// The dump is executed, or the files are written.
    Restoring,
    /// Rows or files against the manifest.
    Validating,
    /// Always: temporary files, and the database Arka created if a `CreateNew` failed.
    Cleanup,
}

impl RestorePhase {
    pub const ALL: [Self; 7] = [
        Self::Preparing,
        Self::SafetyBackup,
        Self::Fetching,
        Self::Verifying,
        Self::Restoring,
        Self::Validating,
        Self::Cleanup,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::SafetyBackup => "safety_backup",
            Self::Fetching => "fetching",
            Self::Verifying => "verifying",
            Self::Restoring => "restoring",
            Self::Validating => "validating",
            Self::Cleanup => "cleanup",
        }
    }

    /// Spanish name (logs and activity).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Preparing => "Preparación",
            Self::SafetyBackup => "Copia previa",
            Self::Fetching => "Lectura de la versión",
            Self::Verifying => "Verificación",
            Self::Restoring => "Restauración",
            Self::Validating => "Validación",
            Self::Cleanup => "Limpieza",
        }
    }
}

impl fmt::Display for RestorePhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One phase of one item: when it ran, how much it moved and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePhaseRecord {
    phase: RestorePhase,
    started_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
    bytes: ByteSize,
    items: u64,
    outcome: Option<PhaseOutcome>,
}

impl RestorePhaseRecord {
    pub(crate) const fn started(phase: RestorePhase, at: DateTime<Utc>) -> Self {
        Self {
            phase,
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
        phase: RestorePhase,
        started_at: DateTime<Utc>,
        finished_at: Option<DateTime<Utc>>,
        bytes: ByteSize,
        items: u64,
        outcome: Option<PhaseOutcome>,
    ) -> Self {
        Self {
            phase,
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
    pub const fn phase(&self) -> RestorePhase {
        self.phase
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
