//! Ops context: what needs attention.
//!
//! - [`space`]: the free space of the servers, of this computer and (wave 2B) of the
//!   destinations (SDD §10.9): the [`LowSpacePolicy`], the pure [`SpaceAssessor`] with its
//!   hysteresis and the [`SpaceWatch`] aggregate, which only emits on level transitions.
//! - [`alerts`]: the notification centre (SDD §10.10): the [`Alert`] aggregate (open, repeat,
//!   resolve, read) and the pure, stateful [`AlertPolicy`] that turns domain events into
//!   [`AlertSignal`]s.

pub mod alerts;
pub mod space;

pub use alerts::{
    Alert, AlertEvent, AlertKind, AlertParams, AlertParts, AlertPolicy, AlertSignal, AlertState,
    AlertSubject, EventFacts, ResolvedBy, Severity,
};
pub use space::{
    LowSpacePolicy, PathObservation, Shortfall, SpaceAssessment, SpaceAssessor, SpaceEvent,
    SpaceLevel, SpacePath, SpaceReading, SpaceSubject, SpaceSubjectKind, SpaceThreshold,
    SpaceUnavailable, SpaceWatch, SpaceWatchParts, UpcomingCopy, WatchedPath,
};
