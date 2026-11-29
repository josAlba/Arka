//! `ContainerActuator` over [`arka_engines::docker::DockerActionClient`] (RF-32): restart,
//! stop, start and logs through the **actions** allowlist, on a connection of its own (never
//! the monitor's). Only to a confirmed SSH host key.

use std::sync::Arc;

use arka_application::containers::ports::{
    ActionDone, ContainerActuator, LogSink, LogsEnd, LogsRequest,
};
use arka_application::ports::{ConnectorError, ConnectorErrorKind, ResolvedAccess};
use arka_domain::containers::{ContainerAction, ContainerId};
use arka_engines::docker::{self, ContainerOp, DockerActionClient, LogsOptions};
use async_trait::async_trait;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::probe::{HostKeys, engine_error, target};

/// Chunks buffered between the engine and the UI.
const LOG_BUFFER: usize = 64;

/// The actions of the user on containers.
#[derive(Debug, Clone, Copy, Default)]
pub struct DockerActuator;

impl DockerActuator {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    async fn connect(conn: &ResolvedAccess) -> Result<DockerActionClient, ConnectorError> {
        let target = target(conn, HostKeys::RequireTrusted)?;
        DockerActionClient::connect(&target)
            .await
            .map_err(engine_error)
    }
}

fn op(action: ContainerAction) -> Result<ContainerOp, ConnectorError> {
    match action {
        ContainerAction::Start => Ok(ContainerOp::Start),
        ContainerAction::Stop => Ok(ContainerOp::Stop),
        ContainerAction::Restart => Ok(ContainerOp::Restart),
        ContainerAction::Pause => Ok(ContainerOp::Pause),
        ContainerAction::Unpause => Ok(ContainerOp::Unpause),
        ContainerAction::ViewLogs => Err(ConnectorError::new(
            ConnectorErrorKind::InvalidInput,
            "the logs are opened with open_logs",
        )),
    }
}

#[async_trait]
impl ContainerActuator for DockerActuator {
    async fn act(
        &self,
        conn: &ResolvedAccess,
        id: &ContainerId,
        action: ContainerAction,
    ) -> Result<ActionDone, ConnectorError> {
        let op = op(action)?;
        let client = Self::connect(conn).await?;
        let result = client.act(op, id.as_str()).await;
        client.close().await;
        match result.map_err(engine_error)? {
            docker::ActionDone::Done => Ok(ActionDone::Done),
            docker::ActionDone::AlreadyInState => Ok(ActionDone::AlreadyInState),
        }
    }

    async fn open_logs(
        &self,
        conn: &ResolvedAccess,
        id: &ContainerId,
        request: LogsRequest,
        sink: Arc<dyn LogSink>,
        cancel: CancellationToken,
    ) -> Result<(), ConnectorError> {
        let client = Self::connect(conn).await?;
        let options = LogsOptions {
            tail: request.tail,
            follow: request.follow,
            timestamps: request.timestamps,
        };
        let id = id.as_str().to_owned();
        let (tx, mut rx) = mpsc::channel(LOG_BUFFER);
        let forward_sink = Arc::clone(&sink);
        let forward = tokio::spawn(async move {
            while let Some(chunk) = rx.recv().await {
                let chunk: docker::LogChunk = chunk;
                forward_sink.chunk(chunk.stderr, chunk.data);
            }
        });
        tokio::spawn(async move {
            let result = client.logs(&id, options, &tx, &cancel).await;
            drop(tx);
            client.close().await;
            let _ = forward.await;
            sink.ended(match result {
                _ if cancel.is_cancelled() => LogsEnd::Closed,
                Ok(()) => LogsEnd::Finished,
                Err(e) => LogsEnd::Failed(engine_error(e).message),
            });
        });
        Ok(())
    }
}
