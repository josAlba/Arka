//! What to do with fires missed while the app was closed or the Mac asleep.

/// Policy for missed scheduled fires (SDD §10.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum MisfirePolicy {
    /// Run once as soon as possible, coalescing all missed fires.
    #[default]
    RunOnce,
    /// Drop missed fires and wait for the next one.
    Skip,
}

impl MisfirePolicy {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RunOnce => "run_once",
            Self::Skip => "skip",
        }
    }
}
