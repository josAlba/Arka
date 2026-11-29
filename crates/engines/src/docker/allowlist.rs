//! The allowlists of the Docker engine (ADR-010 §3): the only requests Arka ever sends.
//! Anything else is refused **here**, before a byte leaves this computer.
//!
//! - [`Endpoint`] / [`CliCommand`]: the **read-only** list, the only one the monitor's client
//!   ([`super::DockerClient`]) can use.
//! - [`ActionEndpoint`] / [`ActionCli`]: the **actions** of the user (restart, stop, start and
//!   logs, RF-32), used only by [`super::DockerActionClient`]. No endpoint is in both lists.

use crate::common::{EngineError, Result};

/// A container id as the engine accepts it: 64 lowercase hex characters (also the 12 of
/// `docker ps` without `--no-trunc`, which the adapter never uses).
pub(crate) fn valid_id(id: &str) -> bool {
    (id.len() == 64 || id.len() == 12) && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A volume name as the engine accepts it (`[A-Za-z0-9][A-Za-z0-9_.-]*`, ≤ 255).
pub(crate) fn valid_volume(name: &str) -> bool {
    name.len() <= 255
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// The endpoints of the API Arka may call (all `GET`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    Version,
    Info,
    /// `GET /containers/json?all=true`.
    ContainersList,
    /// `GET /containers/{id}/json` (the adapter never reads its environment).
    ContainerInspect(String),
    /// `GET /containers/{id}/stats?stream=false&one-shot=true`.
    ContainerStats(String),
    /// `GET /volumes` (RF-58: the volumes a task can copy).
    VolumesList,
    /// `GET /volumes/{name}` (its `Mountpoint`).
    VolumeInspect(String),
}

impl Endpoint {
    /// Path and query of the request.
    #[must_use]
    pub fn path(&self) -> String {
        match self {
            Self::Version => "/version".to_owned(),
            Self::Info => "/info".to_owned(),
            Self::ContainersList => "/containers/json?all=true".to_owned(),
            Self::ContainerInspect(id) => format!("/containers/{id}/json"),
            Self::ContainerStats(id) => {
                format!("/containers/{id}/stats?stream=false&one-shot=true")
            }
            Self::VolumesList => "/volumes".to_owned(),
            Self::VolumeInspect(name) => format!("/volumes/{name}"),
        }
    }

    /// Parses a request back to an endpoint: `None` if it is not on the allowlist (other
    /// methods, other paths, other queries, invalid ids).
    #[must_use]
    pub fn parse(method: &str, path_and_query: &str) -> Option<Self> {
        if method != "GET" {
            return None;
        }
        // An optional `/v1.xx` prefix (versioned API) is fine.
        let path = path_and_query
            .strip_prefix("/v1.")
            .and_then(|rest| rest.find('/').map(|i| &rest[i..]))
            .unwrap_or(path_and_query);
        match path {
            "/version" => return Some(Self::Version),
            "/info" => return Some(Self::Info),
            "/containers/json?all=true" => return Some(Self::ContainersList),
            "/volumes" => return Some(Self::VolumesList),
            _ => {}
        }
        if let Some(name) = path.strip_prefix("/volumes/") {
            return valid_volume(name).then(|| Self::VolumeInspect(name.to_owned()));
        }
        let rest = path.strip_prefix("/containers/")?;
        let (id, tail) = rest.split_once('/')?;
        if !valid_id(id) {
            return None;
        }
        match tail {
            "json" => Some(Self::ContainerInspect(id.to_owned())),
            "stats?stream=false&one-shot=true" => Some(Self::ContainerStats(id.to_owned())),
            _ => None,
        }
    }
}

/// Refuses any request that is not on the allowlist.
pub fn check_request(method: &str, path_and_query: &str) -> Result<Endpoint> {
    Endpoint::parse(method, path_and_query).ok_or_else(|| {
        tracing::warn!(
            method,
            path = path_and_query,
            "docker request refused by the allowlist"
        );
        EngineError::InvalidInput(format!(
            "docker: {method} {path_and_query} is not on the read-only allowlist"
        ))
    })
}

/// The `docker` subcommands the CLI fallback may run (read-only). Each one has a fixed
/// form; the only variable part is a validated container id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliCommand {
    Version,
    Info,
    Ps,
    Stats(String),
    Inspect(String),
    /// Whether the socket exists and the user may open it (`test -S`, `-r`, `-w`): to explain
    /// a refused forwarding. The path is quoted and may not contain quotes.
    ProbeSocket(String),
    /// `docker volume ls` (RF-58).
    VolumeLs,
    /// `docker volume inspect` of a validated name.
    VolumeInspect(String),
}

fn quoted_path(path: &str) -> Result<String> {
    if !path.starts_with('/') || path.chars().any(|c| c == '\'' || c.is_control()) {
        return Err(EngineError::InvalidInput(format!(
            "docker: invalid socket path {path:?}"
        )));
    }
    Ok(format!("'{path}'"))
}

/// Fields of `docker inspect` the fallback asks for: the template never includes
/// `.Config.Env`, so environment variables never leave the server.
const INSPECT_TEMPLATE: &str = r#"{"Id":{{json .Id}},"Name":{{json .Name}},"Created":{{json .Created}},"RestartCount":{{json .RestartCount}},"State":{{json .State}},"Mounts":{{json .Mounts}},"NetworkSettings":{"Networks":{{json .NetworkSettings.Networks}},"Ports":{{json .NetworkSettings.Ports}}},"Config":{"Image":{{json .Config.Image}},"Labels":{{json .Config.Labels}},"Cmd":{{json .Config.Cmd}}}}"#;

impl CliCommand {
    /// The command line (run through the login shell of the server, so every argument is a
    /// constant or a validated hex id, quoted).
    pub fn command_line(&self) -> Result<String> {
        let id = |id: &str| {
            if valid_id(id) {
                Ok(id.to_owned())
            } else {
                Err(EngineError::InvalidInput(format!(
                    "docker: invalid container id {id:?}"
                )))
            }
        };
        Ok(match self {
            Self::Version => "docker version --format '{{json .}}'".to_owned(),
            Self::Info => "docker info --format '{{json .}}'".to_owned(),
            Self::Ps => "docker ps --all --no-trunc --format '{{json .}}'".to_owned(),
            Self::Stats(c) => format!(
                "docker stats --no-stream --no-trunc --format '{{{{json .}}}}' {}",
                id(c)?
            ),
            Self::Inspect(c) => format!(
                "docker container inspect --format '{INSPECT_TEMPLATE}' {}",
                id(c)?
            ),
            Self::VolumeLs => "docker volume ls --format '{{json .}}'".to_owned(),
            Self::VolumeInspect(name) => {
                if !valid_volume(name) {
                    return Err(EngineError::InvalidInput(format!(
                        "docker: invalid volume name {name:?}"
                    )));
                }
                format!("docker volume inspect --format '{{{{json .}}}}' {name}")
            }
            Self::ProbeSocket(path) => {
                let p = quoted_path(path)?;
                format!(
                    "if [ ! -S {p} ]; then echo missing; elif [ -r {p} ] && [ -w {p} ]; then echo ok; else echo denied; fi"
                )
            }
        })
    }

    /// The fallback only ever runs these exact command lines.
    #[must_use]
    pub fn is_allowed(line: &str) -> bool {
        let candidates = |id: &str| {
            [Self::Stats(id.to_owned()), Self::Inspect(id.to_owned())]
                .into_iter()
                .filter_map(|c| c.command_line().ok())
                .collect::<Vec<_>>()
        };
        let fixed = [Self::Version, Self::Info, Self::Ps, Self::VolumeLs]
            .into_iter()
            .filter_map(|c| c.command_line().ok());
        if fixed.into_iter().any(|c| c == line) {
            return true;
        }
        if let Some(name) = line.strip_prefix("docker volume inspect --format '{{json .}}' ")
            && Self::VolumeInspect(name.to_owned())
                .command_line()
                .ok()
                .as_deref()
                == Some(line)
        {
            return true;
        }
        if let Some(path) = line
            .strip_prefix("if [ ! -S '")
            .and_then(|rest| rest.split_once('\'').map(|(p, _)| p))
            && Self::ProbeSocket(path.to_owned())
                .command_line()
                .ok()
                .as_deref()
                == Some(line)
        {
            return true;
        }
        line.rsplit_once(' ')
            .is_some_and(|(_, id)| valid_id(id) && candidates(id).iter().any(|c| c == line))
    }
}

/// Seconds Docker waits for a container to stop before killing it.
pub const STOP_TIMEOUT_SECS: u32 = 10;
/// Most log lines one request may ask for.
pub const MAX_LOG_TAIL: u32 = 5_000;

/// What an action does (RF-32).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerOp {
    Start,
    Stop,
    Restart,
    /// RF-58: freezes a container while a volume it uses is copied.
    Pause,
    /// Always after a [`Self::Pause`].
    Unpause,
}

impl ContainerOp {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Pause => "pause",
            Self::Unpause => "unpause",
        }
    }

    /// Takes the `?t=` of the stop timeout.
    const fn has_timeout(self) -> bool {
        matches!(self, Self::Stop | Self::Restart)
    }

    const ALL: [Self; 5] = [
        Self::Start,
        Self::Stop,
        Self::Restart,
        Self::Pause,
        Self::Unpause,
    ];
}

/// Options of a log request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogsOptions {
    /// Last lines (1..=[`MAX_LOG_TAIL`]).
    pub tail: u32,
    pub follow: bool,
    pub timestamps: bool,
}

/// The endpoints of the actions of the user (never used by the monitor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionEndpoint {
    /// `POST /containers/{id}/start|stop?t=10|restart?t=10`.
    Op(ContainerOp, String),
    /// `GET /containers/{id}/logs?stdout=1&stderr=1&tail=N&follow=0|1&timestamps=0|1`.
    Logs(String, LogsOptions),
}

fn bool_flag(v: bool) -> u8 {
    u8::from(v)
}

impl ActionEndpoint {
    #[must_use]
    pub const fn method(&self) -> &'static str {
        match self {
            Self::Op(..) => "POST",
            Self::Logs(..) => "GET",
        }
    }

    /// Path and query of the request.
    #[must_use]
    pub fn path(&self) -> String {
        match self {
            Self::Op(op, id) if !op.has_timeout() => format!("/containers/{id}/{}", op.as_str()),
            Self::Op(op, id) => format!("/containers/{id}/{}?t={STOP_TIMEOUT_SECS}", op.as_str()),
            Self::Logs(id, o) => format!(
                "/containers/{id}/logs?stdout=1&stderr=1&tail={}&follow={}&timestamps={}",
                o.tail,
                bool_flag(o.follow),
                bool_flag(o.timestamps)
            ),
        }
    }

    /// Parses a request back to an action: `None` if it is not on the actions list.
    #[must_use]
    pub fn parse(method: &str, path_and_query: &str) -> Option<Self> {
        let rest = path_and_query.strip_prefix("/containers/")?;
        let (id, tail) = rest.split_once('/')?;
        if !valid_id(id) {
            return None;
        }
        let candidates: Vec<Self> = if method == "POST" {
            ContainerOp::ALL
                .into_iter()
                .map(|op| Self::Op(op, id.to_owned()))
                .collect()
        } else if method == "GET" {
            let query = tail.strip_prefix("logs?")?;
            let mut options = LogsOptions {
                tail: 0,
                follow: false,
                timestamps: false,
            };
            for part in query.split('&') {
                let (k, v) = part.split_once('=')?;
                match (k, v) {
                    ("stdout" | "stderr", "1") => {}
                    ("tail", n) => options.tail = n.parse().ok()?,
                    ("follow", f) => options.follow = f == "1",
                    ("timestamps", t) => options.timestamps = t == "1",
                    _ => return None,
                }
            }
            if options.tail == 0 || options.tail > MAX_LOG_TAIL {
                return None;
            }
            vec![Self::Logs(id.to_owned(), options)]
        } else {
            return None;
        };
        candidates
            .into_iter()
            .find(|c| c.path() == path_and_query && c.method() == method)
    }
}

/// Refuses any request that is not on the actions list.
pub fn check_action_request(method: &str, path_and_query: &str) -> Result<ActionEndpoint> {
    ActionEndpoint::parse(method, path_and_query).ok_or_else(|| {
        tracing::warn!(
            method,
            path = path_and_query,
            "docker action refused by the allowlist"
        );
        EngineError::InvalidInput(format!(
            "docker: {method} {path_and_query} is not on the actions allowlist"
        ))
    })
}

/// The CLI equivalents of the actions (the server does not forward the socket).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionCli {
    Op(ContainerOp, String),
    Logs(String, LogsOptions),
}

impl ActionCli {
    /// The command line: constants and a validated hex id only.
    pub fn command_line(&self) -> Result<String> {
        let checked = |id: &str| {
            if valid_id(id) {
                Ok(id.to_owned())
            } else {
                Err(EngineError::InvalidInput(format!(
                    "docker: invalid container id {id:?}"
                )))
            }
        };
        Ok(match self {
            Self::Op(op, id) if !op.has_timeout() => {
                format!("docker {} {}", op.as_str(), checked(id)?)
            }
            Self::Op(op, id) => format!(
                "docker {} --time {STOP_TIMEOUT_SECS} {}",
                op.as_str(),
                checked(id)?
            ),
            Self::Logs(id, o) => {
                if o.tail == 0 || o.tail > MAX_LOG_TAIL {
                    return Err(EngineError::InvalidInput("docker: invalid tail".to_owned()));
                }
                format!(
                    "docker logs --tail {}{}{} {}",
                    o.tail,
                    if o.follow { " --follow" } else { "" },
                    if o.timestamps { " --timestamps" } else { "" },
                    checked(id)?
                )
            }
        })
    }

    /// The actions only ever run these exact command lines.
    #[must_use]
    pub fn is_allowed(line: &str) -> bool {
        let Some((_, id)) = line.rsplit_once(' ') else {
            return false;
        };
        if !valid_id(id) {
            return false;
        }
        let ops = ContainerOp::ALL
            .into_iter()
            .map(|op| Self::Op(op, id.to_owned()));
        if ops.filter_map(|c| c.command_line().ok()).any(|c| c == line) {
            return true;
        }
        let Some(rest) = line.strip_prefix("docker logs --tail ") else {
            return false;
        };
        let Some(tail) = rest.split(' ').next().and_then(|n| n.parse::<u32>().ok()) else {
            return false;
        };
        [(false, false), (true, false), (false, true), (true, true)]
            .into_iter()
            .filter_map(|(follow, timestamps)| {
                Self::Logs(
                    id.to_owned(),
                    LogsOptions {
                        tail,
                        follow,
                        timestamps,
                    },
                )
                .command_line()
                .ok()
            })
            .any(|c| c == line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "4f1c2e0a9b8d7c6e5f4a3b2c1d0e9f8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c3d2e";

    #[test]
    fn only_the_read_only_endpoints_pass() {
        for e in [
            Endpoint::Version,
            Endpoint::Info,
            Endpoint::ContainersList,
            Endpoint::ContainerInspect(ID.into()),
            Endpoint::ContainerStats(ID.into()),
            Endpoint::VolumesList,
            Endpoint::VolumeInspect("shop_data".into()),
        ] {
            assert_eq!(check_request("GET", &e.path()).unwrap(), e);
        }
        for path in [
            "/volumes/../containers",
            "/volumes/a b",
            "/volumes/x?force=1",
            "/volumes/",
        ] {
            assert!(check_request("GET", path).is_err(), "{path}");
        }
        assert!(check_request("DELETE", "/volumes/shop_data").is_err());
        assert!(check_request("POST", "/volumes/prune").is_err());
        let ls = CliCommand::VolumeLs.command_line().unwrap();
        assert!(CliCommand::is_allowed(&ls));
        let inspect = CliCommand::VolumeInspect("shop_data".into())
            .command_line()
            .unwrap();
        assert!(CliCommand::is_allowed(&inspect));
        assert!(
            CliCommand::VolumeInspect("x; reboot".into())
                .command_line()
                .is_err()
        );
        assert!(!CliCommand::is_allowed(
            "docker volume inspect --format '{{json .}}' x;reboot"
        ));
        assert!(!CliCommand::is_allowed("docker volume rm shop_data"));
        assert!(check_request("GET", "/v1.47/version").is_ok());
        for (method, path) in [
            ("POST", "/containers/json?all=true"),
            ("POST", &format!("/containers/{ID}/start")),
            ("POST", &format!("/containers/{ID}/stop")),
            ("DELETE", &format!("/containers/{ID}")),
            ("GET", &format!("/containers/{ID}/logs?stdout=1")),
            ("GET", &format!("/containers/{ID}/export")),
            ("GET", &format!("/containers/{ID}/archive?path=/etc")),
            ("GET", "/containers/json?all=true&size=1"),
            ("GET", "/images/json"),
            ("GET", "/secrets"),
            ("GET", "/containers/../images/json"),
            ("GET", "/containers/$(reboot)/json"),
            ("GET", &format!("/containers/{ID}/stats")),
            ("POST", "/exec/x/start"),
        ] {
            assert!(check_request(method, path).is_err(), "{method} {path}");
        }
    }

    fn every_action(id: &str) -> Vec<ActionEndpoint> {
        let mut out = vec![
            ActionEndpoint::Op(ContainerOp::Start, id.into()),
            ActionEndpoint::Op(ContainerOp::Stop, id.into()),
            ActionEndpoint::Op(ContainerOp::Restart, id.into()),
            ActionEndpoint::Op(ContainerOp::Pause, id.into()),
            ActionEndpoint::Op(ContainerOp::Unpause, id.into()),
        ];
        for (follow, timestamps) in [(false, false), (true, true), (true, false)] {
            out.push(ActionEndpoint::Logs(
                id.into(),
                LogsOptions {
                    tail: 500,
                    follow,
                    timestamps,
                },
            ));
        }
        out
    }

    #[test]
    fn the_two_lists_never_overlap() {
        // The monitor's list refuses every action; the actions list refuses every read.
        for action in every_action(ID) {
            assert!(
                check_request(action.method(), &action.path()).is_err(),
                "the read-only list accepts {action:?}"
            );
            assert_eq!(
                check_action_request(action.method(), &action.path()).unwrap(),
                action
            );
            let cli = match &action {
                ActionEndpoint::Op(op, id) => ActionCli::Op(*op, id.clone()),
                ActionEndpoint::Logs(id, o) => ActionCli::Logs(id.clone(), *o),
            };
            let line = cli.command_line().unwrap();
            assert!(!CliCommand::is_allowed(&line), "{line}");
            assert!(ActionCli::is_allowed(&line), "{line}");
        }
        for read in [
            Endpoint::Version,
            Endpoint::Info,
            Endpoint::ContainersList,
            Endpoint::ContainerInspect(ID.into()),
            Endpoint::ContainerStats(ID.into()),
        ] {
            assert!(check_action_request("GET", &read.path()).is_err());
            assert!(check_action_request("POST", &read.path()).is_err());
        }
        for line in [
            CliCommand::Ps.command_line().unwrap(),
            CliCommand::Inspect(ID.into()).command_line().unwrap(),
        ] {
            assert!(!ActionCli::is_allowed(&line));
        }
    }

    #[test]
    fn the_actions_list_is_closed() {
        for (method, path) in [
            ("POST", format!("/containers/{ID}/kill")),
            ("DELETE", format!("/containers/{ID}")),
            ("POST", format!("/containers/{ID}/stop?t=0")),
            ("POST", format!("/containers/{ID}/exec")),
            (
                "GET",
                format!("/containers/{ID}/logs?stdout=1&stderr=1&tail=0&follow=0&timestamps=0"),
            ),
            (
                "GET",
                format!("/containers/{ID}/logs?stdout=1&stderr=1&tail=99999&follow=0&timestamps=0"),
            ),
            (
                "GET",
                format!(
                    "/containers/{ID}/logs?stdout=1&stderr=1&tail=10&follow=0&timestamps=0&since=1"
                ),
            ),
            ("POST", "/containers/x;reboot/start".to_owned()),
            ("GET", format!("/containers/{ID}/archive?path=/")),
        ] {
            assert!(
                check_action_request(method, &path).is_err(),
                "{method} {path}"
            );
        }
        assert!(
            ActionCli::Op(ContainerOp::Stop, "; reboot".into())
                .command_line()
                .is_err()
        );
        assert!(!ActionCli::is_allowed(&format!("docker rm -f {ID}")));
        assert!(!ActionCli::is_allowed(&format!("docker exec {ID}")));
        assert!(!ActionCli::is_allowed(&format!(
            "docker stop --time 0 {ID}"
        )));
        assert!(!ActionCli::is_allowed(&format!(
            "docker logs --tail 10 --since 1h {ID}"
        )));
    }

    #[test]
    fn the_cli_runs_fixed_commands_with_validated_ids() {
        assert!(
            CliCommand::Stats("; rm -rf /".into())
                .command_line()
                .is_err()
        );
        let inspect = CliCommand::Inspect(ID.into()).command_line().unwrap();
        assert!(!inspect.contains("Env"), "never asks for the environment");
        assert!(CliCommand::is_allowed(&inspect));
        assert!(CliCommand::is_allowed(
            &CliCommand::Ps.command_line().unwrap()
        ));
        assert!(!CliCommand::is_allowed("docker rm -f x"));
        assert!(!CliCommand::is_allowed(&format!("docker restart {ID}")));
        assert!(!CliCommand::is_allowed("docker ps; reboot"));
        let probe = CliCommand::ProbeSocket("/var/run/docker.sock".into());
        assert!(CliCommand::is_allowed(&probe.command_line().unwrap()));
        assert!(
            CliCommand::ProbeSocket("/x'; reboot; '".into())
                .command_line()
                .is_err()
        );
    }
}
