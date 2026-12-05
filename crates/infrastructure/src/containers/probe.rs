//! `ContainerProbe` and `AccessTester` of the Docker access over `arka_engines::docker`
//! (ADR-010): the API over the forwarded socket, the CLI over `exec` as fallback, always
//! read-only. Over SSH an unknown host key is refused (only the access test reports it).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use arka_application::containers::ports::{
    ContainerDetail, ContainerProbe, ContainerSession, CpuReading, EngineInfo, HealthcheckInfo,
    MountInfo, ProbeTransport, RawContainerStats,
};
use arka_application::ports::{
    AccessTestReport, AccessTester, ConnectorError, ConnectorErrorKind, ResolvedAccess,
};
use arka_domain::containers::{
    ComposeProject, ComposeService, ContainerHealth, ContainerId, ContainerName,
    ContainerObservation, ContainerState, ImageRef, PortProtocol, PublishedPort, UnreachableKind,
    UnreachableReason,
};
use arka_domain::inventory::{Access, AccessKind, DockerTransport, HostKeyFingerprint, SshAuth};
use arka_engines::EngineError;
use arka_engines::docker::{
    self, ContainerInspect, ContainerSummary, CpuStats, DockerClient, DockerFailure, DockerTarget,
    PortMapping, Transport,
};
use arka_engines::sftp::SftpAuth;
use arka_engines::ssh_tunnel::SshTunnelInfo;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::StreamExt;

use crate::connectors::map_engine_error;

const COMPOSE_PROJECT: &str = "com.docker.compose.project";
const COMPOSE_SERVICE: &str = "com.docker.compose.service";
/// An inspect of the same "shape" (state, health, exit code) is reused this long.
const INSPECT_TTL: Duration = Duration::from_secs(30);

/// Prefixes of the messages that say *why* Docker does not answer.
const TAG_FORWARDING: &str = "forwarding_forbidden";
const TAG_STOPPED: &str = "docker_stopped";
const TAG_SOCKET: &str = "socket_permission";

pub(crate) fn engine_error(e: EngineError) -> ConnectorError {
    let failure = docker::failure_of(&e);
    let mut error = map_engine_error(e);
    let tag = match failure {
        DockerFailure::ForwardingForbidden => Some(TAG_FORWARDING),
        DockerFailure::DockerStopped => Some(TAG_STOPPED),
        DockerFailure::SocketPermission => Some(TAG_SOCKET),
        _ => None,
    };
    if let Some(tag) = tag {
        error.message = format!("{tag}: {}", error.message);
    }
    error
}

/// Why Docker does not answer, from an error of this adapter (for `DockerUnreachable`).
#[must_use]
pub fn unreachable_reason(error: &ConnectorError) -> UnreachableReason {
    use ConnectorErrorKind as K;
    let tagged = |tag: &str| error.message.starts_with(tag);
    let kind = if tagged(TAG_FORWARDING) {
        UnreachableKind::ForwardingForbidden
    } else if tagged(TAG_STOPPED) {
        UnreachableKind::DockerStopped
    } else if tagged(TAG_SOCKET) {
        UnreachableKind::SocketPermission
    } else {
        match error.kind {
            K::Auth => UnreachableKind::Credentials,
            K::HostKeyMismatch | K::HostKeyUnknown => UnreachableKind::HostKey,
            K::PermissionDenied => UnreachableKind::SocketPermission,
            K::Network | K::Timeout => UnreachableKind::Network,
            _ => UnreachableKind::Api,
        }
    };
    UnreachableReason::new(kind, &error.message)
}

fn invalid(message: impl Into<String>) -> ConnectorError {
    ConnectorError::new(ConnectorErrorKind::InvalidInput, message)
}

/// `~/x` → `<home>/x`.
fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// Whether to accept a host key never confirmed (only the access test, for TOFU).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostKeys {
    RequireTrusted,
    TrustOnFirstUse,
}

pub(crate) fn target(
    conn: &ResolvedAccess,
    keys: HostKeys,
) -> Result<DockerTarget, ConnectorError> {
    let Access::Docker { transport, .. } = &conn.access else {
        return Err(invalid(format!("not a Docker access: {}", conn.kind())));
    };
    match transport {
        DockerTransport::Local { socket } => Ok(DockerTarget::Local {
            socket: socket.to_string(),
        }),
        DockerTransport::SftpCredentials { .. } => Err(invalid(
            "the SFTP credentials must be resolved (Server::effective_access)",
        )),
        DockerTransport::Ssh {
            port,
            user,
            auth,
            host_key,
            socket,
        } => {
            if host_key.is_none() && keys == HostKeys::RequireTrusted {
                return Err(ConnectorError::new(
                    ConnectorErrorKind::HostKeyUnknown,
                    format!("the SSH host key of {} was never confirmed", conn.host),
                ));
            }
            let secret = |reference| {
                conn.secret(reference)
                    .cloned()
                    .ok_or_else(|| invalid(format!("secret {reference} was not resolved")))
            };
            let auth = match auth {
                SshAuth::Password(reference) => SftpAuth::Password(secret(reference)?),
                SshAuth::PrivateKey { path, passphrase } => SftpAuth::PrivateKey {
                    path: expand_home(path.as_str()),
                    passphrase: passphrase.as_ref().map(secret).transpose()?,
                },
            };
            Ok(DockerTarget::Ssh {
                ssh: SshTunnelInfo {
                    host: conn.host.to_string(),
                    port: port.get(),
                    user: user.as_str().to_owned(),
                    auth,
                    expected_host_key: host_key.as_ref().map(|k| k.as_str().to_owned()),
                },
                socket: socket.to_string(),
            })
        }
    }
}

fn ports(mappings: &[PortMapping]) -> Vec<PublishedPort> {
    mappings
        .iter()
        .filter_map(|p| {
            Some(PublishedPort {
                private: p.private,
                public: p.public,
                protocol: PortProtocol::parse(&p.protocol).ok()?,
            })
        })
        .collect()
}

fn time(raw: Option<&str>) -> Option<DateTime<Utc>> {
    raw.and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&Utc))
}

fn protocol(message: impl Into<String>) -> ConnectorError {
    ConnectorError::new(ConnectorErrorKind::Protocol, message)
}

/// One container of the list (plus its inspect) as a domain observation.
fn observation(
    s: &ContainerSummary,
    inspect: Option<&ContainerInspect>,
) -> Result<ContainerObservation, ConnectorError> {
    let id = ContainerId::new(&s.id).map_err(|e| protocol(e.to_string()))?;
    let (exit_code, oom) = inspect.map_or((s.exit_code(), false), |i| {
        (Some(i.exit_code), i.oom_killed)
    });
    let health = inspect
        .and_then(|i| i.health.as_ref().map(|h| h.status.as_str()))
        .unwrap_or_else(|| s.health());
    Ok(ContainerObservation {
        id,
        name: ContainerName::new(&s.name).map_err(|e| protocol(e.to_string()))?,
        image: ImageRef::new(if s.image.is_empty() {
            "<none>"
        } else {
            &s.image
        })
        .map_err(|e| protocol(e.to_string()))?,
        project: s
            .label(COMPOSE_PROJECT)
            .and_then(|p| ComposeProject::new(p).ok()),
        service: s
            .label(COMPOSE_SERVICE)
            .and_then(|p| ComposeService::new(p).ok()),
        state: ContainerState::parse(&s.state, exit_code, oom)
            .map_err(|e| protocol(e.to_string()))?,
        health: ContainerHealth::parse(health).unwrap_or_default(),
        started_at: inspect.and_then(|i| time(i.started_at.as_deref())),
        restart_count: inspect.map(|i| i.restart_count),
        ports: ports(&s.ports),
    })
}

fn detail(i: ContainerInspect) -> ContainerDetail {
    ContainerDetail {
        ports: ports(&i.ports).iter().map(ToString::to_string).collect(),
        mounts: i
            .mounts
            .into_iter()
            .map(|m| MountInfo {
                kind: m.kind,
                source: m.source,
                destination: m.destination,
                read_only: m.read_only,
            })
            .collect(),
        networks: i.networks,
        labels: i.labels.into_iter().collect(),
        healthcheck: i.health.map(|h| HealthcheckInfo {
            status: ContainerHealth::parse(&h.status).unwrap_or_default(),
            failing_streak: h.failing_streak,
            last_output: h.last.as_ref().and_then(|l| l.output.clone()),
            last_exit_code: h.last.as_ref().and_then(|l| l.exit_code),
            last_check_at: h.last.as_ref().and_then(|l| time(l.end.as_deref())),
        }),
        restart_count: i.restart_count,
        command: i.command,
        created_at: time(i.created.as_deref()),
    }
}

struct Cached {
    shape: String,
    at: Instant,
    inspect: ContainerInspect,
}

/// An open connection to one engine.
pub struct DockerSession {
    client: DockerClient,
    cache: Mutex<HashMap<String, Cached>>,
}

impl DockerSession {
    fn shape(s: &ContainerSummary) -> String {
        format!("{}|{}|{:?}", s.state, s.health(), s.exit_code())
    }

    fn cached(&self, s: &ContainerSummary) -> Option<ContainerInspect> {
        let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache
            .get(&s.id)
            .filter(|c| c.shape == Self::shape(s) && c.at.elapsed() < INSPECT_TTL)
            .map(|c| c.inspect.clone())
    }
}

#[async_trait]
impl ContainerSession for DockerSession {
    fn host_key(&self) -> Option<HostKeyFingerprint> {
        self.client
            .host_key_fingerprint()
            .and_then(|k| HostKeyFingerprint::new(k).ok())
    }

    async fn engine(&self) -> Result<EngineInfo, ConnectorError> {
        let version = self.client.version().await.map_err(engine_error)?;
        let info = self.client.info().await.map_err(engine_error)?;
        Ok(EngineInfo {
            version: version.version,
            api_version: version.api_version,
            cpus: info.cpus,
            memory_bytes: info.memory_bytes,
            containers: info.containers,
            transport: match self.client.transport() {
                Transport::Api => ProbeTransport::Api,
                Transport::Cli => ProbeTransport::Cli,
            },
        })
    }

    async fn list(&self) -> Result<Vec<ContainerObservation>, ConnectorError> {
        let summaries = self.client.list().await.map_err(engine_error)?;
        // Inspect only what changed shape or is stale (≤ 8 at once): restarts, OOM and
        // `StartedAt` live there.
        let stale: Vec<String> = summaries
            .iter()
            .filter(|s| self.cached(s).is_none())
            .map(|s| s.id.clone())
            .collect();
        let client = &self.client;
        let fresh: Vec<(String, Result<ContainerInspect, EngineError>)> =
            futures::stream::iter(stale)
                .map(|id| async move {
                    let inspect = client.inspect(&id).await;
                    (id, inspect)
                })
                .buffer_unordered(docker::MAX_CHANNELS)
                .collect()
                .await;
        {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            cache.retain(|id, _| summaries.iter().any(|s| s.id == *id));
            for (id, result) in fresh {
                match result {
                    Ok(inspect) => {
                        if let Some(s) = summaries.iter().find(|s| s.id == id) {
                            cache.insert(
                                id,
                                Cached {
                                    shape: Self::shape(s),
                                    at: Instant::now(),
                                    inspect,
                                },
                            );
                        }
                    }
                    // Removed between the list and the inspect: it will vanish next time.
                    Err(EngineError::NotFound(_)) => {}
                    Err(e) => return Err(engine_error(e)),
                }
            }
        }
        let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        summaries
            .iter()
            .map(|s| observation(s, cache.get(&s.id).map(|c| &c.inspect)))
            .collect()
    }

    async fn stats(&self, id: &ContainerId) -> Result<RawContainerStats, ConnectorError> {
        let s = self.client.stats(id.as_str()).await.map_err(engine_error)?;
        Ok(RawContainerStats {
            read_at: time(s.read_at.as_deref()).unwrap_or_else(Utc::now),
            cpu: match s.cpu {
                CpuStats::Counters {
                    total,
                    system,
                    online_cpus,
                } => CpuReading::Counters {
                    total,
                    system,
                    online_cpus,
                },
                CpuStats::Percent(p) => CpuReading::Percent(p),
            },
            memory_used: s.memory_used,
            memory_limit: s.memory_limit,
            net_rx: s.net_rx,
            net_tx: s.net_tx,
            block_read: s.block_read,
            block_write: s.block_write,
        })
    }

    async fn inspect(&self, id: &ContainerId) -> Result<ContainerDetail, ConnectorError> {
        let i = self
            .client
            .inspect(id.as_str())
            .await
            .map_err(engine_error)?;
        Ok(detail(i))
    }

    async fn close(&self) {
        self.client.close().await;
    }
}

/// Opens sessions to Docker engines.
#[derive(Debug, Clone, Copy, Default)]
pub struct DockerProbe;

impl DockerProbe {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    async fn connect(
        conn: &ResolvedAccess,
        keys: HostKeys,
    ) -> Result<DockerClient, ConnectorError> {
        let target = target(conn, keys)?;
        DockerClient::connect(&target).await.map_err(engine_error)
    }
}

#[async_trait]
impl ContainerProbe for DockerProbe {
    async fn open(
        &self,
        conn: &ResolvedAccess,
    ) -> Result<Arc<dyn ContainerSession>, ConnectorError> {
        let client = Self::connect(conn, HostKeys::RequireTrusted).await?;
        Ok(Arc::new(DockerSession {
            client,
            cache: Mutex::default(),
        }))
    }
}

/// `TestAccess` of a Docker access: engine version and number of containers (RF-28), and
/// the SSH host key for TOFU.
#[async_trait]
impl AccessTester for DockerProbe {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Docker
    }

    async fn test(&self, conn: &ResolvedAccess) -> Result<AccessTestReport, ConnectorError> {
        let started = Instant::now();
        let client = tokio::time::timeout(
            conn.connect_timeout.max(Duration::from_secs(5)),
            Self::connect(conn, HostKeys::TrustOnFirstUse),
        )
        .await
        .map_err(|_| {
            ConnectorError::new(ConnectorErrorKind::Timeout, "docker: connection timed out")
        })??;
        let latency = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
        let result = async {
            let version = client.version().await.map_err(engine_error)?;
            let info = client.info().await.map_err(engine_error)?;
            Ok::<_, ConnectorError>(format!(
                "Docker {} · {} {}",
                version.version,
                info.containers,
                if info.containers == 1 {
                    "contenedor"
                } else {
                    "contenedores"
                }
            ))
        }
        .await;
        let host_key = client
            .host_key_fingerprint()
            .and_then(|k| HostKeyFingerprint::new(k).ok());
        client.close().await;
        Ok(AccessTestReport {
            latency_ms: latency,
            server_version: Some(result?),
            host_key,
            authenticated: true,
            jump: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use arka_domain::inventory::{Host, MonitoringMode, Port, SecretRef, SocketPath, Username};
    use arka_domain::shared::ServerId;
    use secrecy::SecretString;

    use super::*;

    fn resolved(host_key: Option<&str>) -> ResolvedAccess {
        ResolvedAccess::new(
            ServerId::new(),
            Host::parse("127.0.0.1").unwrap(),
            Access::Docker {
                transport: DockerTransport::Ssh {
                    port: Port::new(2222).unwrap(),
                    user: Username::new("deploy").unwrap(),
                    auth: SshAuth::Password(SecretRef::new("arka/x/docker/password").unwrap()),
                    host_key: host_key.map(|k| HostKeyFingerprint::new(k).unwrap()),
                    socket: SocketPath::standard(),
                },
                monitoring: MonitoringMode::OnDemand,
            },
            Duration::from_secs(5),
            vec![(
                SecretRef::new("arka/x/docker/password").unwrap(),
                SecretString::from("pw"),
            )],
        )
    }

    #[test]
    fn the_monitor_never_connects_to_an_unconfirmed_host() {
        let err = target(&resolved(None), HostKeys::RequireTrusted).unwrap_err();
        assert_eq!(err.kind, ConnectorErrorKind::HostKeyUnknown);
        assert_eq!(unreachable_reason(&err).kind(), UnreachableKind::HostKey);
        assert!(target(&resolved(None), HostKeys::TrustOnFirstUse).is_ok());
    }

    #[test]
    fn reasons_follow_the_engine_errors() {
        let tagged = engine_error(EngineError::PermissionDenied(
            "docker: socket forwarding is not allowed (x)".into(),
        ));
        assert_eq!(
            unreachable_reason(&tagged).kind(),
            UnreachableKind::ForwardingForbidden
        );
        let stopped = engine_error(EngineError::NotFound(
            "docker: the engine does not answer on /var/run/docker.sock".into(),
        ));
        assert_eq!(
            unreachable_reason(&stopped).kind(),
            UnreachableKind::DockerStopped
        );
        let auth = engine_error(EngineError::Auth("rejected".into()));
        assert_eq!(
            unreachable_reason(&auth).kind(),
            UnreachableKind::Credentials
        );
    }

    #[test]
    fn observations_join_the_list_and_the_inspect() {
        let summary = ContainerSummary {
            id: "a".repeat(64),
            name: "shop-db".into(),
            image: "mysql:8.4".into(),
            state: "exited".into(),
            status: "Exited (137) 1 minute ago".into(),
            labels: BTreeMap::from([
                (COMPOSE_PROJECT.to_owned(), "shop".to_owned()),
                (COMPOSE_SERVICE.to_owned(), "db".to_owned()),
            ]),
            ports: vec![PortMapping {
                private: 3306,
                public: Some(3306),
                protocol: "tcp".into(),
            }],
        };
        let o = observation(&summary, None).unwrap();
        assert_eq!(
            o.state,
            ContainerState::Exited {
                code: 137,
                oom_killed: false
            }
        );
        assert_eq!(o.project.unwrap().as_str(), "shop");
        assert_eq!(o.ports[0].to_string(), "3306→3306/tcp");
    }
}
