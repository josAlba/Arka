//! JSON of the tasks value objects (`source_json`, `schedule_json`, `retention_json`,
//! `options_json`).

use std::num::NonZeroU32;
use std::time::Duration;

use arka_application::ports::RepoError;
use arka_domain::containers::ContainerName;
use arka_domain::inventory::{SecretRef, Username};
use arka_domain::shared::{ByteSize, VersionFormat};
use arka_domain::storage::{RelativePath, VolumeUuid};
use arka_domain::tasks::{
    BackupOptions, CompressionLevel, ContainerDbEngine, CronExpr, DbContainer, DbName,
    FileSelectionOptions, FullReadInterval, Gfs, Glob, HookCommand, HookFailurePolicy, HookStage,
    PlanHooks, PlanTarget, PlanTargets, RemotePath, RetentionPolicy, RunConditions, Schedule,
    ScheduleInterval, Source, SqliteFile, TableFilter, TableName, TableSelection, TargetRole,
    VolumeRef,
};
use serde::{Deserialize, Serialize};

use super::enums;
use crate::persistence::codec::{corrupt, valid};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum SourceJson {
    Database {
        access: String,
        database: String,
        /// `None`: every table.
        tables: Option<Vec<String>>,
        exclude_data: Vec<String>,
        /// A database inside a container (RF-33). Absent in older rows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        container: Option<DbContainerJson>,
        /// A SQLite database file (ADR-007). Absent in older rows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<SqliteFileJson>,
    },
    Files {
        access: String,
        root: String,
        include: Vec<String>,
        exclude: Vec<String>,
        follow_symlinks: bool,
        preserve_metadata: bool,
        /// A removable volume (SDD §6.3.1); absent in rows written before removable volumes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        volume: Option<VolumeRefJson>,
        /// The ignore files respected (SDD §6.3.2); absent in rows written before ignore files,
        /// which take the defaults (`.arkaignore` yes, `.gitignore` no).
        #[serde(default = "yes")]
        respect_arkaignore: bool,
        #[serde(default)]
        respect_gitignore: bool,
        /// A Docker volume (RF-58); absent in rows written before Docker volume sources.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        docker_volume: Option<DockerVolumeJson>,
    },
}

/// The Docker volume of a files source.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct DockerVolumeJson {
    pub name: String,
    #[serde(default)]
    pub pause_containers: bool,
}

const fn yes() -> bool {
    true
}

/// The container of a database source (the password is in the keychain: only its reference).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct DbContainerJson {
    pub name: String,
    pub engine: String,
    pub user: String,
    pub secret: String,
}

impl From<&DbContainer> for DbContainerJson {
    fn from(c: &DbContainer) -> Self {
        Self {
            name: c.name().to_string(),
            engine: c.engine().as_str().to_owned(),
            user: c.user().as_str().to_owned(),
            secret: c.secret().as_str().to_owned(),
        }
    }
}

impl DbContainerJson {
    fn into_domain(self) -> Result<DbContainer, RepoError> {
        Ok(DbContainer::new(
            valid(ContainerName::new(self.name))?,
            valid(ContainerDbEngine::parse(&self.engine))?,
            valid(Username::new(self.user))?,
            valid(SecretRef::new(self.secret))?,
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct VolumeRefJson {
    uuid: String,
    relative_root: String,
    label: String,
}

impl From<&VolumeRef> for VolumeRefJson {
    fn from(v: &VolumeRef) -> Self {
        Self {
            uuid: v.uuid().as_str().to_owned(),
            relative_root: v.relative_root().as_str().to_owned(),
            label: v.label().to_owned(),
        }
    }
}

impl VolumeRefJson {
    pub(crate) fn into_domain(self) -> Result<VolumeRef, RepoError> {
        valid(VolumeRef::new(
            valid(VolumeUuid::new(self.uuid))?,
            valid(RelativePath::new(self.relative_root))?,
            self.label,
        ))
    }
}

/// The SQLite database file of a database source.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SqliteFileJson {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    volume: Option<VolumeRefJson>,
}

impl From<&SqliteFile> for SqliteFileJson {
    fn from(f: &SqliteFile) -> Self {
        Self {
            path: f.path().as_str().to_owned(),
            volume: f.volume().map(VolumeRefJson::from),
        }
    }
}

impl SqliteFileJson {
    fn into_domain(self) -> Result<SqliteFile, RepoError> {
        valid(SqliteFile::new(
            valid(RemotePath::new(self.path))?,
            self.volume.map(VolumeRefJson::into_domain).transpose()?,
        ))
    }
}

fn names(list: &[TableName]) -> Vec<String> {
    list.iter().map(|t| t.as_str().to_owned()).collect()
}

fn patterns(list: &[Glob]) -> Vec<String> {
    list.iter().map(|g| g.as_str().to_owned()).collect()
}

impl From<&Source> for SourceJson {
    fn from(source: &Source) -> Self {
        match source {
            Source::Database {
                access,
                database,
                selection,
                container,
                file,
            } => Self::Database {
                container: container.as_ref().map(DbContainerJson::from),
                file: file.as_ref().map(SqliteFileJson::from),
                access: access.as_str().to_owned(),
                database: database.as_str().to_owned(),
                tables: match selection.tables() {
                    TableFilter::All => None,
                    TableFilter::Only(list) => Some(names(list)),
                },
                exclude_data: names(selection.exclude_data()),
            },
            Source::Files {
                access,
                root,
                include,
                exclude,
                follow_symlinks,
                preserve_metadata,
                volume,
                selection,
                docker_volume,
            } => Self::Files {
                access: access.as_str().to_owned(),
                root: root.as_str().to_owned(),
                include: patterns(include),
                exclude: patterns(exclude),
                follow_symlinks: *follow_symlinks,
                preserve_metadata: *preserve_metadata,
                volume: volume.as_ref().map(VolumeRefJson::from),
                respect_arkaignore: selection.respect_arkaignore(),
                respect_gitignore: selection.respect_gitignore(),
                docker_volume: docker_volume.as_ref().map(|v| DockerVolumeJson {
                    name: v.name().as_str().to_owned(),
                    pause_containers: v.pause_containers(),
                }),
            },
        }
    }
}

fn tables(list: Vec<String>) -> Result<Vec<TableName>, RepoError> {
    list.into_iter().map(|t| valid(TableName::new(t))).collect()
}

fn globs(list: Vec<String>) -> Result<Vec<Glob>, RepoError> {
    list.into_iter().map(|g| valid(Glob::new(g))).collect()
}

impl SourceJson {
    /// `(kind, access, title)` as stored strings: title is the database name, the path of a
    /// SQLite file or the root.
    pub(crate) fn summary(&self) -> (&'static str, &str, &str) {
        match self {
            Self::Database {
                access,
                file: Some(file),
                ..
            } => ("database", access, &file.path),
            Self::Database {
                access, database, ..
            } => ("database", access, database),
            Self::Files { access, root, .. } => ("files", access, root),
        }
    }

    pub(crate) fn into_domain(self) -> Result<Source, RepoError> {
        Ok(match self {
            Self::Database {
                access,
                database,
                tables: only,
                exclude_data,
                container,
                file,
            } => Source::Database {
                container: container.map(DbContainerJson::into_domain).transpose()?,
                file: file.map(SqliteFileJson::into_domain).transpose()?,
                access: enums::access_kind(&access)?,
                database: valid(DbName::new(database))?,
                selection: valid(TableSelection::new(
                    match only {
                        None => TableFilter::All,
                        Some(list) => TableFilter::Only(tables(list)?),
                    },
                    tables(exclude_data)?,
                ))?,
            },
            Self::Files {
                access,
                root,
                include,
                exclude,
                follow_symlinks,
                preserve_metadata,
                volume,
                respect_arkaignore,
                respect_gitignore,
                docker_volume,
            } => Source::Files {
                access: enums::access_kind(&access)?,
                root: valid(RemotePath::new(root))?,
                include: globs(include)?,
                exclude: globs(exclude)?,
                follow_symlinks,
                preserve_metadata,
                volume: volume.map(VolumeRefJson::into_domain).transpose()?,
                selection: FileSelectionOptions::new(respect_arkaignore, respect_gitignore),
                docker_volume: docker_volume
                    .map(|v| {
                        Ok::<_, RepoError>(arka_domain::tasks::DockerVolumeSource::new(
                            valid(arka_domain::containers::DockerVolumeName::new(v.name))?,
                            v.pause_containers,
                        ))
                    })
                    .transpose()?,
            },
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum ScheduleJson {
    Manual,
    Cron { expr: String },
    Interval { every_secs: u64 },
    WhenConnected { min_interval_secs: u64 },
}

impl From<&Schedule> for ScheduleJson {
    fn from(schedule: &Schedule) -> Self {
        match schedule {
            Schedule::Manual => Self::Manual,
            Schedule::Cron(expr) => Self::Cron {
                expr: expr.as_str().to_owned(),
            },
            Schedule::Interval(every) => Self::Interval {
                every_secs: every.get().as_secs(),
            },
            Schedule::WhenConnected { min_interval } => Self::WhenConnected {
                min_interval_secs: min_interval.get().as_secs(),
            },
        }
    }
}

impl ScheduleJson {
    pub(crate) fn into_domain(self) -> Result<Schedule, RepoError> {
        Ok(match self {
            Self::Manual => Schedule::Manual,
            Self::Cron { expr } => Schedule::Cron(valid(CronExpr::new(expr))?),
            Self::Interval { every_secs } => Schedule::Interval(valid(ScheduleInterval::new(
                Duration::from_secs(every_secs),
            ))?),
            Self::WhenConnected { min_interval_secs } => Schedule::WhenConnected {
                min_interval: valid(ScheduleInterval::new(Duration::from_secs(
                    min_interval_secs,
                )))?,
            },
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct GfsJson {
    daily: u32,
    weekly: u32,
    monthly: u32,
    yearly: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct RetentionJson {
    keep_last: Option<u32>,
    keep_within_days: Option<u32>,
    gfs: Option<GfsJson>,
    max_total_size: Option<u64>,
    min_keep: u32,
}

impl From<&RetentionPolicy> for RetentionJson {
    fn from(p: &RetentionPolicy) -> Self {
        Self {
            keep_last: p.keep_last().map(NonZeroU32::get),
            keep_within_days: p.keep_within_days().map(NonZeroU32::get),
            gfs: p.gfs().map(|g| GfsJson {
                daily: g.daily(),
                weekly: g.weekly(),
                monthly: g.monthly(),
                yearly: g.yearly(),
            }),
            max_total_size: p.max_total_size().map(ByteSize::bytes),
            min_keep: p.min_keep().get(),
        }
    }
}

fn non_zero(value: u32, field: &str) -> Result<NonZeroU32, RepoError> {
    NonZeroU32::new(value).ok_or_else(|| corrupt(format!("{field} must be > 0")))
}

impl RetentionJson {
    pub(crate) fn into_domain(self) -> Result<RetentionPolicy, RepoError> {
        valid(RetentionPolicy::new(
            self.keep_last
                .map(|n| non_zero(n, "keep_last"))
                .transpose()?,
            self.keep_within_days
                .map(|n| non_zero(n, "keep_within_days"))
                .transpose()?,
            self.gfs
                .map(|g| valid(Gfs::new(g.daily, g.weekly, g.monthly, g.yearly)))
                .transpose()?,
            self.max_total_size.map(ByteSize::new),
            non_zero(self.min_keep, "min_keep")?,
        ))
    }
}

/// Durations in nanoseconds (exact round trip). The scripts and the run conditions are
/// absent in older rows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct OptionsJson {
    compression: String,
    level: u8,
    connect_timeout_ns: u64,
    run_timeout_ns: Option<u64>,
    max_retries: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hook_before: Option<HookJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hook_after: Option<HookJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    conditions: Option<ConditionsJson>,
    /// Backup mode (SDD §6.3.3); absent in older rows: `zip`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    format: Option<String>,
    /// Days of the periodic full read of an incremental plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    full_read_every: Option<u16>,
}

/// A script before or after the copy (SDD §10.12).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct HookJson {
    program: String,
    args: Vec<String>,
    timeout_ms: u64,
    on_failure: String,
}

impl HookJson {
    fn from_domain(h: &HookCommand) -> Self {
        Self {
            program: h.program().to_owned(),
            args: h.args().to_vec(),
            timeout_ms: u64::try_from(h.timeout().as_millis()).unwrap_or(u64::MAX),
            on_failure: h.on_failure().as_str().to_owned(),
        }
    }

    fn into_domain(self, stage: HookStage) -> Result<HookCommand, RepoError> {
        valid(HookCommand::new(
            stage,
            self.program,
            self.args,
            Duration::from_millis(self.timeout_ms),
            HookFailurePolicy::parse(&self.on_failure)
                .ok_or_else(|| corrupt(format!("hook policy '{}'", self.on_failure)))?,
        ))
    }
}

/// The run conditions of a task (SDD §10.13).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ConditionsJson {
    ac_power_only: bool,
    avoid_metered: bool,
    #[serde(default)]
    ssids: Vec<String>,
}

fn nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

impl From<&BackupOptions> for OptionsJson {
    fn from(o: &BackupOptions) -> Self {
        Self {
            compression: o.compression().as_str().to_owned(),
            level: o.level().get(),
            connect_timeout_ns: nanos(o.connect_timeout()),
            run_timeout_ns: o.run_timeout().map(nanos),
            max_retries: o.max_retries(),
            hook_before: o.hooks().before.as_ref().map(HookJson::from_domain),
            hook_after: o.hooks().after.as_ref().map(HookJson::from_domain),
            conditions: o.conditions().map(|c| ConditionsJson {
                ac_power_only: c.ac_power_only(),
                avoid_metered: c.avoid_metered(),
                ssids: c.ssids().to_vec(),
            }),
            format: o
                .format()
                .is_dedup()
                .then(|| o.format().as_str().to_owned()),
            full_read_every: o.full_read_every().map(FullReadInterval::days),
        }
    }
}

impl OptionsJson {
    pub(crate) fn into_domain(self) -> Result<BackupOptions, RepoError> {
        let hooks = PlanHooks {
            before: self
                .hook_before
                .map(|h| h.into_domain(HookStage::Before))
                .transpose()?,
            after: self
                .hook_after
                .map(|h| h.into_domain(HookStage::After))
                .transpose()?,
        };
        let conditions = self
            .conditions
            .map(|c| {
                valid(RunConditions::new(
                    c.ac_power_only,
                    c.avoid_metered,
                    c.ssids,
                ))
            })
            .transpose()?;
        let format = self
            .format
            .as_deref()
            .map_or(Ok(VersionFormat::Zip), str::parse)
            .map_err(|e| corrupt(format!("backup mode: {e}")))?;
        let full_read_every = self
            .full_read_every
            .map(|d| valid(FullReadInterval::new(d)))
            .transpose()?;
        let options = valid(BackupOptions::new(
            enums::compression(&self.compression)?,
            valid(CompressionLevel::new(self.level))?,
            Duration::from_nanos(self.connect_timeout_ns),
            self.run_timeout_ns.map(Duration::from_nanos),
            self.max_retries,
        ))?
        .with_hooks(hooks)
        .with_conditions(conditions);
        valid(options.with_format(format, full_read_every))
    }
}

/// `targets_json` of a plan (SDD §6.3): the primary first.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TargetJson {
    destination: String,
    role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retention: Option<RetentionJson>,
}

pub(crate) fn targets_json(targets: &PlanTargets) -> Vec<TargetJson> {
    targets
        .iter()
        .map(|t| TargetJson {
            destination: t.destination().to_string(),
            role: t.role().as_str().to_owned(),
            retention: t.own_retention().map(RetentionJson::from),
        })
        .collect()
}

/// An empty list (rows written before the destinations existed) is *Este Mac* only.
pub(crate) fn targets_of(list: Vec<TargetJson>) -> Result<PlanTargets, RepoError> {
    if list.is_empty() {
        return Ok(PlanTargets::this_mac());
    }
    let targets = list
        .into_iter()
        .map(|t| {
            Ok(PlanTarget::new(
                t.destination
                    .parse()
                    .map_err(|e| corrupt(format!("target: {e}")))?,
                valid(TargetRole::parse(&t.role))?,
                t.retention.map(RetentionJson::into_domain).transpose()?,
            ))
        })
        .collect::<Result<Vec<_>, RepoError>>()?;
    valid(PlanTargets::new(targets))
}
