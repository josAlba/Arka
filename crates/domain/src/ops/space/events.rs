//! Domain events of the space watch (SDD §10.9). They travel as
//! [`crate::DomainEvent::Space`].

use chrono::{DateTime, Utc};

use super::{LowSpacePolicy, Shortfall, SpaceLevel, SpacePath, SpaceSubject, WatchedPath};
use crate::shared::ByteSize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpaceEvent {
    /// A complete observation of a subject (the read model `rm_space`). Not written to the
    /// activity log and never an alert: only its transitions are.
    SpaceObserved {
        subject: SpaceSubject,
        paths: Vec<WatchedPath>,
        occurred_at: DateTime<Utc>,
    },
    /// A path entered, changed or left `Low`/`Critical` (`to = Unknown`: no longer watched).
    SpaceLevelChanged {
        subject: SpaceSubject,
        path: SpacePath,
        from: SpaceLevel,
        to: SpaceLevel,
        free: Option<ByteSize>,
        total: Option<ByteSize>,
        shortfall: Option<Shortfall>,
        occurred_at: DateTime<Utc>,
    },
    /// The watch was turned on or off, or its thresholds changed (configuration audit).
    SpaceWatchChanged {
        subject: SpaceSubject,
        enabled: bool,
        policy: Option<LowSpacePolicy>,
        occurred_at: DateTime<Utc>,
    },
}

impl SpaceEvent {
    #[must_use]
    pub const fn occurred_at(&self) -> DateTime<Utc> {
        match self {
            Self::SpaceObserved { occurred_at, .. }
            | Self::SpaceLevelChanged { occurred_at, .. }
            | Self::SpaceWatchChanged { occurred_at, .. } => *occurred_at,
        }
    }

    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::SpaceObserved { .. } => "SpaceObserved",
            Self::SpaceLevelChanged { .. } => "SpaceLevelChanged",
            Self::SpaceWatchChanged { .. } => "SpaceWatchChanged",
        }
    }

    #[must_use]
    pub const fn subject(&self) -> SpaceSubject {
        match self {
            Self::SpaceObserved { subject, .. }
            | Self::SpaceLevelChanged { subject, .. }
            | Self::SpaceWatchChanged { subject, .. } => *subject,
        }
    }
}
