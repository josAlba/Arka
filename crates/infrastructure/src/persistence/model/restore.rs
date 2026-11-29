//! JSON of the restore jobs (`restores.items_json`, `restores.safety_json`) and of their
//! domain events (`outbox.payload_json`).

use arka_application::dto::{RestoreServerDto, RestoreStateDto, RestoreSummaryDto, SourceKindDto};
use arka_application::ports::RepoError;
use arka_domain::restore::{
    ConflictPolicy, DbRestoreMode, ItemOutcome, ItemState, RestoreEvent, RestoreItem,
    RestoreItemParts, RestorePhase, RestorePhaseRecord, RestoreState, RestoreTarget, SafetyBackup,
};
use arka_domain::shared::ByteSize;
use arka_domain::tasks::{DbName, Glob, RemotePath, TableFilter, TableName};
use serde::{Deserialize, Serialize};

use super::enums;
use super::execution::RunErrorJson;
use crate::persistence::codec::{corrupt, opt_ts, parse, parse_opt_ts, parse_ts, ts, valid};

pub(crate) fn restore_state(raw: &str) -> Result<RestoreState, RepoError> {
    use RestoreState as S;
    [
        S::Queued,
        S::Running,
        S::Succeeded,
        S::PartiallySucceeded,
        S::Failed,
        S::Cancelled,
    ]
    .into_iter()
    .find(|s| s.as_str() == raw)
    .ok_or_else(|| corrupt(format!("unknown restore state '{raw}'")))
}

pub(crate) fn restore_phase(raw: &str) -> Result<RestorePhase, RepoError> {
    RestorePhase::ALL
        .into_iter()
        .find(|p| p.as_str() == raw)
        .ok_or_else(|| corrupt(format!("unknown restore phase '{raw}'")))
}

fn conflict(raw: &str) -> Result<ConflictPolicy, RepoError> {
    [
        ConflictPolicy::Skip,
        ConflictPolicy::Overwrite,
        ConflictPolicy::KeepBoth,
    ]
    .into_iter()
    .find(|c| c.as_str() == raw)
    .ok_or_else(|| corrupt(format!("unknown conflict policy '{raw}'")))
}

fn globs(raw: Vec<String>) -> Result<Vec<Glob>, RepoError> {
    raw.into_iter().map(|g| valid(Glob::new(g))).collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum TargetJson {
    Database {
        server: String,
        access: String,
        database: String,
        mode: String,
        confirmed_name: Option<String>,
        tables: Option<Vec<String>>,
        /// A SQLite database file; absent in older rows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
    LocalFolder {
        path: String,
        conflict: String,
        subset: Vec<String>,
    },
    ServerFiles {
        server: String,
        access: String,
        root: String,
        conflict: String,
        subset: Vec<String>,
    },
}

impl From<&RestoreTarget> for TargetJson {
    fn from(t: &RestoreTarget) -> Self {
        let strings = |g: &[Glob]| g.iter().map(|x| x.as_str().to_owned()).collect();
        match t {
            RestoreTarget::Database {
                server,
                access,
                database,
                mode,
                tables,
                file,
            } => Self::Database {
                file: file.as_ref().map(ToString::to_string),
                server: server.to_string(),
                access: access.as_str().to_owned(),
                database: database.to_string(),
                mode: mode.as_str().to_owned(),
                confirmed_name: match mode {
                    DbRestoreMode::ReplaceExisting { confirmed_name } => {
                        Some(confirmed_name.to_string())
                    }
                    DbRestoreMode::CreateNew => None,
                },
                tables: match tables {
                    TableFilter::All => None,
                    TableFilter::Only(list) => Some(list.iter().map(ToString::to_string).collect()),
                },
            },
            RestoreTarget::LocalFolder {
                path,
                conflict,
                subset,
            } => Self::LocalFolder {
                path: path.to_string(),
                conflict: conflict.as_str().to_owned(),
                subset: strings(subset),
            },
            RestoreTarget::ServerFiles {
                server,
                access,
                root,
                conflict,
                subset,
            } => Self::ServerFiles {
                server: server.to_string(),
                access: access.as_str().to_owned(),
                root: root.to_string(),
                conflict: conflict.as_str().to_owned(),
                subset: strings(subset),
            },
        }
    }
}

impl TargetJson {
    pub(crate) fn into_domain(self) -> Result<RestoreTarget, RepoError> {
        Ok(match self {
            Self::Database {
                server,
                access,
                database,
                mode,
                confirmed_name,
                tables,
                file,
            } => RestoreTarget::Database {
                file: file.map(|f| valid(RemotePath::new(f))).transpose()?,
                server: parse(&server)?,
                access: enums::access_kind(&access)?,
                database: valid(DbName::new(database))?,
                mode: match mode.as_str() {
                    "create_new" => DbRestoreMode::CreateNew,
                    "replace_existing" => DbRestoreMode::ReplaceExisting {
                        confirmed_name: valid(DbName::new(confirmed_name.unwrap_or_default()))?,
                    },
                    other => return Err(corrupt(format!("unknown restore mode '{other}'"))),
                },
                tables: match tables {
                    None => TableFilter::All,
                    Some(list) => TableFilter::Only(
                        list.into_iter()
                            .map(|t| valid(TableName::new(t)))
                            .collect::<Result<_, _>>()?,
                    ),
                },
            },
            Self::LocalFolder {
                path,
                conflict: c,
                subset,
            } => RestoreTarget::LocalFolder {
                path: valid(RemotePath::new(path))?,
                conflict: conflict(&c)?,
                subset: globs(subset)?,
            },
            Self::ServerFiles {
                server,
                access,
                root,
                conflict: c,
                subset,
            } => RestoreTarget::ServerFiles {
                server: parse(&server)?,
                access: enums::access_kind(&access)?,
                root: valid(RemotePath::new(root))?,
                conflict: conflict(&c)?,
                subset: globs(subset)?,
            },
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PhaseJson {
    phase: String,
    started_at: String,
    finished_at: Option<String>,
    bytes: u64,
    items: u64,
    outcome: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ItemJson {
    pub(crate) id: String,
    pub(crate) version: String,
    version_kind: String,
    version_plan: String,
    pub(crate) target: TargetJson,
    pub(crate) resource_plan: Option<String>,
    pub(crate) state: String,
    error: Option<RunErrorJson>,
    phases: Vec<PhaseJson>,
    warnings: u32,
    items: u64,
    bytes: u64,
    skipped: u64,
}

impl From<&RestoreItem> for ItemJson {
    fn from(i: &RestoreItem) -> Self {
        let outcome = i.outcome();
        Self {
            id: i.id().to_string(),
            version: i.version().to_string(),
            version_kind: i.version_kind().as_str().to_owned(),
            version_plan: i.version_plan().to_string(),
            target: i.target().into(),
            resource_plan: i.resource_plan().map(|p| p.to_string()),
            state: i.state().as_str().to_owned(),
            error: i.error().map(RunErrorJson::from),
            phases: i
                .phases()
                .iter()
                .map(|p| PhaseJson {
                    phase: p.phase().as_str().to_owned(),
                    started_at: ts(p.started_at()),
                    finished_at: opt_ts(p.finished_at()),
                    bytes: p.bytes().bytes(),
                    items: p.items(),
                    outcome: p.outcome().map(|o| o.as_str().to_owned()),
                })
                .collect(),
            warnings: i.warnings(),
            items: outcome.items,
            bytes: outcome.bytes.bytes(),
            skipped: outcome.skipped,
        }
    }
}

impl ItemJson {
    pub(crate) fn into_domain(self) -> Result<RestoreItem, RepoError> {
        let phases: Vec<RestorePhaseRecord> = self
            .phases
            .into_iter()
            .map(|p| {
                Ok(RestorePhaseRecord::restore(
                    restore_phase(&p.phase)?,
                    parse_ts(&p.started_at)?,
                    parse_opt_ts(p.finished_at.as_deref())?,
                    ByteSize::new(p.bytes),
                    p.items,
                    p.outcome.as_deref().map(enums::phase_outcome).transpose()?,
                ))
            })
            .collect::<Result<_, RepoError>>()?;
        let current = phases
            .iter()
            .map(RestorePhaseRecord::phase)
            .max()
            .unwrap_or(RestorePhase::Preparing);
        let state = match self.state.as_str() {
            "pending" => ItemState::Pending,
            "running" => ItemState::Running(current),
            "succeeded" => ItemState::Succeeded,
            "failed" => ItemState::Failed(
                self.error
                    .ok_or_else(|| corrupt("failed restore item without error"))?
                    .into_domain()?,
            ),
            "skipped" => ItemState::Skipped,
            "cancelled" => ItemState::Cancelled,
            other => return Err(corrupt(format!("unknown restore item state '{other}'"))),
        };
        Ok(RestoreItem::restore(RestoreItemParts {
            id: parse(&self.id)?,
            version: parse(&self.version)?,
            version_kind: enums::source_kind(&self.version_kind)?,
            version_plan: parse(&self.version_plan)?,
            target: self.target.into_domain()?,
            resource_plan: self.resource_plan.as_deref().map(parse).transpose()?,
            state,
            phases,
            warnings: self.warnings,
            outcome: ItemOutcome {
                items: self.items,
                bytes: ByteSize::new(self.bytes),
                skipped: self.skipped,
            },
        }))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SafetyJson {
    on: bool,
    runs: Vec<String>,
    versions: Vec<String>,
}

impl From<&SafetyBackup> for SafetyJson {
    fn from(s: &SafetyBackup) -> Self {
        Self {
            on: s.is_on(),
            runs: s.runs().iter().map(ToString::to_string).collect(),
            versions: s.versions().iter().map(ToString::to_string).collect(),
        }
    }
}

impl SafetyJson {
    pub(crate) fn into_domain(self) -> Result<SafetyBackup, RepoError> {
        Ok(if self.on {
            SafetyBackup::Before {
                runs: self
                    .runs
                    .iter()
                    .map(|r| parse(r))
                    .collect::<Result<_, _>>()?,
                versions: self
                    .versions
                    .iter()
                    .map(|v| parse(v))
                    .collect::<Result<_, _>>()?,
            }
        } else {
            SafetyBackup::Off
        })
    }
}

// --- Events ----------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
// The variants are named after the domain events (`kind` = `RestoreEvent::name`).
#[allow(clippy::enum_variant_names)]
pub(crate) enum RestoreEventJson {
    RestoreQueued {
        restore_id: String,
        servers: Vec<String>,
        items: u32,
        point_in_time: Option<String>,
        occurred_at: String,
    },
    RestoreStarted {
        restore_id: String,
        occurred_at: String,
    },
    RestoreItemStarted {
        restore_id: String,
        item_id: String,
        version_id: String,
        server_id: Option<String>,
        plan_id: Option<String>,
        occurred_at: String,
    },
    RestoreItemPhaseStarted {
        restore_id: String,
        item_id: String,
        phase: String,
        occurred_at: String,
    },
    RestoreItemPhaseCompleted {
        restore_id: String,
        item_id: String,
        phase: String,
        bytes: u64,
        items: u64,
        occurred_at: String,
    },
    RestoreSafetyBackupTaken {
        restore_id: String,
        runs: Vec<String>,
        versions: Vec<String>,
        occurred_at: String,
    },
    RestoreItemSucceeded {
        restore_id: String,
        item_id: String,
        server_id: Option<String>,
        plan_id: Option<String>,
        items: u64,
        bytes: u64,
        warnings: u32,
        occurred_at: String,
    },
    RestoreItemFailed {
        restore_id: String,
        item_id: String,
        server_id: Option<String>,
        plan_id: Option<String>,
        error: RunErrorJson,
        occurred_at: String,
    },
    RestoreSucceeded {
        restore_id: String,
        occurred_at: String,
    },
    RestorePartiallySucceeded {
        restore_id: String,
        succeeded: u32,
        failed: u32,
        occurred_at: String,
    },
    RestoreFailed {
        restore_id: String,
        error: Option<RunErrorJson>,
        occurred_at: String,
    },
    RestoreCancelled {
        restore_id: String,
        occurred_at: String,
    },
}

fn opt_id(id: Option<&impl ToString>) -> Option<String> {
    id.map(ToString::to_string)
}

impl From<&RestoreEvent> for RestoreEventJson {
    #[allow(clippy::too_many_lines)]
    fn from(e: &RestoreEvent) -> Self {
        use RestoreEvent as E;
        match e {
            E::RestoreQueued {
                restore_id,
                servers,
                items,
                point_in_time,
                occurred_at,
            } => Self::RestoreQueued {
                restore_id: restore_id.to_string(),
                servers: servers.iter().map(ToString::to_string).collect(),
                items: *items,
                point_in_time: opt_ts(*point_in_time),
                occurred_at: ts(*occurred_at),
            },
            E::RestoreStarted {
                restore_id,
                occurred_at,
            } => Self::RestoreStarted {
                restore_id: restore_id.to_string(),
                occurred_at: ts(*occurred_at),
            },
            E::RestoreItemStarted {
                restore_id,
                item_id,
                version_id,
                server_id,
                plan_id,
                occurred_at,
            } => Self::RestoreItemStarted {
                restore_id: restore_id.to_string(),
                item_id: item_id.to_string(),
                version_id: version_id.to_string(),
                server_id: opt_id(server_id.as_ref()),
                plan_id: opt_id(plan_id.as_ref()),
                occurred_at: ts(*occurred_at),
            },
            E::RestoreItemPhaseStarted {
                restore_id,
                item_id,
                phase,
                occurred_at,
            } => Self::RestoreItemPhaseStarted {
                restore_id: restore_id.to_string(),
                item_id: item_id.to_string(),
                phase: phase.as_str().to_owned(),
                occurred_at: ts(*occurred_at),
            },
            E::RestoreItemPhaseCompleted {
                restore_id,
                item_id,
                phase,
                bytes,
                items,
                occurred_at,
            } => Self::RestoreItemPhaseCompleted {
                restore_id: restore_id.to_string(),
                item_id: item_id.to_string(),
                phase: phase.as_str().to_owned(),
                bytes: bytes.bytes(),
                items: *items,
                occurred_at: ts(*occurred_at),
            },
            E::RestoreSafetyBackupTaken {
                restore_id,
                runs,
                versions,
                occurred_at,
            } => Self::RestoreSafetyBackupTaken {
                restore_id: restore_id.to_string(),
                runs: runs.iter().map(ToString::to_string).collect(),
                versions: versions.iter().map(ToString::to_string).collect(),
                occurred_at: ts(*occurred_at),
            },
            E::RestoreItemSucceeded {
                restore_id,
                item_id,
                server_id,
                plan_id,
                items,
                bytes,
                warnings,
                occurred_at,
            } => Self::RestoreItemSucceeded {
                restore_id: restore_id.to_string(),
                item_id: item_id.to_string(),
                server_id: opt_id(server_id.as_ref()),
                plan_id: opt_id(plan_id.as_ref()),
                items: *items,
                bytes: bytes.bytes(),
                warnings: *warnings,
                occurred_at: ts(*occurred_at),
            },
            E::RestoreItemFailed {
                restore_id,
                item_id,
                server_id,
                plan_id,
                error,
                occurred_at,
            } => Self::RestoreItemFailed {
                restore_id: restore_id.to_string(),
                item_id: item_id.to_string(),
                server_id: opt_id(server_id.as_ref()),
                plan_id: opt_id(plan_id.as_ref()),
                error: error.into(),
                occurred_at: ts(*occurred_at),
            },
            E::RestoreSucceeded {
                restore_id,
                occurred_at,
            } => Self::RestoreSucceeded {
                restore_id: restore_id.to_string(),
                occurred_at: ts(*occurred_at),
            },
            E::RestorePartiallySucceeded {
                restore_id,
                succeeded,
                failed,
                occurred_at,
            } => Self::RestorePartiallySucceeded {
                restore_id: restore_id.to_string(),
                succeeded: *succeeded,
                failed: *failed,
                occurred_at: ts(*occurred_at),
            },
            E::RestoreFailed {
                restore_id,
                error,
                occurred_at,
            } => Self::RestoreFailed {
                restore_id: restore_id.to_string(),
                error: error.as_ref().map(RunErrorJson::from),
                occurred_at: ts(*occurred_at),
            },
            E::RestoreCancelled {
                restore_id,
                occurred_at,
            } => Self::RestoreCancelled {
                restore_id: restore_id.to_string(),
                occurred_at: ts(*occurred_at),
            },
        }
    }
}

fn opt_parse<T: std::str::FromStr>(raw: Option<String>) -> Result<Option<T>, RepoError>
where
    T::Err: std::fmt::Display,
{
    raw.as_deref().map(parse).transpose()
}

impl RestoreEventJson {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn into_domain(self) -> Result<RestoreEvent, RepoError> {
        use RestoreEvent as E;
        Ok(match self {
            Self::RestoreQueued {
                restore_id,
                servers,
                items,
                point_in_time,
                occurred_at,
            } => E::RestoreQueued {
                restore_id: parse(&restore_id)?,
                servers: servers.iter().map(|s| parse(s)).collect::<Result<_, _>>()?,
                items,
                point_in_time: parse_opt_ts(point_in_time.as_deref())?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::RestoreStarted {
                restore_id,
                occurred_at,
            } => E::RestoreStarted {
                restore_id: parse(&restore_id)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::RestoreItemStarted {
                restore_id,
                item_id,
                version_id,
                server_id,
                plan_id,
                occurred_at,
            } => E::RestoreItemStarted {
                restore_id: parse(&restore_id)?,
                item_id: parse(&item_id)?,
                version_id: parse(&version_id)?,
                server_id: opt_parse(server_id)?,
                plan_id: opt_parse(plan_id)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::RestoreItemPhaseStarted {
                restore_id,
                item_id,
                phase,
                occurred_at,
            } => E::RestoreItemPhaseStarted {
                restore_id: parse(&restore_id)?,
                item_id: parse(&item_id)?,
                phase: restore_phase(&phase)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::RestoreItemPhaseCompleted {
                restore_id,
                item_id,
                phase,
                bytes,
                items,
                occurred_at,
            } => E::RestoreItemPhaseCompleted {
                restore_id: parse(&restore_id)?,
                item_id: parse(&item_id)?,
                phase: restore_phase(&phase)?,
                bytes: ByteSize::new(bytes),
                items,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::RestoreSafetyBackupTaken {
                restore_id,
                runs,
                versions,
                occurred_at,
            } => E::RestoreSafetyBackupTaken {
                restore_id: parse(&restore_id)?,
                runs: runs.iter().map(|r| parse(r)).collect::<Result<_, _>>()?,
                versions: versions
                    .iter()
                    .map(|v| parse(v))
                    .collect::<Result<_, _>>()?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::RestoreItemSucceeded {
                restore_id,
                item_id,
                server_id,
                plan_id,
                items,
                bytes,
                warnings,
                occurred_at,
            } => E::RestoreItemSucceeded {
                restore_id: parse(&restore_id)?,
                item_id: parse(&item_id)?,
                server_id: opt_parse(server_id)?,
                plan_id: opt_parse(plan_id)?,
                items,
                bytes: ByteSize::new(bytes),
                warnings,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::RestoreItemFailed {
                restore_id,
                item_id,
                server_id,
                plan_id,
                error,
                occurred_at,
            } => E::RestoreItemFailed {
                restore_id: parse(&restore_id)?,
                item_id: parse(&item_id)?,
                server_id: opt_parse(server_id)?,
                plan_id: opt_parse(plan_id)?,
                error: error.into_domain()?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::RestoreSucceeded {
                restore_id,
                occurred_at,
            } => E::RestoreSucceeded {
                restore_id: parse(&restore_id)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::RestorePartiallySucceeded {
                restore_id,
                succeeded,
                failed,
                occurred_at,
            } => E::RestorePartiallySucceeded {
                restore_id: parse(&restore_id)?,
                succeeded,
                failed,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::RestoreFailed {
                restore_id,
                error,
                occurred_at,
            } => E::RestoreFailed {
                restore_id: parse(&restore_id)?,
                error: error.map(RunErrorJson::into_domain).transpose()?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::RestoreCancelled {
                restore_id,
                occurred_at,
            } => E::RestoreCancelled {
                restore_id: parse(&restore_id)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
        })
    }
}

// --- History row ----------------------------------------------------------------------------

/// `rm_restores.summary_json`: a [`RestoreSummaryDto`] (the DTOs have no serde without the
/// `ipc` feature).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SummaryJson {
    id: String,
    created_at: String,
    started_at: Option<String>,
    finished_at: Option<String>,
    duration_ms: Option<u64>,
    state: String,
    point_in_time: Option<String>,
    servers: Vec<(String, String)>,
    kinds: Vec<String>,
    items: u32,
    succeeded: u32,
    failed: u32,
    title: String,
    safety_version_ids: Vec<String>,
}

fn state_str(s: RestoreStateDto) -> &'static str {
    match s {
        RestoreStateDto::Queued => "queued",
        RestoreStateDto::Running => "running",
        RestoreStateDto::Succeeded => "succeeded",
        RestoreStateDto::PartiallySucceeded => "partially_succeeded",
        RestoreStateDto::Failed => "failed",
        RestoreStateDto::Cancelled => "cancelled",
    }
}

impl From<&RestoreSummaryDto> for SummaryJson {
    fn from(d: &RestoreSummaryDto) -> Self {
        Self {
            id: d.id.clone(),
            created_at: d.created_at.clone(),
            started_at: d.started_at.clone(),
            finished_at: d.finished_at.clone(),
            duration_ms: d.duration_ms,
            state: state_str(d.state).to_owned(),
            point_in_time: d.point_in_time.clone(),
            servers: d
                .servers
                .iter()
                .map(|s| (s.id.clone(), s.name.clone()))
                .collect(),
            kinds: d
                .kinds
                .iter()
                .map(|k| match k {
                    SourceKindDto::Database => "database",
                    SourceKindDto::Files => "files",
                })
                .map(str::to_owned)
                .collect(),
            items: d.items,
            succeeded: d.succeeded,
            failed: d.failed,
            title: d.title.clone(),
            safety_version_ids: d.safety_version_ids.clone(),
        }
    }
}

impl SummaryJson {
    pub(crate) fn into_dto(self) -> Result<RestoreSummaryDto, RepoError> {
        Ok(RestoreSummaryDto {
            id: self.id,
            created_at: self.created_at,
            started_at: self.started_at,
            finished_at: self.finished_at,
            duration_ms: self.duration_ms,
            state: RestoreStateDto::parse(&self.state)
                .ok_or_else(|| corrupt(format!("unknown restore state '{}'", self.state)))?,
            point_in_time: self.point_in_time,
            servers: self
                .servers
                .into_iter()
                .map(|(id, name)| RestoreServerDto { id, name })
                .collect(),
            kinds: self
                .kinds
                .iter()
                .map(|k| enums::source_kind(k).map(Into::into))
                .collect::<Result<_, _>>()?,
            items: self.items,
            succeeded: self.succeeded,
            failed: self.failed,
            title: self.title,
            safety_version_ids: self.safety_version_ids,
        })
    }
}
