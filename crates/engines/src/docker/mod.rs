//! Read-only client of the Docker engine (ADR-010).
//!
//! - **Transport**: over SSH (`russh`, the same login and TOFU check as SFTP) each request
//!   opens a `direct-streamlocal` channel to the socket of the engine and speaks HTTP/1.1
//!   with `hyper`; on this Mac it connects to the Unix socket. If the server forbids socket
//!   forwarding (`AllowStreamLocalForwarding no`), the client falls back to `docker …
//!   --format json` over an `exec` channel.
//! - **Read-only**: every request goes through the [`allowlist`] (`GET /version`, `/info`,
//!   `/containers/json`, `/containers/{id}/json` and `/containers/{id}/stats` one-shot; and
//!   their CLI equivalents). Anything else is refused before it is sent.
//! - **No environment variables**: the parsers skip `Env` and the CLI template never asks
//!   for it.
//! - One SSH connection per client, at most [`MAX_CHANNELS`] channels at once.

mod actions;
pub mod allowlist;
mod api;
mod cli;
pub mod db_exec;
mod model;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use russh::client::Handle;
use tokio::sync::Semaphore;

pub use actions::{ActionDone, DockerActionClient};
pub use allowlist::{
    ActionCli, ActionEndpoint, CliCommand, ContainerOp, Endpoint, LogsOptions,
    check_action_request, check_request,
};

use crate::common::{EngineError, Result};
use crate::ssh_tunnel::{Checker, SshTunnelInfo};

/// Concurrent channels of one client (SDD §10.5: at most 8).
pub const MAX_CHANNELS: usize = 8;
/// Time to connect and authenticate.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// Time of one request.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Largest answer accepted (a list of thousands of containers fits).
pub const MAX_BODY: usize = 32 * 1024 * 1024;

/// Where the engine is.
#[derive(Debug, Clone)]
pub enum DockerTarget {
    /// A server: its SSH login (with the expected host key) and the path of the socket.
    Ssh { ssh: SshTunnelInfo, socket: String },
    /// This Mac.
    Local { socket: String },
}

/// How the client talks to the engine once connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// HTTP over the socket (forwarded or local).
    Api,
    /// `docker … --format json` over `exec`.
    Cli,
}

/// Why the engine is not available (for the node of the server).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockerFailure {
    Auth,
    HostKey,
    SocketPermission,
    DockerStopped,
    ForwardingForbidden,
    Network,
    Api,
}

const FORWARDING: &str = "docker: socket forwarding is not allowed";
const SOCKET_DENIED: &str = "docker: permission denied on the socket";
const NO_DAEMON: &str = "docker: the engine does not answer on";

/// Classifies an error of this module.
#[must_use]
pub fn failure_of(error: &EngineError) -> DockerFailure {
    match error {
        EngineError::Auth(_) => DockerFailure::Auth,
        EngineError::HostKeyMismatch { .. } | EngineError::HostKeyUnconfirmed { .. } => {
            DockerFailure::HostKey
        }
        EngineError::Network(_) | EngineError::Timeout(_) => DockerFailure::Network,
        EngineError::PermissionDenied(m) if m.starts_with(FORWARDING) => {
            DockerFailure::ForwardingForbidden
        }
        EngineError::PermissionDenied(_) => DockerFailure::SocketPermission,
        EngineError::NotFound(m) if m.starts_with(NO_DAEMON) => DockerFailure::DockerStopped,
        _ => DockerFailure::Api,
    }
}

/// `GET /version`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineVersion {
    pub version: String,
    pub api_version: String,
}

/// `GET /info`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineInfo {
    pub cpus: u32,
    pub memory_bytes: u64,
    pub containers: u32,
}

/// A port of a container.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PortMapping {
    pub private: u16,
    pub public: Option<u16>,
    pub protocol: String,
}

/// One item of `GET /containers/json?all=true`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerSummary {
    /// 64 lowercase hex.
    pub id: String,
    /// Without the leading `/`.
    pub name: String,
    pub image: String,
    /// `running`, `exited`…
    pub state: String,
    /// `Up 2 hours (healthy)`, `Exited (137) 3 minutes ago`.
    pub status: String,
    pub labels: BTreeMap<String, String>,
    pub ports: Vec<PortMapping>,
}

impl ContainerSummary {
    /// `healthy`, `unhealthy`, `starting` or `none`, from the status text.
    #[must_use]
    pub fn health(&self) -> &'static str {
        health_of_status(&self.status)
    }

    /// The exit code in `Exited (137) …`.
    #[must_use]
    pub fn exit_code(&self) -> Option<i32> {
        exit_code_of_status(&self.status)
    }

    #[must_use]
    pub fn label(&self, key: &str) -> Option<&str> {
        self.labels
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }
}

/// `healthy` / `unhealthy` / `starting` / `none` from a `docker ps` status.
#[must_use]
pub fn health_of_status(status: &str) -> &'static str {
    if status.contains("(healthy)") {
        "healthy"
    } else if status.contains("(unhealthy)") {
        "unhealthy"
    } else if status.contains("(health: starting)") {
        "starting"
    } else {
        "none"
    }
}

/// `Exited (137) 3 minutes ago` → 137.
#[must_use]
pub fn exit_code_of_status(status: &str) -> Option<i32> {
    let rest = status.trim_start().strip_prefix("Exited (")?;
    rest.split(')').next()?.trim().parse().ok()
}

/// The last healthcheck.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthLog {
    pub end: Option<String>,
    pub exit_code: Option<i64>,
    /// At most 2 000 characters.
    pub output: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthReport {
    pub status: String,
    pub failing_streak: u32,
    pub last: Option<HealthLog>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountInfo {
    pub kind: String,
    /// The name of a `volume` mount.
    pub volume: Option<String>,
    pub source: String,
    pub destination: String,
    pub read_only: bool,
}

/// A volume of the engine (RF-58).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeSummary {
    pub name: String,
    pub driver: String,
    /// Where its files are on the server (`/var/lib/docker/volumes/<name>/_data`).
    pub mountpoint: String,
}

/// A container that mounts a volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeUser {
    pub id: String,
    pub name: String,
    /// `running`, `paused`, `exited`…
    pub state: String,
}

/// `GET /containers/{id}/json` **without environment variables**.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerInspect {
    pub id: String,
    pub name: String,
    pub image: String,
    pub status: String,
    pub exit_code: i32,
    pub oom_killed: bool,
    /// RFC 3339; `None` if it never started.
    pub started_at: Option<String>,
    pub restart_count: u32,
    pub health: Option<HealthReport>,
    pub mounts: Vec<MountInfo>,
    pub networks: Vec<String>,
    pub ports: Vec<PortMapping>,
    pub labels: BTreeMap<String, String>,
    pub command: Option<String>,
    pub created: Option<String>,
}

/// CPU of a stats sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CpuStats {
    /// Counters (API): the percentage needs the previous sample.
    Counters {
        total: u64,
        system: u64,
        online_cpus: u32,
    },
    /// Already a percentage (CLI).
    Percent(f64),
}

/// One stats sample (cumulative counters of network and block I/O).
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerStats {
    pub read_at: Option<String>,
    pub cpu: CpuStats,
    pub memory_used: u64,
    pub memory_limit: Option<u64>,
    pub net_rx: u64,
    pub net_tx: u64,
    pub block_read: u64,
    pub block_write: u64,
}

/// A piece of the logs of a container (never stored nor logged by Arka).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogChunk {
    pub stderr: bool,
    pub data: Vec<u8>,
}

pub(crate) enum Link {
    Ssh(Arc<Handle<Checker>>),
    Local,
}

/// A connected, read-only client.
pub struct DockerClient {
    link: Link,
    socket: String,
    transport: Transport,
    fingerprint: Option<String>,
    channels: Arc<Semaphore>,
    closed: AtomicBool,
}

impl std::fmt::Debug for DockerClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DockerClient")
            .field("socket", &self.socket)
            .field("transport", &self.transport)
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

impl DockerClient {
    /// Connects (SSH: authenticates and checks the host key) and finds a transport: the API
    /// over the socket, else the CLI over `exec`.
    pub async fn connect(target: &DockerTarget) -> Result<Self> {
        match target {
            DockerTarget::Local { socket } => {
                let client = Self {
                    link: Link::Local,
                    socket: socket.clone(),
                    transport: Transport::Api,
                    fingerprint: None,
                    channels: Arc::new(Semaphore::new(MAX_CHANNELS)),
                    closed: AtomicBool::new(false),
                };
                client.version().await?;
                Ok(client)
            }
            DockerTarget::Ssh { ssh, socket } => {
                let connected =
                    tokio::time::timeout(CONNECT_TIMEOUT, crate::ssh_tunnel::connect_ssh(ssh))
                        .await
                        .map_err(|_| {
                            EngineError::Timeout(format!(
                                "docker: ssh to {}:{} not established after {}s",
                                ssh.host,
                                ssh.port,
                                CONNECT_TIMEOUT.as_secs()
                            ))
                        })??;
                let (handle, fingerprint) = connected;
                let mut client = Self {
                    link: Link::Ssh(Arc::new(handle)),
                    socket: socket.clone(),
                    transport: Transport::Api,
                    fingerprint: Some(fingerprint),
                    channels: Arc::new(Semaphore::new(MAX_CHANNELS)),
                    closed: AtomicBool::new(false),
                };
                match client.version().await {
                    Ok(_) => Ok(client),
                    // The server does not forward sockets (or the socket refused us): try the
                    // CLI, whose error says more.
                    Err(api)
                        if matches!(
                            api,
                            EngineError::PermissionDenied(_) | EngineError::NotFound(_)
                        ) =>
                    {
                        client.transport = Transport::Cli;
                        match client.version().await {
                            Ok(_) => {
                                tracing::info!(host = %ssh.host, "docker: socket forwarding refused, using the docker CLI");
                                Ok(client)
                            }
                            Err(EngineError::NotFound(m))
                                if m.contains("docker: command not found") =>
                            {
                                // OpenSSH answers "connect failed" whether the socket is
                                // missing, closed to the user or forwarding is forbidden:
                                // look at the socket to tell them apart.
                                let why = client.diagnose_socket().await.unwrap_or(api);
                                client.close().await;
                                Err(why)
                            }
                            Err(cli) => {
                                client.close().await;
                                Err(cli)
                            }
                        }
                    }
                    Err(e) => {
                        client.close().await;
                        Err(e)
                    }
                }
            }
        }
    }

    /// Why the socket could not be opened through the SSH connection (a read-only check
    /// of the path: missing → Docker stopped, not readable → permission, else forwarding
    /// is forbidden).
    async fn diagnose_socket(&self) -> Option<EngineError> {
        let out = self
            .cli_out(&CliCommand::ProbeSocket(self.socket.clone()))
            .await
            .ok()?;
        Some(match String::from_utf8_lossy(&out).trim() {
            "missing" => no_daemon(&self.socket),
            "denied" => socket_denied(&self.socket),
            _ => forwarding_refused(),
        })
    }

    /// The transport in use.
    #[must_use]
    pub const fn transport(&self) -> Transport {
        self.transport
    }

    /// The SSH host key of the server (`SHA256:…`), for TOFU. `None` on this Mac.
    #[must_use]
    pub fn host_key_fingerprint(&self) -> Option<&str> {
        self.fingerprint.as_deref()
    }

    async fn api_json(&self, endpoint: &Endpoint) -> Result<Vec<u8>> {
        let _permit = self
            .channels
            .acquire()
            .await
            .map_err(|_| EngineError::Internal("docker: client closed".to_owned()))?;
        api::get(&self.link, &self.socket, &endpoint.path()).await
    }

    async fn cli_out(&self, command: &CliCommand) -> Result<Vec<u8>> {
        let Link::Ssh(handle) = &self.link else {
            return Err(EngineError::InvalidInput(
                "docker: the CLI fallback is only used over SSH".to_owned(),
            ));
        };
        let _permit = self
            .channels
            .acquire()
            .await
            .map_err(|_| EngineError::Internal("docker: client closed".to_owned()))?;
        cli::run(handle, command).await
    }

    fn check_open(&self) -> Result<()> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(EngineError::Network("docker: connection closed".to_owned()));
        }
        Ok(())
    }

    /// Sends a raw request through the allowlist (only for the allowed `GET`s; anything else
    /// fails before it is sent).
    pub async fn request(&self, method: &str, path_and_query: &str) -> Result<Vec<u8>> {
        let endpoint = check_request(method, path_and_query)?;
        self.check_open()?;
        match self.transport {
            Transport::Api => self.api_json(&endpoint).await,
            Transport::Cli => Err(EngineError::InvalidInput(
                "docker: raw requests need the API transport".to_owned(),
            )),
        }
    }

    pub async fn version(&self) -> Result<EngineVersion> {
        self.check_open()?;
        let v = match self.transport {
            Transport::Api => model::parse::<model::VersionJson>(
                "version",
                &self.api_json(&Endpoint::Version).await?,
            )?,
            Transport::Cli => model::parse::<model::CliVersionJson>(
                "version",
                &self.cli_out(&CliCommand::Version).await?,
            )?
            .server
            .ok_or_else(|| EngineError::Protocol("docker version: no server".to_owned()))?,
        };
        Ok(EngineVersion {
            version: v.version,
            api_version: v.api_version,
        })
    }

    pub async fn info(&self) -> Result<EngineInfo> {
        self.check_open()?;
        let raw = match self.transport {
            Transport::Api => self.api_json(&Endpoint::Info).await?,
            Transport::Cli => self.cli_out(&CliCommand::Info).await?,
        };
        Ok(model::parse::<model::InfoJson>("info", &raw)?.into())
    }

    /// Every container (`all=true`), by name.
    pub async fn list(&self) -> Result<Vec<ContainerSummary>> {
        self.check_open()?;
        let mut out: Vec<ContainerSummary> = match self.transport {
            Transport::Api => model::parse::<Vec<model::SummaryJson>>(
                "containers",
                &self.api_json(&Endpoint::ContainersList).await?,
            )?
            .into_iter()
            .map(Into::into)
            .collect(),
            Transport::Cli => {
                let raw = self.cli_out(&CliCommand::Ps).await?;
                raw.split(|b| *b == b'\n')
                    .filter(|l| !l.iter().all(u8::is_ascii_whitespace))
                    .map(|l| model::parse::<model::CliPsJson>("ps", l).map(Into::into))
                    .collect::<Result<_>>()?
            }
        };
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn checked_id(id: &str) -> Result<String> {
        let id = id.to_ascii_lowercase();
        if allowlist::valid_id(&id) {
            Ok(id)
        } else {
            Err(EngineError::InvalidInput(format!(
                "docker: invalid container id {id:?}"
            )))
        }
    }

    /// The detail of a container (no environment variables).
    pub async fn inspect(&self, id: &str) -> Result<ContainerInspect> {
        self.check_open()?;
        let id = Self::checked_id(id)?;
        let raw = match self.transport {
            Transport::Api => self.api_json(&Endpoint::ContainerInspect(id)).await?,
            Transport::Cli => self.cli_out(&CliCommand::Inspect(id)).await?,
        };
        Ok(model::parse::<model::InspectJson>("inspect", &raw)?.into())
    }

    /// The volumes of the engine, by name.
    pub async fn volumes(&self) -> Result<Vec<VolumeSummary>> {
        self.check_open()?;
        let mut out: Vec<VolumeSummary> = match self.transport {
            Transport::Api => model::parse::<model::VolumesJson>(
                "volumes",
                &self.api_json(&Endpoint::VolumesList).await?,
            )?
            .volumes
            .unwrap_or_default()
            .into_iter()
            .map(Into::into)
            .collect(),
            Transport::Cli => {
                let raw = self.cli_out(&CliCommand::VolumeLs).await?;
                raw.split(|b| *b == b'\n')
                    .filter(|l| !l.iter().all(u8::is_ascii_whitespace))
                    .map(|l| model::parse::<model::VolumeJson>("volume ls", l).map(Into::into))
                    .collect::<Result<_>>()?
            }
        };
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// One volume (its real `Mountpoint`). A volume that does not exist is `NotFound`.
    pub async fn volume(&self, name: &str) -> Result<VolumeSummary> {
        self.check_open()?;
        if !allowlist::valid_volume(name) {
            return Err(EngineError::InvalidInput(format!(
                "docker: invalid volume name {name:?}"
            )));
        }
        let raw = match self.transport {
            Transport::Api => self
                .api_json(&Endpoint::VolumeInspect(name.to_owned()))
                .await
                .map_err(|e| match e {
                    EngineError::Protocol(m) if m.contains("404") => {
                        EngineError::NotFound(format!("docker: volume {name} does not exist"))
                    }
                    other => other,
                })?,
            Transport::Cli => self
                .cli_out(&CliCommand::VolumeInspect(name.to_owned()))
                .await
                .map_err(|e| match e {
                    EngineError::Protocol(m)
                        if m.to_ascii_lowercase().contains("no such volume") =>
                    {
                        EngineError::NotFound(format!("docker: volume {name} does not exist"))
                    }
                    other => other,
                })?,
        };
        Ok(model::parse::<model::VolumeJson>("volume", &raw)?.into())
    }

    /// The containers that mount `volume` (every state), by name.
    pub async fn volume_users(&self, volume: &str) -> Result<Vec<VolumeUser>> {
        let mut out = Vec::new();
        for c in self.list().await? {
            let Ok(detail) = self.inspect(&c.id).await else {
                continue;
            };
            if detail
                .mounts
                .iter()
                .any(|m| m.kind == "volume" && m.volume.as_deref() == Some(volume))
            {
                out.push(VolumeUser {
                    id: c.id,
                    name: c.name,
                    state: c.state,
                });
            }
        }
        Ok(out)
    }

    /// One stats sample (`one-shot`).
    pub async fn stats(&self, id: &str) -> Result<ContainerStats> {
        self.check_open()?;
        let id = Self::checked_id(id)?;
        match self.transport {
            Transport::Api => Ok(model::parse::<model::StatsJson>(
                "stats",
                &self.api_json(&Endpoint::ContainerStats(id)).await?,
            )?
            .into()),
            Transport::Cli => {
                let raw = self.cli_out(&CliCommand::Stats(id)).await?;
                let line = raw
                    .split(|b| *b == b'\n')
                    .find(|l| !l.iter().all(u8::is_ascii_whitespace))
                    .ok_or_else(|| EngineError::Protocol("docker stats: empty".to_owned()))?;
                Ok(model::parse::<model::CliStatsJson>("stats", line)?.into())
            }
        }
    }

    /// Disconnects (idempotent). The calls in flight fail with a network error.
    pub async fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.channels.close();
        if let Link::Ssh(handle) = &self.link {
            let _ = handle
                .disconnect(russh::Disconnect::ByApplication, "", "en")
                .await;
        }
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

pub(crate) fn forwarding_refused() -> EngineError {
    EngineError::PermissionDenied(format!(
        "{FORWARDING} (AllowStreamLocalForwarding) and the docker CLI is not available"
    ))
}

pub(crate) fn socket_denied(socket: &str) -> EngineError {
    EngineError::PermissionDenied(format!("{SOCKET_DENIED} {socket}"))
}

pub(crate) fn no_daemon(socket: &str) -> EngineError {
    EngineError::NotFound(format!("{NO_DAEMON} {socket}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_texts() {
        assert_eq!(health_of_status("Up 2 hours (healthy)"), "healthy");
        assert_eq!(
            health_of_status("Up 1 second (health: starting)"),
            "starting"
        );
        assert_eq!(health_of_status("Up 3 days (unhealthy)"), "unhealthy");
        assert_eq!(health_of_status("Exited (0) 1 hour ago"), "none");
        assert_eq!(exit_code_of_status("Exited (137) 2 minutes ago"), Some(137));
        assert_eq!(exit_code_of_status("Up 1 hour"), None);
    }

    #[test]
    fn failures_are_classified() {
        assert_eq!(
            failure_of(&forwarding_refused()),
            DockerFailure::ForwardingForbidden
        );
        assert_eq!(
            failure_of(&socket_denied("/var/run/docker.sock")),
            DockerFailure::SocketPermission
        );
        assert_eq!(
            failure_of(&no_daemon("/var/run/docker.sock")),
            DockerFailure::DockerStopped
        );
        assert_eq!(
            failure_of(&EngineError::Timeout("x".into())),
            DockerFailure::Network
        );
        assert_eq!(
            failure_of(&EngineError::Auth("x".into())),
            DockerFailure::Auth
        );
    }

    #[tokio::test]
    async fn a_request_off_the_allowlist_is_refused_before_connecting() {
        // A local client pointing nowhere: the allowlist answers first.
        let client = DockerClient {
            link: Link::Local,
            socket: "/nonexistent/docker.sock".into(),
            transport: Transport::Api,
            fingerprint: None,
            channels: Arc::new(Semaphore::new(MAX_CHANNELS)),
            closed: AtomicBool::new(false),
        };
        let err = client
            .request("POST", "/containers/4f1c2e0a9b8d/stop")
            .await
            .unwrap_err();
        assert!(matches!(err, EngineError::InvalidInput(m) if m.contains("allowlist")));
        // An allowed one goes to the (missing) socket.
        let err = client.request("GET", "/version").await.unwrap_err();
        assert_eq!(failure_of(&err), DockerFailure::DockerStopped);
        let err = client.inspect("../../etc").await.unwrap_err();
        assert!(matches!(err, EngineError::InvalidInput(_)));
    }
}
