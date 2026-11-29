//! Pure domain services (SDD §6.7).

mod change_detector;
mod destination_quota;
mod destination_retention;
mod growth_forecast;
mod next_fire;
mod prune_planner;
mod retention_evaluator;
mod shared_space;
mod version_namer;

pub use change_detector::{
    ChangeDecision, ChangeDetector, DetectionContext, LocalIdentity, ObservedFile, PreviousFile,
    ReadReason, TimePrecision,
};
pub use destination_quota::{DestinationQuotaEvaluator, QuotaDecision, QuotaFit};
pub use destination_retention::DestinationRetention;
pub use growth_forecast::{Forecast, GrowthForecast};
pub use next_fire::{FireDecision, NextFireCalculator};
pub use prune_planner::{PackInfo, PrunePlan, PrunePlanner, PruneSettings};
pub use retention_evaluator::{RetentionDecision, RetentionEvaluator};
pub use shared_space::{RepositorySpace, SharedSpace};
pub use version_namer::VersionNamer;
