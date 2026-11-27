//! Free space of the servers, of this computer and of the destinations (SDD §10.9).

mod assessor;
mod events;
mod values;
mod watch;

pub use assessor::{SpaceAssessment, SpaceAssessor};
pub use events::SpaceEvent;
pub use values::{
    LowSpacePolicy, Shortfall, SpaceLevel, SpacePath, SpaceReading, SpaceSubject, SpaceSubjectKind,
    SpaceThreshold, SpaceUnavailable, THIS_MAC_KEY, UpcomingCopy,
};
pub use watch::{PathObservation, SpaceWatch, SpaceWatchParts, WatchedPath};
