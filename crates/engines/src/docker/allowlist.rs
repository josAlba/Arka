//! The read-only allowlist of the Docker engine (ADR-010 §3): the only requests Arka ever
//! sends. Anything else is refused **here**, before a byte leaves this computer.

use crate::common::{EngineError, Result};

/// A container id as the engine accepts it: 64 lowercase hex characters (also the 12 of
/// `docker ps` without `--no-trunc`, which the adapter never uses).
pub(crate) fn valid_id(id: &str) -> bool {
    (id.len() == 64 || id.len() == 12) && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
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
            _ => {}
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
        let fixed = [Self::Version, Self::Info, Self::Ps]
            .into_iter()
            .filter_map(|c| c.command_line().ok());
        if fixed.into_iter().any(|c| c == line) {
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
        ] {
            assert_eq!(check_request("GET", &e.path()).unwrap(), e);
        }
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
