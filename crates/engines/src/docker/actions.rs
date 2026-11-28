//! The client of the **actions** of the user (RF-32): restart, stop, start and logs. It is a
//! type of its own, apart from [`super::DockerClient`] (the read-only client of the monitor),
//! and every request goes through the actions list ([`super::check_action_request`],
//! [`super::ActionCli`]).

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::allowlist::{ActionCli, ActionEndpoint, ContainerOp, LogsOptions, valid_id};
use super::{DockerClient, DockerTarget, Link, LogChunk, Transport, api, cli};
use crate::common::{EngineError, Result};

/// What an action did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionDone {
    Done,
    /// HTTP 304: already started or stopped (the CLI does not tell, it says `Done`).
    AlreadyInState,
}

/// A connection used only for the actions of the user.
#[derive(Debug)]
pub struct DockerActionClient {
    inner: DockerClient,
}

fn checked(id: &str) -> Result<String> {
    let id = id.to_ascii_lowercase();
    if valid_id(&id) {
        Ok(id)
    } else {
        Err(EngineError::InvalidInput(format!(
            "docker: invalid container id {id:?}"
        )))
    }
}

impl DockerActionClient {
    /// Connects like the monitor (API over the socket, else the CLI over `exec`).
    pub async fn connect(target: &DockerTarget) -> Result<Self> {
        Ok(Self {
            inner: DockerClient::connect(target).await?,
        })
    }

    #[must_use]
    pub const fn transport(&self) -> Transport {
        self.inner.transport()
    }

    #[must_use]
    pub fn host_key_fingerprint(&self) -> Option<&str> {
        self.inner.host_key_fingerprint()
    }

    /// `start`, `stop` (10 s, then killed) or `restart`.
    pub async fn act(&self, op: ContainerOp, id: &str) -> Result<ActionDone> {
        let id = checked(id)?;
        match (self.inner.transport(), &self.inner.link) {
            (Transport::Api, link) => {
                let endpoint = ActionEndpoint::Op(op, id);
                super::check_action_request(endpoint.method(), &endpoint.path())?;
                let status = api::action(link, &self.inner.socket, &endpoint).await?;
                Ok(if status == 304 {
                    ActionDone::AlreadyInState
                } else {
                    ActionDone::Done
                })
            }
            (Transport::Cli, Link::Ssh(handle)) => {
                cli::run_action(handle, &ActionCli::Op(op, id)).await?;
                Ok(ActionDone::Done)
            }
            (Transport::Cli, Link::Local) => Err(EngineError::InvalidInput(
                "docker: the CLI fallback is only used over SSH".to_owned(),
            )),
        }
    }

    /// Streams the logs to `sink` until they end (`follow: false`), `cancel` fires or the
    /// receiver is dropped.
    pub async fn logs(
        &self,
        id: &str,
        options: LogsOptions,
        sink: &mpsc::Sender<LogChunk>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let id = checked(id)?;
        match (self.inner.transport(), &self.inner.link) {
            (Transport::Api, link) => {
                let endpoint = ActionEndpoint::Logs(id, options);
                super::check_action_request(endpoint.method(), &endpoint.path())?;
                api::logs(link, &self.inner.socket, &endpoint, sink, cancel).await
            }
            (Transport::Cli, Link::Ssh(handle)) => {
                cli::stream_logs(handle, &ActionCli::Logs(id, options), sink, cancel).await
            }
            (Transport::Cli, Link::Local) => Err(EngineError::InvalidInput(
                "docker: the CLI fallback is only used over SSH".to_owned(),
            )),
        }
    }

    /// Disconnects (idempotent).
    pub async fn close(&self) {
        self.inner.close().await;
    }
}
