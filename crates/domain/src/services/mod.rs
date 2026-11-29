//! Pure domain services (SDD §6.7).

mod destination_quota;
mod destination_retention;
mod growth_forecast;
mod next_fire;
mod retention_evaluator;
mod version_namer;

pub use destination_quota::{DestinationQuotaEvaluator, QuotaDecision, QuotaFit};
pub use destination_retention::DestinationRetention;
pub use growth_forecast::{Forecast, GrowthForecast};
pub use next_fire::{FireDecision, NextFireCalculator};
pub use retention_evaluator::{RetentionDecision, RetentionEvaluator};
pub use version_namer::VersionNamer;
