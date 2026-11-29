//! JSON of the Docker engine (API and `docker … --format json`) and its conversion to the
//! types of this module. The structs list only the fields Arka uses: everything else (the
//! `Env` of a container among them) is skipped by the parser and never kept.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::{
    ContainerInspect, ContainerStats, ContainerSummary, CpuStats, EngineInfo, HealthLog,
    HealthReport, MountInfo, PortMapping,
};
use crate::common::{EngineError, Result};

pub(crate) fn parse<'a, T: Deserialize<'a>>(what: &str, raw: &'a [u8]) -> Result<T> {
    serde_json::from_slice(raw).map_err(|e| EngineError::Protocol(format!("docker {what}: {e}")))
}

// --- /volumes (RF-58) ------------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct VolumeJson {
    #[serde(rename = "Name", default)]
    pub name: String,
    #[serde(rename = "Driver", default)]
    pub driver: String,
    #[serde(rename = "Mountpoint", default)]
    pub mountpoint: String,
}

#[derive(Deserialize)]
pub(crate) struct VolumesJson {
    #[serde(rename = "Volumes", default)]
    pub volumes: Option<Vec<VolumeJson>>,
}

impl From<VolumeJson> for super::VolumeSummary {
    fn from(v: VolumeJson) -> Self {
        Self {
            name: v.name,
            driver: v.driver,
            mountpoint: v.mountpoint,
        }
    }
}

// --- /version and /info -----------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct VersionJson {
    #[serde(rename = "Version", default)]
    pub version: String,
    #[serde(rename = "ApiVersion", default)]
    pub api_version: String,
}

/// `docker version --format '{{json .}}'` wraps the engine in `Server`.
#[derive(Deserialize)]
pub(crate) struct CliVersionJson {
    #[serde(rename = "Server")]
    pub server: Option<VersionJson>,
}

#[derive(Deserialize)]
pub(crate) struct InfoJson {
    #[serde(rename = "NCPU", default)]
    ncpu: u32,
    #[serde(rename = "MemTotal", default)]
    mem_total: u64,
    #[serde(rename = "Containers", default)]
    containers: u32,
}

impl From<InfoJson> for EngineInfo {
    fn from(i: InfoJson) -> Self {
        Self {
            cpus: i.ncpu,
            memory_bytes: i.mem_total,
            containers: i.containers,
        }
    }
}

// --- /containers/json -------------------------------------------------------------------

#[derive(Deserialize)]
struct PortJson {
    #[serde(rename = "PrivatePort", default)]
    private: u16,
    #[serde(rename = "PublicPort")]
    public: Option<u16>,
    #[serde(rename = "Type", default)]
    kind: String,
}

#[derive(Deserialize)]
pub(crate) struct SummaryJson {
    #[serde(rename = "Id")]
    id: String,
    #[serde(rename = "Names", default)]
    names: Vec<String>,
    #[serde(rename = "Image", default)]
    image: String,
    #[serde(rename = "State", default)]
    state: String,
    #[serde(rename = "Status", default)]
    status: String,
    #[serde(rename = "Labels", default)]
    labels: Option<BTreeMap<String, String>>,
    #[serde(rename = "Ports", default)]
    ports: Vec<PortJson>,
}

fn dedup_ports(mut ports: Vec<PortMapping>) -> Vec<PortMapping> {
    ports.sort();
    ports.dedup();
    ports
}

impl From<SummaryJson> for ContainerSummary {
    fn from(s: SummaryJson) -> Self {
        let name = s
            .names
            .first()
            .map(|n| n.trim_start_matches('/').to_owned())
            .unwrap_or_default();
        Self {
            id: s.id.to_ascii_lowercase(),
            name,
            image: s.image,
            state: s.state.to_ascii_lowercase(),
            status: s.status,
            labels: s.labels.unwrap_or_default(),
            // IPv4 and IPv6 bindings of the same port appear twice.
            ports: dedup_ports(
                s.ports
                    .into_iter()
                    .map(|p| PortMapping {
                        private: p.private,
                        public: p.public,
                        protocol: if p.kind.is_empty() {
                            "tcp".into()
                        } else {
                            p.kind
                        },
                    })
                    .collect(),
            ),
        }
    }
}

/// One line of `docker ps --no-trunc --format '{{json .}}'`.
#[derive(Deserialize)]
pub(crate) struct CliPsJson {
    #[serde(rename = "ID")]
    id: String,
    #[serde(rename = "Names", default)]
    names: String,
    #[serde(rename = "Image", default)]
    image: String,
    #[serde(rename = "State", default)]
    state: String,
    #[serde(rename = "Status", default)]
    status: String,
    #[serde(rename = "Labels", default)]
    labels: String,
    #[serde(rename = "Ports", default)]
    ports: String,
}

/// `a=b,c=d` (the CLI joins the labels).
fn cli_labels(raw: &str) -> BTreeMap<String, String> {
    raw.split(',')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .filter(|(k, _)| !k.is_empty())
        .collect()
}

/// `0.0.0.0:8080->80/tcp, :::8080->80/tcp, 443/tcp`.
pub(crate) fn cli_ports(raw: &str) -> Vec<PortMapping> {
    let ports = raw
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .filter_map(|p| {
            let (host, container) = match p.split_once("->") {
                Some((h, c)) => (Some(h), c),
                None => (None, p),
            };
            let (private, protocol) = container.split_once('/').unwrap_or((container, "tcp"));
            // Ranges (`8000-8010/tcp`): their first port.
            let private = private.split('-').next()?.parse().ok()?;
            let public = host
                .and_then(|h| h.rsplit(':').next())
                .and_then(|p| p.split('-').next())
                .and_then(|p| p.parse().ok());
            Some(PortMapping {
                private,
                public,
                protocol: protocol.to_owned(),
            })
        })
        .collect();
    dedup_ports(ports)
}

impl From<CliPsJson> for ContainerSummary {
    fn from(s: CliPsJson) -> Self {
        // Old CLIs do not print `State`: the status says it.
        let state = if s.state.is_empty() {
            state_from_status(&s.status).to_owned()
        } else {
            s.state.to_ascii_lowercase()
        };
        Self {
            id: s.id.to_ascii_lowercase(),
            name: s.names.split(',').next().unwrap_or_default().to_owned(),
            image: s.image,
            state,
            status: s.status,
            labels: cli_labels(&s.labels),
            ports: cli_ports(&s.ports),
        }
    }
}

fn state_from_status(status: &str) -> &'static str {
    let s = status.trim_start();
    if s.starts_with("Up") && s.contains("(Paused)") {
        "paused"
    } else if s.starts_with("Up") {
        "running"
    } else if s.starts_with("Restarting") {
        "restarting"
    } else if s.starts_with("Exited") {
        "exited"
    } else if s.starts_with("Created") {
        "created"
    } else if s.starts_with("Removal") {
        "removing"
    } else {
        "dead"
    }
}

// --- /containers/{id}/json --------------------------------------------------------------

#[derive(Deserialize)]
struct HealthLogJson {
    #[serde(rename = "End")]
    end: Option<String>,
    #[serde(rename = "ExitCode")]
    exit_code: Option<i64>,
    #[serde(rename = "Output")]
    output: Option<String>,
}

#[derive(Deserialize)]
struct HealthJson {
    #[serde(rename = "Status", default)]
    status: String,
    #[serde(rename = "FailingStreak", default)]
    failing_streak: u32,
    #[serde(rename = "Log", default)]
    log: Option<Vec<HealthLogJson>>,
}

#[derive(Deserialize)]
struct StateJson {
    #[serde(rename = "Status", default)]
    status: String,
    #[serde(rename = "OOMKilled", default)]
    oom_killed: bool,
    #[serde(rename = "ExitCode", default)]
    exit_code: i64,
    #[serde(rename = "StartedAt")]
    started_at: Option<String>,
    #[serde(rename = "Health")]
    health: Option<HealthJson>,
}

#[derive(Deserialize)]
struct MountJson {
    #[serde(rename = "Type", default)]
    kind: String,
    #[serde(rename = "Name")]
    name: Option<String>,
    #[serde(rename = "Source", default)]
    source: String,
    #[serde(rename = "Destination", default)]
    destination: String,
    #[serde(rename = "RW", default)]
    rw: bool,
}

#[derive(Deserialize)]
struct BindingJson {
    #[serde(rename = "HostPort", default)]
    host_port: String,
}

#[derive(Deserialize)]
struct NetworkSettingsJson {
    #[serde(rename = "Networks", default)]
    networks: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(rename = "Ports", default)]
    ports: Option<BTreeMap<String, Option<Vec<BindingJson>>>>,
}

/// Only image, labels and command: **no `Env`** (the parser skips it).
#[derive(Deserialize)]
struct ConfigJson {
    #[serde(rename = "Image", default)]
    image: String,
    #[serde(rename = "Labels", default)]
    labels: Option<BTreeMap<String, String>>,
    #[serde(rename = "Cmd", default)]
    cmd: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub(crate) struct InspectJson {
    #[serde(rename = "Id")]
    id: String,
    #[serde(rename = "Name", default)]
    name: String,
    #[serde(rename = "Created")]
    created: Option<String>,
    #[serde(rename = "RestartCount", default)]
    restart_count: u32,
    #[serde(rename = "State")]
    state: StateJson,
    #[serde(rename = "Mounts", default)]
    mounts: Option<Vec<MountJson>>,
    #[serde(rename = "NetworkSettings")]
    network: Option<NetworkSettingsJson>,
    #[serde(rename = "Config")]
    config: Option<ConfigJson>,
}

/// The zero time of Go (`0001-01-01T00:00:00Z`) means "never".
fn real_time(raw: Option<String>) -> Option<String> {
    raw.filter(|t| !t.is_empty() && !t.starts_with("0001-01-01"))
}

impl From<InspectJson> for ContainerInspect {
    fn from(i: InspectJson) -> Self {
        let config = i.config;
        let network = i.network;
        let ports = network
            .as_ref()
            .and_then(|n| n.ports.as_ref())
            .map(|ports| {
                let mut out = Vec::new();
                for (key, bindings) in ports {
                    let (private, protocol) = key.split_once('/').unwrap_or((key, "tcp"));
                    let Ok(private) = private.parse() else {
                        continue;
                    };
                    let publics: Vec<Option<u16>> = match bindings {
                        Some(b) if !b.is_empty() => {
                            b.iter().map(|b| b.host_port.parse().ok()).collect()
                        }
                        _ => vec![None],
                    };
                    for public in publics {
                        out.push(PortMapping {
                            private,
                            public,
                            protocol: protocol.to_owned(),
                        });
                    }
                }
                dedup_ports(out)
            })
            .unwrap_or_default();
        let health = i.state.health.map(|h| {
            let last = h.log.and_then(|l| l.into_iter().last());
            HealthReport {
                status: h.status,
                failing_streak: h.failing_streak,
                last: last.map(|l| HealthLog {
                    end: real_time(l.end),
                    exit_code: l.exit_code,
                    output: l.output.map(|o| o.chars().take(2000).collect()),
                }),
            }
        });
        Self {
            id: i.id.to_ascii_lowercase(),
            name: i.name.trim_start_matches('/').to_owned(),
            image: config.as_ref().map(|c| c.image.clone()).unwrap_or_default(),
            status: i.state.status.to_ascii_lowercase(),
            exit_code: i32::try_from(i.state.exit_code).unwrap_or(i32::MAX),
            oom_killed: i.state.oom_killed,
            started_at: real_time(i.state.started_at),
            restart_count: i.restart_count,
            health,
            mounts: i
                .mounts
                .unwrap_or_default()
                .into_iter()
                .map(|m| MountInfo {
                    kind: m.kind,
                    volume: m.name.clone().filter(|n| !n.is_empty()),
                    source: if m.source.is_empty() {
                        m.name.unwrap_or_default()
                    } else {
                        m.source
                    },
                    destination: m.destination,
                    read_only: !m.rw,
                })
                .collect(),
            networks: network
                .and_then(|n| n.networks)
                .map(|n| n.into_keys().collect())
                .unwrap_or_default(),
            ports,
            labels: config
                .as_ref()
                .and_then(|c| c.labels.clone())
                .unwrap_or_default(),
            command: config
                .and_then(|c| c.cmd)
                .filter(|c| !c.is_empty())
                .map(|c| c.join(" ")),
            created: real_time(i.created),
        }
    }
}

// --- /containers/{id}/stats -------------------------------------------------------------

#[derive(Deserialize, Default)]
struct CpuUsageJson {
    #[serde(default)]
    total_usage: u64,
}

#[derive(Deserialize, Default)]
struct CpuStatsJson {
    #[serde(default)]
    cpu_usage: CpuUsageJson,
    #[serde(default)]
    system_cpu_usage: Option<u64>,
    #[serde(default)]
    online_cpus: Option<u32>,
}

#[derive(Deserialize, Default)]
struct MemoryStatsJson {
    #[serde(default)]
    usage: Option<u64>,
    #[serde(default)]
    limit: Option<u64>,
    #[serde(default)]
    stats: Option<BTreeMap<String, u64>>,
}

#[derive(Deserialize)]
struct NetJson {
    #[serde(default)]
    rx_bytes: u64,
    #[serde(default)]
    tx_bytes: u64,
}

#[derive(Deserialize)]
struct BlkJson {
    #[serde(default)]
    op: String,
    #[serde(default)]
    value: u64,
}

#[derive(Deserialize, Default)]
struct BlkioJson {
    #[serde(default)]
    io_service_bytes_recursive: Option<Vec<BlkJson>>,
}

#[derive(Deserialize)]
pub(crate) struct StatsJson {
    #[serde(default)]
    read: Option<String>,
    #[serde(default)]
    cpu_stats: CpuStatsJson,
    #[serde(default)]
    memory_stats: MemoryStatsJson,
    #[serde(default)]
    networks: Option<BTreeMap<String, NetJson>>,
    #[serde(default)]
    blkio_stats: BlkioJson,
}

impl From<StatsJson> for ContainerStats {
    fn from(s: StatsJson) -> Self {
        // `usage − inactive_file` (cgroup v2) or `total_inactive_file` (v1), like `docker
        // stats`.
        let inactive = s.memory_stats.stats.as_ref().and_then(|m| {
            m.get("inactive_file")
                .or_else(|| m.get("total_inactive_file"))
                .copied()
        });
        let usage = s.memory_stats.usage.unwrap_or(0);
        let (net_rx, net_tx) = s
            .networks
            .map(|n| {
                n.values()
                    .fold((0, 0), |(r, t), v| (r + v.rx_bytes, t + v.tx_bytes))
            })
            .unwrap_or((0, 0));
        let (block_read, block_write) = s
            .blkio_stats
            .io_service_bytes_recursive
            .unwrap_or_default()
            .iter()
            .fold((0, 0), |(r, w), b| {
                match b.op.to_ascii_lowercase().as_str() {
                    "read" => (r + b.value, w),
                    "write" => (r, w + b.value),
                    _ => (r, w),
                }
            });
        Self {
            read_at: real_time(s.read),
            cpu: CpuStats::Counters {
                total: s.cpu_stats.cpu_usage.total_usage,
                system: s.cpu_stats.system_cpu_usage.unwrap_or(0),
                online_cpus: s.cpu_stats.online_cpus.unwrap_or(1).max(1),
            },
            memory_used: usage.saturating_sub(inactive.unwrap_or(0)),
            // A container without a limit reports the memory of the host.
            memory_limit: s.memory_stats.limit.filter(|l| *l > 0),
            net_rx,
            net_tx,
            block_read,
            block_write,
        }
    }
}

/// One line of `docker stats --no-stream --format '{{json .}}'`.
#[derive(Deserialize)]
pub(crate) struct CliStatsJson {
    #[serde(rename = "CPUPerc", default)]
    cpu: String,
    #[serde(rename = "MemUsage", default)]
    mem: String,
    #[serde(rename = "NetIO", default)]
    net: String,
    #[serde(rename = "BlockIO", default)]
    block: String,
}

/// `1.9GiB`, `512kB`, `0B` (binary for memory, decimal for I/O, as the CLI prints them).
pub(crate) fn human_bytes(raw: &str) -> u64 {
    let raw = raw.trim();
    let split = raw
        .find(|c: char| c.is_ascii_alphabetic())
        .unwrap_or(raw.len());
    let (num, unit) = raw.split_at(split);
    let Ok(value) = num.trim().parse::<f64>() else {
        return 0;
    };
    let factor: f64 = match unit.trim() {
        "B" | "" => 1.0,
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" => 1024.0_f64.powi(4),
        _ => return 0,
    };
    let bytes = (value * factor).round();
    if bytes.is_finite() && bytes >= 0.0 {
        // Saturating: the cast of a finite non-negative f64 is well defined.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = bytes as u64;
        n
    } else {
        0
    }
}

fn pair(raw: &str) -> (u64, u64) {
    let (a, b) = raw.split_once('/').unwrap_or((raw, "0B"));
    (human_bytes(a), human_bytes(b))
}

impl From<CliStatsJson> for ContainerStats {
    fn from(s: CliStatsJson) -> Self {
        let cpu = s.cpu.trim().trim_end_matches('%').parse().unwrap_or(0.0);
        let (memory_used, limit) = pair(&s.mem);
        let (net_rx, net_tx) = pair(&s.net);
        let (block_read, block_write) = pair(&s.block);
        Self {
            read_at: None,
            cpu: CpuStats::Percent(cpu),
            memory_used,
            memory_limit: (limit > 0).then_some(limit),
            net_rx,
            net_tx,
            block_read,
            block_write,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspect_never_keeps_the_environment() {
        let raw = br#"{"Id":"ABC","Name":"/shop-db","Created":"2026-11-27T10:00:00Z","RestartCount":2,
            "State":{"Status":"running","OOMKilled":false,"ExitCode":0,"StartedAt":"2026-11-27T10:00:01Z",
              "Health":{"Status":"healthy","FailingStreak":0,"Log":[{"End":"2026-11-27T10:01:00Z","ExitCode":0,"Output":"ok"}]}},
            "Mounts":[{"Type":"volume","Name":"db","Source":"","Destination":"/var/lib/mysql","RW":true}],
            "Config":{"Image":"mysql:8.4","Env":["MYSQL_ROOT_PASSWORD=hunter2"],"Labels":{"a":"b"},"Cmd":["mysqld"]},
            "NetworkSettings":{"Networks":{"shop_default":{}},"Ports":{"3306/tcp":[{"HostIp":"0.0.0.0","HostPort":"3306"},{"HostIp":"::","HostPort":"3306"}],"33060/tcp":null}}}"#;
        let i: ContainerInspect = parse::<InspectJson>("inspect", raw).unwrap().into();
        assert!(!format!("{i:?}").contains("hunter2"));
        assert_eq!(i.name, "shop-db");
        assert_eq!(i.restart_count, 2);
        assert_eq!(i.mounts[0].source, "db");
        assert_eq!(i.networks, vec!["shop_default"]);
        assert_eq!(i.ports.len(), 2, "IPv4 and IPv6 bindings collapse");
        assert_eq!(
            i.health.unwrap().last.unwrap().output.as_deref(),
            Some("ok")
        );
        assert_eq!(i.command.as_deref(), Some("mysqld"));
    }

    #[test]
    fn stats_of_the_api_and_of_the_cli() {
        let raw = br#"{"read":"2026-11-27T10:00:00Z","cpu_stats":{"cpu_usage":{"total_usage":500},"system_cpu_usage":10000,"online_cpus":4},
          "memory_stats":{"usage":3000,"limit":8000,"stats":{"inactive_file":1000}},
          "networks":{"eth0":{"rx_bytes":10,"tx_bytes":20},"eth1":{"rx_bytes":1,"tx_bytes":2}},
          "blkio_stats":{"io_service_bytes_recursive":[{"op":"read","value":7},{"op":"write","value":9}]}}"#;
        let s: ContainerStats = parse::<StatsJson>("stats", raw).unwrap().into();
        assert_eq!(s.memory_used, 2000);
        assert_eq!(
            (s.net_rx, s.net_tx, s.block_read, s.block_write),
            (11, 22, 7, 9)
        );
        let cli: ContainerStats = parse::<CliStatsJson>(
            "stats",
            br#"{"CPUPerc":"12.50%","MemUsage":"1.5GiB / 4GiB","NetIO":"3kB / 1.2MB","BlockIO":"0B / 0B"}"#,
        )
        .unwrap()
        .into();
        assert_eq!(cli.cpu, CpuStats::Percent(12.5));
        assert_eq!(cli.memory_used, 1_610_612_736);
        assert_eq!(cli.net_tx, 1_200_000);
    }

    #[test]
    fn cli_ps_lines() {
        let line = br#"{"ID":"ABCDEF","Names":"shop-db","Image":"mysql:8.4","State":"","Status":"Exited (137) 2 minutes ago","Labels":"com.docker.compose.project=shop,com.docker.compose.service=db","Ports":"0.0.0.0:8080->80/tcp, :::8080->80/tcp, 443/tcp"}"#;
        let s: ContainerSummary = parse::<CliPsJson>("ps", line).unwrap().into();
        assert_eq!(s.state, "exited");
        assert_eq!(s.labels["com.docker.compose.project"], "shop");
        assert_eq!(s.ports.len(), 2);
        assert_eq!(human_bytes("512kB"), 512_000);
        assert_eq!(human_bytes("bogus"), 0);
    }
}
