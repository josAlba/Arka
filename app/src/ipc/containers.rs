//! Containers (SDD §9.2, §9.3, §15, ADR-010): the tab, the user groups, the monitoring
//! mode of each server, the global pause and the telemetry (`set_container_watch`).
//! The monitor is read-only; phase 3 adds the confirmed actions of the user (restart, stop,
//! start), the logs (streamed over a channel, never stored), the aggregated metrics history
//! and the database containers (RF-32, RF-33).

use arka_application::containers::commands::{
    ChangeContainerGroupAppearance, CreateContainerGroup, DeleteContainerGroup,
    MoveContainerToGroup, PauseContainerMonitoring, RenameContainerGroup, ReorderContainerGroups,
    ResumeContainerMonitoring, SetContainerGroupSelectors, SetContainerMonitoring,
};
use arka_application::containers::dto::{
    ContainerConnectionEvent, ContainerDetailDto, ContainerMapDto, ContainerMetricsEvent,
    ContainerTargetDto, MembershipPreviewDto, MetricsSeriesDto, MonitoringModeDto, MoveOutcomeDto,
    SelectorDto,
};
use arka_application::containers::queries::{
    GetContainerDetail, GetContainerMap, PreviewGroupMembership,
};
use arka_application::dto::{IconRefDto, IdentityColorDto};
use arka_domain::shared::ServerId;
use serde::{Deserialize, Serialize};
use tauri::State;

use super::{AppState, IpcError, backend};
use crate::events::{CONTAINERS_CONNECTION, CONTAINERS_METRICS};

/// `GetContainerMap`: servers with Docker, compose projects, containers and groups.
#[tauri::command]
#[specta::specta]
pub async fn get_container_map(state: State<'_, AppState>) -> Result<ContainerMapDto, IpcError> {
    Ok(backend(&state).await?.ask(GetContainerMap).await?)
}

/// `PreviewGroupMembership`: who would enter, leave or stay out (rule editor).
#[tauri::command]
#[specta::specta]
pub async fn preview_group_membership(
    state: State<'_, AppState>,
    group_id: Option<String>,
    selectors: Vec<SelectorDto>,
) -> Result<MembershipPreviewDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(PreviewGroupMembership {
            group_id,
            selectors,
        })
        .await?)
}

/// `GetContainerDetail`: the side panel (live part only with monitoring active).
#[tauri::command]
#[specta::specta]
pub async fn get_container_detail(
    state: State<'_, AppState>,
    server_id: String,
    container_id: String,
) -> Result<ContainerDetailDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(GetContainerDetail {
            server_id,
            container_id,
        })
        .await?)
}

/// `CreateContainerGroup` (at the end). Resolves with its id.
#[tauri::command]
#[specta::specta]
pub async fn create_container_group(
    state: State<'_, AppState>,
    name: String,
    color: Option<IdentityColorDto>,
    icon: Option<IconRefDto>,
) -> Result<String, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(CreateContainerGroup { name, color, icon })
        .await?
        .to_string())
}

/// `RenameContainerGroup`.
#[tauri::command]
#[specta::specta]
pub async fn rename_container_group(
    state: State<'_, AppState>,
    group_id: String,
    name: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(RenameContainerGroup { group_id, name })
        .await?)
}

/// `ChangeContainerGroupAppearance`: colour and library icon.
#[tauri::command]
#[specta::specta]
pub async fn change_container_group_appearance(
    state: State<'_, AppState>,
    group_id: String,
    color: IdentityColorDto,
    icon: Option<IconRefDto>,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(ChangeContainerGroupAppearance {
            group_id,
            color,
            icon,
        })
        .await?)
}

/// `ReorderContainerGroups`: every group id, in the new order.
#[tauri::command]
#[specta::specta]
pub async fn reorder_container_groups(
    state: State<'_, AppState>,
    group_ids: Vec<String>,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(ReorderContainerGroups { group_ids })
        .await?)
}

/// `SetContainerGroupSelectors`: the rules of a group.
#[tauri::command]
#[specta::specta]
pub async fn set_container_group_selectors(
    state: State<'_, AppState>,
    group_id: String,
    selectors: Vec<SelectorDto>,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(SetContainerGroupSelectors {
            group_id,
            selectors,
        })
        .await?)
}

/// `MoveContainerToGroup` (`groupId: null` = "Sin grupo"). Reports an earlier pattern that
/// keeps the container.
#[tauri::command]
#[specta::specta]
pub async fn move_container_to_group(
    state: State<'_, AppState>,
    target: ContainerTargetDto,
    group_id: Option<String>,
) -> Result<MoveOutcomeDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(MoveContainerToGroup { target, group_id })
        .await?)
}

/// `DeleteContainerGroup`: its containers go to "Sin grupo".
#[tauri::command]
#[specta::specta]
pub async fn delete_container_group(
    state: State<'_, AppState>,
    group_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(DeleteContainerGroup { group_id })
        .await?)
}

/// `SetContainerMonitoring`: `off` | `onDemand` | `always` of a server.
#[tauri::command]
#[specta::specta]
pub async fn set_container_monitoring(
    state: State<'_, AppState>,
    server_id: String,
    mode: MonitoringModeDto,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(SetContainerMonitoring { server_id, mode })
        .await?)
}

/// `PauseContainerMonitoring` / `ResumeContainerMonitoring` (global switch).
#[tauri::command]
#[specta::specta]
pub async fn set_container_monitoring_paused(
    state: State<'_, AppState>,
    paused: bool,
) -> Result<(), IpcError> {
    let backend = backend(&state).await?;
    if paused {
        backend.dispatch(PauseContainerMonitoring).await?;
    } else {
        backend.dispatch(ResumeContainerMonitoring).await?;
    }
    // A setting, not a domain event: the tab refetches on its own.
    backend.containers_changed();
    Ok(())
}

/// The servers the UI is looking at (the tab visible or a panel open; empty when it
/// hides). Not a CQRS command and it leaves no trace: it only changes the cadence of the
/// monitor (SDD §10.5).
#[tauri::command]
#[specta::specta]
pub async fn set_container_watch(
    state: State<'_, AppState>,
    server_ids: Vec<String>,
) -> Result<(), IpcError> {
    let ids = server_ids
        .iter()
        .map(|id| id.parse::<ServerId>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(arka_application::AppError::from)?;
    backend(&state).await?.containers().monitor.set_watch(&ids);
    Ok(())
}

/// The last 10 minutes of the metrics of the containers of a server (telemetry in memory).
#[tauri::command]
#[specta::specta]
pub async fn get_container_metrics(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<MetricsSeriesDto>, IpcError> {
    let id = server_id
        .parse::<ServerId>()
        .map_err(arka_application::AppError::from)?;
    Ok(backend(&state)
        .await?
        .containers()
        .monitor
        .metrics_history(id))
}

/// `containers://metrics`: one per watched server, ≤ 1 every 2 s.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct ContainerMetricsPayload(pub ContainerMetricsEvent);

impl tauri_specta::Event for ContainerMetricsPayload {
    const NAME: &'static str = CONTAINERS_METRICS;
}

/// `containers://connection`: off | connecting | live | idle | unreachable.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct ContainerConnectionPayload(pub ContainerConnectionEvent);

impl tauri_specta::Event for ContainerConnectionPayload {
    const NAME: &'static str = CONTAINERS_CONNECTION;
}

// --- Phase 3 (RF-32, RF-33) -----------------------------------------------------------------

/// `RunContainerAction`: restart, stop or start (confirmed with the container name). Waits
/// for a running backup or restore of the server.
#[tauri::command]
#[specta::specta]
pub async fn run_container_action(
    state: State<'_, AppState>,
    server_id: String,
    container_id: String,
    action: arka_application::containers::dto::ContainerActionDto,
    confirmation: Option<String>,
) -> Result<arka_application::containers::dto::ContainerActionResultDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(arka_application::containers::commands::RunContainerAction {
            server_id,
            container_id,
            action,
            confirmation,
        })
        .await?)
}

/// Sends the logs to the two channels of the viewer (never stored nor logged). UTF-8 is
/// decoded **across** chunks (a `ñ` split between two reads is not `�`) and small chunks are
/// grouped before sending, so a fast `follow` does not flood the webview with JSON.
#[derive(Clone)]
struct LogChannels(std::sync::Arc<LogState>);

struct LogState {
    chunks: tauri::ipc::Channel<arka_application::containers::dto::ContainerLogChunkDto>,
    end: tauri::ipc::Channel<arka_application::containers::dto::ContainerLogsEndDto>,
    pending: std::sync::Mutex<PendingLogs>,
}

#[derive(Default)]
struct PendingLogs {
    /// Bytes of an incomplete UTF-8 sequence of each stream.
    carry: [Vec<u8>; 2],
    /// Decoded text not sent yet.
    text: [String; 2],
    /// When the last chunk of each stream was sent.
    last: [Option<std::time::Instant>; 2],
    /// A delayed send of each stream is on its way.
    scheduled: [bool; 2],
}

impl LogChannels {
    fn new(
        chunks: tauri::ipc::Channel<arka_application::containers::dto::ContainerLogChunkDto>,
        end: tauri::ipc::Channel<arka_application::containers::dto::ContainerLogsEndDto>,
    ) -> Self {
        Self(std::sync::Arc::new(LogState {
            chunks,
            end,
            pending: std::sync::Mutex::new(PendingLogs::default()),
        }))
    }

    /// One chunk of one stream; `flush` sends even a small one.
    fn push(&self, stream: usize, data: &[u8], flush: bool) {
        use arka_application::containers::dto::{ContainerLogChunkDto, LogStreamDto};
        let mut pending = match self.0.pending.lock() {
            Ok(p) => p,
            Err(poisoned) => poisoned.into_inner(),
        };
        pending.carry[stream].extend_from_slice(data);
        let mut carry = std::mem::take(&mut pending.carry[stream]);
        let decoded = match std::str::from_utf8(&carry) {
            Ok(text) => {
                let text = text.to_owned();
                carry.clear();
                text
            }
            Err(e) => {
                let valid = e.valid_up_to();
                let text = String::from_utf8_lossy(&carry[..valid]).into_owned();
                let rest = carry.split_off(valid);
                // Up to 3 bytes are an incomplete character: keep them for the next read.
                if rest.len() >= 4 {
                    pending.text[stream].push_str(&text);
                    pending.text[stream].push_str(&String::from_utf8_lossy(&rest));
                    carry.clear();
                    String::new()
                } else {
                    carry = rest;
                    text
                }
            }
        };
        pending.carry[stream] = carry;
        pending.text[stream].push_str(&decoded);
        let now = std::time::Instant::now();
        let due = pending.last[stream].is_none_or(|t| now.duration_since(t).as_millis() >= 50);
        if !flush && pending.text[stream].len() < 16 * 1024 && !due {
            // Nothing else may come for hours (a quiet container): it goes on its own soon.
            if !pending.text[stream].is_empty() && !pending.scheduled[stream] {
                pending.scheduled[stream] = true;
                let me = self.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    me.push(stream, b"", true);
                });
            }
            return;
        }
        if flush {
            pending.scheduled[stream] = false;
        }
        let text = std::mem::take(&mut pending.text[stream]);
        if text.is_empty() {
            return;
        }
        pending.last[stream] = Some(now);
        let chunk = ContainerLogChunkDto {
            stream: if stream == 1 {
                LogStreamDto::Stderr
            } else {
                LogStreamDto::Stdout
            },
            text,
        };
        // Still locked: the delayed send and the next chunk must not swap places.
        if self.0.chunks.send(chunk).is_err() {
            tracing::debug!("container logs not delivered");
        }
    }
}

impl arka_application::containers::ports::LogSink for LogChannels {
    fn chunk(&self, stderr: bool, data: Vec<u8>) {
        let stream = usize::from(stderr);
        // The first chunk of a burst is sent at once; the rest group until 16 KiB or 50 ms.
        self.push(stream, &data, false);
    }

    fn ended(&self, end: arka_application::containers::ports::LogsEnd) {
        use arka_application::containers::dto::{ContainerLogsEndDto, LogsEndReasonDto};
        // What was left in the decoder goes now (an incomplete sequence is shown lossy).
        for stream in 0..2 {
            let mut pending = match self.0.pending.lock() {
                Ok(p) => p,
                Err(poisoned) => poisoned.into_inner(),
            };
            let carry = std::mem::take(&mut pending.carry[stream]);
            if !carry.is_empty() {
                pending.text[stream].push_str(&String::from_utf8_lossy(&carry));
            }
            drop(pending);
            self.push(stream, b"", true);
        }
        use arka_application::containers::ports::LogsEnd;
        let dto = match end {
            LogsEnd::Finished => ContainerLogsEndDto {
                reason: LogsEndReasonDto::Finished,
                message: None,
            },
            LogsEnd::Closed => ContainerLogsEndDto {
                reason: LogsEndReasonDto::Closed,
                message: None,
            },
            LogsEnd::Failed(message) => ContainerLogsEndDto {
                reason: LogsEndReasonDto::Error,
                message: Some(message),
            },
        };
        if self.0.end.send(dto).is_err() {
            tracing::debug!("container logs end not delivered");
        }
    }
}

/// `OpenContainerLogs`: the chunks arrive on `chunks` and the end, once, on `ended`.
#[tauri::command]
#[specta::specta]
#[allow(clippy::too_many_arguments)]
pub async fn open_container_logs(
    state: State<'_, AppState>,
    server_id: String,
    container_id: String,
    tail: u32,
    follow: bool,
    timestamps: bool,
    chunks: tauri::ipc::Channel<arka_application::containers::dto::ContainerLogChunkDto>,
    ended: tauri::ipc::Channel<arka_application::containers::dto::ContainerLogsEndDto>,
) -> Result<arka_application::containers::dto::ContainerLogsOpenedDto, IpcError> {
    // A `tail` from the renderer is capped: `docker logs --tail` with a huge number is a
    // slow, memory-hungry request.
    let tail = tail.min(10_000);
    Ok(backend(&state)
        .await?
        .dispatch(arka_application::containers::commands::OpenContainerLogs {
            server_id,
            container_id,
            request: arka_application::containers::ports::LogsRequest {
                tail,
                follow,
                timestamps,
            },
            sink: std::sync::Arc::new(LogChannels::new(chunks, ended)),
        })
        .await?)
}

/// `CloseContainerLogs`: the viewer closed.
#[tauri::command]
#[specta::specta]
pub async fn close_container_logs(
    state: State<'_, AppState>,
    logs_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(arka_application::containers::commands::CloseContainerLogs { logs_id })
        .await?)
}

/// `GetContainerMetricsHistory`: 24 h of minutes, 7 or 30 days of hours.
#[tauri::command]
#[specta::specta]
pub async fn get_container_metrics_history(
    state: State<'_, AppState>,
    server_id: String,
    container_name: String,
    range: arka_application::containers::dto::MetricsHistoryRangeDto,
) -> Result<arka_application::containers::dto::MetricsHistoryDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(
            arka_application::containers::queries::GetContainerMetricsHistory {
                server_id,
                container_name,
                range,
            },
        )
        .await?)
}

/// `ListContainerDatabases`: tests the login through `docker exec` (nothing is stored).
#[tauri::command]
#[specta::specta]
pub async fn list_container_databases(
    state: State<'_, AppState>,
    server_id: String,
    container_name: String,
    engine: arka_application::containers::dto::ContainerDbEngineDto,
    user: String,
    password: String,
) -> Result<Vec<arka_application::containers::dto::ContainerDatabaseDto>, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(
            arka_application::containers::queries::ListContainerDatabases {
                server_id,
                container_name,
                engine,
                user,
                password: secrecy::SecretString::from(password),
            },
        )
        .await?)
}

/// `SetContainerDbCredentials`: the password to the keychain.
#[tauri::command]
#[specta::specta]
pub async fn set_container_db_credentials(
    state: State<'_, AppState>,
    server_id: String,
    container_name: String,
    user: String,
    password: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(
            arka_application::containers::commands::SetContainerDbCredentials {
                server_id,
                container_name,
                user,
                password: secrecy::SecretString::from(password),
            },
        )
        .await?)
}

/// `ListDockerVolumes` (RF-58): the volumes of the Docker engine of a server and the
/// containers that mount them, for the task wizard.
#[tauri::command]
#[specta::specta]
pub async fn list_docker_volumes(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<arka_application::containers::dto::DockerVolumeDto>, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(arka_application::containers::queries::ListDockerVolumes { server_id })
        .await?)
}
