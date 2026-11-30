//! Tasks context: backup plans, schedules and retention policies (SDD §6.3, §7).

mod conditions;
mod cron_expr;
mod db_name;
mod glob;
mod hooks;
mod ignore;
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

pub use conditions::{NetworkCost, PowerState, RunConditions, UnmetCondition};
pub use cron_expr::CronExpr;
pub use db_name::{DbName, TableName};
pub use glob::Glob;
pub use hooks::{
    HOOK_VARIABLES, HookCommand, HookFailurePolicy, HookOutcome, HookStage, HookVariables,
    PlanHooks, check_hooks_on_server, find_secret, hook_access, is_shell,
};
pub use ignore::{
    ARKAIGNORE_FILE, FileSelectionOptions, GITIGNORE_FILE, IgnoreIssue, IgnoreIssueKind,
    IgnoreMatch, IgnoreRule, IgnoreRules, IgnoreTree,
};
pub use misfire::MisfirePolicy;
pub use options::{BackupOptions, CompressionLevel, CompressionMethod, FullReadInterval};
pub use plan::{
    BackupPlan, NewPlan, PlanParts, check_format, check_source_on_server, check_targets,
};
pub use plan_name::PlanName;
pub use remote_path::RemotePath;
pub use repo_subdir::RepoSubdir;
pub use retention::{Gfs, RetentionPolicy};
pub use schedule::{Schedule, ScheduleInterval};
pub use source::{
    ContainerDbEngine, DbContainer, DockerVolumeSource, SQLITE_EXTENSIONS, Source, SourceKind,
    SqliteFile, VolumeRef,
};
pub use table_selection::{TableFilter, TableSelection};
pub use targets::{PlanTarget, PlanTargets, TargetRole};
