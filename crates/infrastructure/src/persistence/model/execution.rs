//! JSON of the execution and catalog value objects (`plan_snapshot_json`, `trigger_json`,
//! `error_json`, `contents_json`).

use arka_application::ports::RepoError;
use arka_domain::catalog::{ContentsItem, ContentsSummary};
use arka_domain::execution::{ErrorCode, PlanSnapshot, PlanSnapshotParts, RunError, RunTrigger};
use arka_domain::inventory::{Host, ServerName};
use arka_domain::shared::ByteSize;
use arka_domain::tasks::{PlanName, RepoSubdir};
use serde::{Deserialize, Serialize};

use super::enums;
use super::inventory::AccessJson;
use super::tasks::{OptionsJson, RetentionJson, SourceJson, TargetJson, targets_json, targets_of};
use crate::persistence::codec::{parse, parse_ts, ts, valid};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SnapshotJson {
    plan_id: String,
    plan_name: String,
    server_id: String,
    server_name: String,
    host: String,
    access: AccessJson,
    source: SourceJson,
    options: OptionsJson,
    retention: RetentionJson,
    repo_subdir: String,
    /// Absent in runs queued before the destinations existed: *Este Mac* only.
    #[serde(default)]
    targets: Vec<TargetJson>,
}

impl From<&PlanSnapshot> for SnapshotJson {
    fn from(s: &PlanSnapshot) -> Self {
        Self {
            plan_id: s.plan_id().to_string(),
            plan_name: s.plan_name().as_str().to_owned(),
            server_id: s.server_id().to_string(),
            server_name: s.server_name().as_str().to_owned(),
            host: s.host().to_string(),
            access: s.access().into(),
            source: s.source().into(),
            options: s.options().into(),
            retention: s.retention().into(),
            repo_subdir: s.repo_subdir().as_str().to_owned(),
            targets: targets_json(s.targets()),
        }
    }
}

impl SnapshotJson {
    pub(crate) fn into_domain(self) -> Result<PlanSnapshot, RepoError> {
        Ok(PlanSnapshot::from_parts(PlanSnapshotParts {
            plan_id: parse(&self.plan_id)?,
            plan_name: valid(PlanName::new(self.plan_name))?,
            server_id: parse(&self.server_id)?,
            server_name: valid(ServerName::new(self.server_name))?,
            host: valid(Host::parse(&self.host))?,
            access: self.access.into_domain()?,
            source: self.source.into_domain()?,
            options: self.options.into_domain()?,
            retention: self.retention.into_domain()?,
            repo_subdir: valid(RepoSubdir::parse(&self.repo_subdir))?,
            targets: targets_of(self.targets)?,
        }))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum TriggerJson {
    Manual,
    Scheduled { fire_time: String },
    Retry { of: String },
}

impl From<&RunTrigger> for TriggerJson {
    fn from(t: &RunTrigger) -> Self {
        match t {
            RunTrigger::Manual => Self::Manual,
            RunTrigger::Scheduled { fire_time } => Self::Scheduled {
                fire_time: ts(*fire_time),
            },
            RunTrigger::Retry { of } => Self::Retry { of: of.to_string() },
        }
    }
}

impl TriggerJson {
    pub(crate) fn into_domain(self) -> Result<RunTrigger, RepoError> {
        Ok(match self {
            Self::Manual => RunTrigger::Manual,
            Self::Scheduled { fire_time } => RunTrigger::Scheduled {
                fire_time: parse_ts(&fire_time)?,
            },
            Self::Retry { of } => RunTrigger::Retry { of: parse(&of)? },
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct RunErrorJson {
    kind: String,
    code: String,
    pub(crate) message: String,
}

impl From<&RunError> for RunErrorJson {
    fn from(e: &RunError) -> Self {
        Self {
            kind: e.kind().as_str().to_owned(),
            code: e.code().as_str().to_owned(),
            message: e.message().to_owned(),
        }
    }
}

impl RunErrorJson {
    pub(crate) fn into_domain(self) -> Result<RunError, RepoError> {
        Ok(RunError::new(
            enums::run_error_kind(&self.kind)?,
            valid(ErrorCode::new(&self.code))?,
            self.message,
        ))
    }
}

/// One slice of the breakdown of a version.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ContentsItemJson {
    label: String,
    bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    items: Option<u64>,
}

impl From<&ContentsItem> for ContentsItemJson {
    fn from(i: &ContentsItem) -> Self {
        Self {
            label: i.label.clone(),
            bytes: i.bytes.bytes(),
            items: i.items,
        }
    }
}

impl From<ContentsItemJson> for ContentsItem {
    fn from(i: ContentsItemJson) -> Self {
        Self::new(i.label, ByteSize::new(i.bytes), i.items)
    }
}

fn items_json(items: &[ContentsItem]) -> Vec<ContentsItemJson> {
    items.iter().map(Into::into).collect()
}

fn items_of(items: Vec<ContentsItemJson>) -> Vec<ContentsItem> {
    items.into_iter().map(Into::into).collect()
}

/// `server_version` and `breakdown` were added after the first schema: absent in older rows.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum ContentsJson {
    Database {
        tables: u32,
        rows: u64,
        excluded_data: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server_version: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        breakdown: Vec<ContentsItemJson>,
    },
    Files {
        files: u64,
        directories: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        breakdown: Vec<ContentsItemJson>,
    },
}

impl From<&ContentsSummary> for ContentsJson {
    fn from(c: &ContentsSummary) -> Self {
        match c {
            ContentsSummary::Database {
                tables,
                rows,
                excluded_data,
                server_version,
                breakdown,
            } => Self::Database {
                tables: *tables,
                rows: *rows,
                excluded_data: excluded_data.clone(),
                server_version: server_version.clone(),
                breakdown: items_json(breakdown),
            },
            ContentsSummary::Files {
                files,
                directories,
                breakdown,
            } => Self::Files {
                files: *files,
                directories: *directories,
                breakdown: items_json(breakdown),
            },
        }
    }
}

impl From<ContentsJson> for ContentsSummary {
    fn from(c: ContentsJson) -> Self {
        match c {
            ContentsJson::Database {
                tables,
                rows,
                excluded_data,
                server_version,
                breakdown,
            } => Self::Database {
                tables,
                rows,
                excluded_data,
                server_version,
                breakdown: items_of(breakdown),
            },
            ContentsJson::Files {
                files,
                directories,
                breakdown,
            } => Self::Files {
                files,
                directories,
                breakdown: items_of(breakdown),
            },
        }
    }
}
