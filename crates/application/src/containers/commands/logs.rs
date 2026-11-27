//! `OpenContainerLogs` / `CloseContainerLogs` (RF-32): the logs of a container streamed to
//! the UI. Never stored nor logged: only "logs abiertos" stays in the activity (audit).
//!
//! The monitoring of the server must be on and not paused. A stream does not take the slot
//! of the server (it changes nothing and a `follow` may last hours).

use std::sync::Arc;

use arka_domain::containers::{ActionOutcome, ContainerAction, ContainerId};
use arka_domain::shared::{RunId, ServerId};
use async_trait::async_trait;

use super::run_action::audit;
use crate::bus::{Command, CommandHandler};
use crate::containers::ContainersContext;
use crate::containers::dto::ContainerLogsOpenedDto;
use crate::containers::logs::{MAX_LOG_STREAMS, SessionSink};
use crate::containers::ports::{LogSink, LogsRequest};
use crate::containers::support::{docker_access, ensure_actions_available};
use crate::error::AppError;
use crate::support::{load_server, parse_id};

/// Most lines one request may ask for.
pub const MAX_TAIL: u32 = 5_000;

/// Opens the logs of a container.
pub struct OpenContainerLogs {
    pub server_id: String,
    pub container_id: String,
    pub request: LogsRequest,
    /// Where the chunks go (the channel of the UI).
    pub sink: Arc<dyn LogSink>,
}

impl std::fmt::Debug for OpenContainerLogs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenContainerLogs")
            .field("server_id", &self.server_id)
            .field("container_id", &self.container_id)
            .field("request", &self.request)
            .finish_non_exhaustive()
    }
}

impl Command for OpenContainerLogs {
    type Output = ContainerLogsOpenedDto;
    const NAME: &'static str = "OpenContainerLogs";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        ContainerId::new(&self.container_id)?;
        if self.request.tail == 0 || self.request.tail > MAX_TAIL {
            return Err(arka_domain::DomainError::InvalidValue {
                field: "tail",
                reason: format!("must be 1..={MAX_TAIL}"),
            }
            .into());
        }
        Ok(())
    }
}

pub struct OpenContainerLogsHandler {
    ctx: ContainersContext,
}

impl OpenContainerLogsHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<OpenContainerLogs> for OpenContainerLogsHandler {
    async fn handle(&self, cmd: OpenContainerLogs) -> Result<ContainerLogsOpenedDto, AppError> {
        let ctx = &self.ctx;
        let server_id: ServerId = parse_id(&cmd.server_id)?;
        let id = ContainerId::new(&cmd.container_id)?;
        let server = load_server(&*ctx.servers, server_id).await?;
        ensure_actions_available(&server, ctx.switch.paused())?;
        let known = ctx
            .inventories
            .get(server_id)
            .await?
            .is_some_and(|inv| inv.container(&id).is_some());
        if !known {
            return Err(AppError::not_found("container", id.short()));
        }
        if ctx.logs.len() >= MAX_LOG_STREAMS {
            return Err(AppError::Unavailable(format!(
                "too many log streams open (at most {MAX_LOG_STREAMS})"
            )));
        }
        let conn = docker_access(&*ctx.secrets, &server).await?;
        let logs_id = format!("logs-{}", RunId::new());
        let cancel = tokio_util::sync::CancellationToken::new();
        ctx.logs.insert(logs_id.clone(), cancel.clone());
        let sink = Arc::new(SessionSink {
            id: logs_id.clone(),
            sessions: ctx.logs.clone(),
            ui: cmd.sink,
        });
        if let Err(e) = ctx
            .actuator
            .open_logs(&conn, &id, cmd.request, sink, cancel)
            .await
        {
            ctx.logs.remove(&logs_id);
            return Err(e.into());
        }
        if let Err(e) = audit(
            &*ctx.inventories,
            &*ctx.clock,
            server_id,
            &id,
            ContainerAction::ViewLogs,
            ActionOutcome::Done,
        )
        .await
        {
            tracing::warn!(server_id = %server_id, error = %e, "opened logs not audited");
        }
        Ok(ContainerLogsOpenedDto { logs_id })
    }
}

/// Closes a log stream (the tab closed). Unknown ids are fine (it already ended).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CloseContainerLogs {
    pub logs_id: String,
}

impl Command for CloseContainerLogs {
    type Output = ();
    const NAME: &'static str = "CloseContainerLogs";
    const TRANSACTIONAL: bool = false;
}

pub struct CloseContainerLogsHandler {
    ctx: ContainersContext,
}

impl CloseContainerLogsHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<CloseContainerLogs> for CloseContainerLogsHandler {
    async fn handle(&self, cmd: CloseContainerLogs) -> Result<(), AppError> {
        self.ctx.logs.close(&cmd.logs_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use arka_domain::DomainEvent;
    use arka_domain::containers::ContainerEvent;
    use futures::executor::block_on;

    use super::*;
    use crate::containers::ports::LogsEnd;
    use crate::containers::testing::{CollectingLogSink, ContainersEnv, container_id};

    fn open(
        env: &ContainersEnv,
        server: ServerId,
        follow: bool,
        sink: Arc<CollectingLogSink>,
    ) -> Result<ContainerLogsOpenedDto, AppError> {
        block_on(env.commands().dispatch(OpenContainerLogs {
            server_id: server.to_string(),
            container_id: container_id(1).to_string(),
            request: LogsRequest {
                tail: 100,
                follow,
                timestamps: false,
            },
            sink,
        }))
    }

    #[test]
    fn logs_stream_to_the_sink_and_close_without_any_slot() {
        let env = ContainersEnv::new();
        let server = env.seed_inventory("web-01", &[("shop-db", None)]);
        let sink = Arc::new(CollectingLogSink::default());
        let opened = open(&env, server, true, sink.clone()).unwrap();
        assert_eq!(env.logs.len(), 1);
        assert_eq!(sink.chunks.lock().unwrap().len(), 3);
        assert!(sink.chunks.lock().unwrap()[2].0, "stderr is told apart");
        assert!(env.slots.acquired().is_empty(), "logs never take the slot");
        block_on(env.commands().dispatch(CloseContainerLogs {
            logs_id: opened.logs_id,
        }))
        .unwrap();
        for _ in 0..200 {
            if sink.end.lock().unwrap().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*sink.end.lock().unwrap(), Some(LogsEnd::Closed));
        assert!(env.logs.is_empty());
        // Audited, never the content.
        assert!(env.events().iter().any(|e| matches!(
            e,
            DomainEvent::Containers(ContainerEvent::ContainerActionPerformed {
                action: ContainerAction::ViewLogs,
                ..
            })
        )));
        assert_eq!(env.actuator.logs_opened.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn logs_need_the_monitoring_and_a_valid_tail() {
        let env = ContainersEnv::new();
        let server = env.seed_inventory("web-01", &[("shop-db", None)]);
        block_on(
            crate::containers::ports::ContainerMonitoringSwitch::set_paused(&*env.switch, true),
        )
        .unwrap();
        let err = open(&env, server, false, Arc::new(CollectingLogSink::default())).unwrap_err();
        assert_eq!(err.code(), "container_monitoring_off");
        let bad = OpenContainerLogs {
            server_id: server.to_string(),
            container_id: container_id(1).to_string(),
            request: LogsRequest {
                tail: 0,
                follow: false,
                timestamps: false,
            },
            sink: Arc::new(CollectingLogSink::default()),
        };
        assert!(bad.validate().is_err());
    }
}
