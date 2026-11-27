//! Tasks context: backup plans, schedules and retention policies (SDD §6.3, §7).

mod cron_expr;
mod db_name;
mod glob;
mod misfire;
mod options;
mod plan;
mod plan_name;
mod remote_path;
mod repo_subdir;
mod retention;
mod schedule;
mod source;
mod table_selection;
mod targets;

pub use cron_expr::CronExpr;
pub use db_name::{DbName, TableName};
pub use glob::Glob;
pub use misfire::MisfirePolicy;
pub use options::{BackupOptions, CompressionLevel, CompressionMethod};
pub use plan::{BackupPlan, NewPlan, PlanParts, check_source_on_server, check_targets};
pub use plan_name::PlanName;
pub use remote_path::RemotePath;
pub use repo_subdir::RepoSubdir;
pub use retention::{Gfs, RetentionPolicy};
pub use schedule::{Schedule, ScheduleInterval};
pub use source::{Source, SourceKind, VolumeRef};
pub use table_selection::{TableFilter, TableSelection};
pub use targets::{PlanTarget, PlanTargets, TargetRole};
