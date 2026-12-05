//! Runs: live progress, state events and the run detail (Gantt of phases).

use arka_domain::DomainEvent;
use arka_domain::execution::{BackupRun, PhaseOutcome, RunErrorKind};

use super::{PreparingStepDto, RunPhaseDto, RunStateDto, TriggerDto, timestamp};
use crate::ports::{RunLogLevel, RunLogLine};

/// `run://progress` sample of one active run (ephemeral telemetry, SDD §10.4).
/// `bytes_done` / `bytes_total` measure the **whole pipeline** (extract + compress + verify),
/// not the current phase; `items_*` count the items of the current phase.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RunProgressDto {
    /// Present after the first attempt.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub retry_attempt: Option<u8>,
    /// Progress of a live attempt after accounting for revised size estimates.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub percent: Option<u8>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub files_per_second: Option<u64>,
    pub run_id: String,
    pub plan_id: String,
    pub server_id: String,
    pub phase: RunPhaseDto,
    pub bytes_done: u64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub bytes_total: Option<u64>,
    pub items_done: u64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub items_total: Option<u64>,
    pub throughput_bps: u64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub eta_s: Option<u64>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub current_item: Option<String>,
    /// The bandwidth limit slowing the run down now (SDD §10.17), in bytes per second.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub limit_bps: Option<u64>,
    /// What Preparing is doing now. While it walks the source, `items_done` counts the
    /// files found and `current_item` is the folder being read.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub step: Option<PreparingStepDto>,
    /// Bytes of the files found so far while walking the source (Preparing).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub found_bytes: Option<u64>,
    /// Folders read so far while walking the source (Preparing).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub found_dirs: Option<u64>,
}

/// `run://state` payload, emitted on every run transition.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RunStateEvent {
    pub run_id: String,
    pub plan_id: String,
    pub server_id: String,
    pub state: RunStateDto,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub phase: Option<RunPhaseDto>,
}

impl RunStateEvent {
    /// Builds the UI event of a run domain event (`None` for other events and for
    /// `RunPhaseCompleted`, which does not change the visible state).
    #[must_use]
    pub fn from_event(event: &DomainEvent) -> Option<Self> {
        let (run_id, plan_id, server_id, state, phase) = match event {
            DomainEvent::RunQueued {
                run_id,
                plan_id,
                server_id,
                ..
            } => (run_id, plan_id, server_id, RunStateDto::Queued, None),
            DomainEvent::RunStarted {
                run_id,
                plan_id,
                server_id,
                ..
            } => (run_id, plan_id, server_id, RunStateDto::Running, None),
            DomainEvent::RunPhaseStarted {
                run_id,
                plan_id,
                server_id,
                phase,
                ..
            } => (
                run_id,
                plan_id,
                server_id,
                RunStateDto::Running,
                Some((*phase).into()),
            ),
            DomainEvent::RunRetrying {
                run_id,
                plan_id,
                server_id,
                ..
            } => (run_id, plan_id, server_id, RunStateDto::Retrying, None),
            DomainEvent::RunCancellationRequested {
                run_id,
                plan_id,
                server_id,
                ..
            } => (run_id, plan_id, server_id, RunStateDto::Cancelling, None),
            DomainEvent::RunSucceeded {
                run_id,
                plan_id,
                server_id,
                ..
            } => (run_id, plan_id, server_id, RunStateDto::Succeeded, None),
            DomainEvent::RunFailed {
                run_id,
                plan_id,
                server_id,
                ..
            } => (run_id, plan_id, server_id, RunStateDto::Failed, None),
            DomainEvent::RunCancelled {
                run_id,
                plan_id,
                server_id,
                ..
            } => (run_id, plan_id, server_id, RunStateDto::Cancelled, None),
            DomainEvent::RunSkipped {
                run_id,
                plan_id,
                server_id,
                ..
            } => (run_id, plan_id, server_id, RunStateDto::Skipped, None),
            _ => return None,
        };
        Some(Self {
            run_id: run_id.to_string(),
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            state,
            phase,
        })
    }
}

/// Classified error of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RunErrorDto {
    /// `'transient' | 'permanent' | 'cancelled'`.
    pub kind: String,
    pub code: String,
    pub message: String,
}

/// One phase of one attempt (a bar of the Gantt).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PhaseDto {
    pub phase: RunPhaseDto,
    pub attempt: u8,
    pub started_at: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub finished_at: Option<String>,
    pub bytes: u64,
    pub items: u64,
    /// `'completed' | 'failed' | 'cancelled'`; absent while in progress.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub outcome: Option<String>,
}

/// `'debug' | 'info' | 'warn' | 'error'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum LogLevelDto {
    Debug,
    Info,
    Warn,
    Error,
}

impl From<RunLogLevel> for LogLevelDto {
    fn from(level: RunLogLevel) -> Self {
        match level {
            RunLogLevel::Debug => Self::Debug,
            RunLogLevel::Info => Self::Info,
            RunLogLevel::Warn => Self::Warn,
            RunLogLevel::Error => Self::Error,
        }
    }
}

/// One line of the detailed log of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RunLogLineDto {
    pub ts: String,
    pub level: LogLevelDto,
    pub message: String,
}

impl From<&RunLogLine> for RunLogLineDto {
    fn from(line: &RunLogLine) -> Self {
        Self {
            ts: timestamp(line.at),
            level: line.level.into(),
            message: line.message.clone(),
        }
    }
}

/// Output of `GetRunDetail`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RunDetailDto {
    pub run_id: String,
    pub plan_id: String,
    pub plan_name: String,
    pub server_id: String,
    pub server_name: String,
    pub trigger: TriggerDto,
    pub state: RunStateDto,
    pub attempt: u8,
    pub max_retries: u8,
    pub queued_at: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub started_at: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub finished_at: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub duration_ms: Option<u64>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub version_id: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub error: Option<RunErrorDto>,
    pub phases: Vec<PhaseDto>,
    /// File of the produced version, relative to the repository root.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub version_file: Option<String>,
    /// `~/Library/Logs/Arka/runs/<run_id>.log`.
    pub log_path: String,
    /// The detailed log, oldest first.
    pub log: Vec<RunLogLineDto>,
}

impl From<&BackupRun> for RunDetailDto {
    fn from(run: &BackupRun) -> Self {
        let plan = run.plan();
        Self {
            run_id: run.id().to_string(),
            plan_id: plan.plan_id().to_string(),
            plan_name: plan.plan_name().to_string(),
            server_id: plan.server_id().to_string(),
            server_name: plan.server_name().to_string(),
            trigger: (&run.trigger()).into(),
            state: run.state().into(),
            attempt: run.attempt(),
            max_retries: run.max_retries(),
            queued_at: timestamp(run.queued_at()),
            started_at: run.started_at().map(timestamp),
            finished_at: run.finished_at().map(timestamp),
            duration_ms: run
                .duration()
                .and_then(|d| u64::try_from(d.num_milliseconds()).ok()),
            version_id: run.produced_version().map(|v| v.to_string()),
            error: run.error().map(|e| RunErrorDto {
                kind: match e.kind() {
                    RunErrorKind::Transient => "transient",
                    RunErrorKind::Permanent => "permanent",
                    RunErrorKind::Cancelled => "cancelled",
                }
                .to_owned(),
                code: e.code().to_string(),
                message: e.message().to_owned(),
            }),
            phases: run
                .phases()
                .iter()
                .map(|p| PhaseDto {
                    phase: p.phase().into(),
                    attempt: p.attempt(),
                    started_at: timestamp(p.started_at()),
                    finished_at: p.finished_at().map(timestamp),
                    bytes: p.bytes().bytes(),
                    items: p.items(),
                    outcome: p.outcome().map(|o| match o {
                        PhaseOutcome::Completed => "completed".to_owned(),
                        PhaseOutcome::Failed => "failed".to_owned(),
                        PhaseOutcome::Cancelled => "cancelled".to_owned(),
                    }),
                })
                .collect(),
            version_file: None,
            log_path: String::new(),
            log: Vec::new(),
        }
    }
}

/// How a finished run ended (heatmap of the registry).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum FinishedOutcomeDto {
    Succeeded,
    Failed,
    /// Succeeded, but the version has warnings.
    Warnings,
    Cancelled,
}

/// A finished run (`ListRunOutcomes`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct FinishedRunDto {
    pub run_id: String,
    pub plan_id: String,
    pub server_id: String,
    /// When it started (absent if it never left the queue).
    pub started_at: Option<String>,
    pub ended_at: String,
    /// `ended_at - started_at` (0 without a start).
    pub duration_ms: u64,
    pub outcome: FinishedOutcomeDto,
    /// What made it fail or stop, as the run recorded it.
    pub error: Option<String>,
}
