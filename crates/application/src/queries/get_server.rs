//! `GetServer`: a server with the configuration of its accesses (no secrets) and its plans.

use std::sync::Arc;

use arka_domain::inventory::{Access, AccessKind, Server, SshAuth, TunnelHost};
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use super::nodes::{plan_summary, server_summary};
use crate::bus::{Query, QueryHandler};
use crate::context::{AppContext, FireCalendar};
use crate::dto::{
    AccessDetailDto, ServerDetailDto, ServerSummaryDto, SftpJumpDetailDto, TunnelDetailDto,
};
use crate::error::AppError;
use crate::ports::{Clock, SchematicReader, ServerRepository};
use crate::support::{load_server, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetServer {
    pub server_id: String,
}

impl Query for GetServer {
    type Output = ServerDetailDto;
    const NAME: &'static str = "GetServer";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id).map(drop)
    }
}

pub(crate) fn access_detail(server: &Server, access: &Access) -> AccessDetailDto {
    let mut dto = AccessDetailDto {
        kind: access.kind().into(),
        port: access.port().map(|p| p.get()),
        user: None,
        tls: None,
        auth_method: None,
        key_path: None,
        host_key: None,
        ftp_security: None,
        tunnel: None,
        jump: None,
        docker: None,
        auth_source: None,
        redis_copy: None,
        has_password: None,
        folder: None,
        login_from: server.login_source(access.kind()).map(Into::into),
    };
    let auth_of = |auth: &SshAuth| match auth {
        SshAuth::Password(_) => ("password".to_owned(), None),
        SshAuth::PrivateKey { path, .. } => ("privateKey".to_owned(), Some(path.to_string())),
    };
    match access {
        Access::MySql {
            user, tls, tunnel, ..
        }
        | Access::Postgres {
            user, tls, tunnel, ..
        }
        | Access::Mongo {
            user, tls, tunnel, ..
        } => {
            if let Access::Mongo { auth_source, .. } = access {
                dto.auth_source = Some(auth_source.to_string());
            }
            dto.user = Some(user.to_string());
            dto.tls = Some(tls.as_str().to_owned());
            // The pinned TLS certificate of the database (TOFU, SDD §16).
            dto.host_key = access.database_certificate().map(ToString::to_string);
            // The resolved tunnel says where SSH goes and with which login (also the SFTP one
            // it borrows); the stored one says how it was chosen.
            dto.tunnel = tunnel.as_ref().and_then(|t| {
                let resolved = t.resolve(server.host(), server.access(AccessKind::Sftp))?;
                let e = resolved.endpoint()?;
                let (auth_method, key_path) = auth_of(e.auth);
                Some(TunnelDetailDto {
                    same_server: *t.via() == TunnelHost::SameServer,
                    sftp_credentials: t.uses_sftp_credentials(),
                    host: e.host.to_string(),
                    port: e.port.get(),
                    user: e.user.to_string(),
                    auth_method,
                    key_path,
                    host_key: e.host_key.map(ToString::to_string),
                    db_host: e
                        .db_host
                        .map_or_else(|| server.host().to_string(), ToString::to_string),
                })
            });
        }
        Access::Sftp {
            user,
            auth,
            host_key,
            jump,
            ..
        } => {
            dto.user = Some(user.to_string());
            dto.host_key = host_key.as_ref().map(ToString::to_string);
            match auth {
                SshAuth::Password(_) => dto.auth_method = Some("password".to_owned()),
                SshAuth::PrivateKey { path, .. } => {
                    dto.auth_method = Some("privateKey".to_owned());
                    dto.key_path = Some(path.to_string());
                }
            }
            dto.jump = jump.as_ref().and_then(|j| {
                let e = j.endpoint()?;
                let (auth_method, key_path) = auth_of(e.auth);
                Some(SftpJumpDetailDto {
                    host: e.host.to_string(),
                    port: e.port.get(),
                    user: e.user.to_string(),
                    auth_method,
                    key_path,
                    host_key: e.host_key.map(ToString::to_string),
                })
            });
        }
        Access::Ftp {
            user,
            security,
            certificate,
            ..
        } => {
            dto.user = Some(user.to_string());
            dto.ftp_security = Some(security.as_str().to_owned());
            dto.host_key = certificate.as_ref().map(ToString::to_string);
        }
        Access::Docker {
            transport,
            monitoring,
        } => {
            use arka_domain::inventory::DockerTransport as T;
            let via = match transport {
                T::Ssh {
                    user,
                    auth,
                    host_key,
                    ..
                } => {
                    dto.user = Some(user.to_string());
                    dto.host_key = host_key.as_ref().map(ToString::to_string);
                    let (method, key_path) = auth_of(auth);
                    dto.auth_method = Some(method);
                    dto.key_path = key_path;
                    crate::containers::dto::DockerViaDto::Ssh
                }
                T::SftpCredentials { .. } => crate::containers::dto::DockerViaDto::Sftp,
                T::Local { .. } => crate::containers::dto::DockerViaDto::Local,
            };
            dto.docker = Some(crate::containers::dto::DockerDetailDto {
                via,
                socket: transport.socket().to_string(),
                monitoring: (*monitoring).into(),
            });
        }
        Access::Redis {
            user, secret, copy, ..
        } => {
            dto.user = user.as_ref().map(ToString::to_string);
            dto.has_password = Some(secret.is_some());
            dto.redis_copy = Some(if copy.is_ssh() { "ssh" } else { "network" }.to_owned());
        }
        Access::Local { folder } => {
            dto.folder = folder
                .as_ref()
                .map(crate::commands::inputs::LocalFolderInput::from);
        }
    }
    dto
}

pub struct GetServerHandler {
    servers: Arc<dyn ServerRepository>,
    reader: Arc<dyn SchematicReader>,
    clock: Arc<dyn Clock>,
    calendar: Arc<dyn FireCalendar>,
}

impl GetServerHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            reader: ctx.schematic.clone(),
            clock: ctx.clock.clone(),
            calendar: ctx.calendar.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetServer> for GetServerHandler {
    async fn handle(&self, query: GetServer) -> Result<ServerDetailDto, AppError> {
        let id: ServerId = parse_id(&query.server_id)?;
        let server = load_server(&*self.servers, id).await?;
        let row = self.reader.server(id).await?;
        let now = self.clock.now();
        let plans = self
            .reader
            .resources()
            .await?
            .iter()
            .filter(|r| r.server_id == id)
            .map(|r| plan_summary(r, row.as_ref(), &*self.calendar, now))
            .collect();
        // The read model may lag behind a just-registered server: fall back to the aggregate.
        let summary = row.as_ref().map_or_else(
            || ServerSummaryDto {
                id: id.to_string(),
                name: server.name().to_string(),
                host: server.host().to_string(),
                tags: server.tags().iter().map(ToString::to_string).collect(),
                health: server.health().into(),
                latency_ms: None,
                offline_since: None,
                accesses: server.access_kinds().into_iter().map(Into::into).collect(),
                plan_count: 0,
                group_id: server.group().map(|g| g.to_string()),
                // Without the read model the group colour is unknown: own colour or accent.
                identity: crate::dto::IdentityDto::new(
                    arka_domain::inventory::IdentityResolver::color_for(
                        server.appearance().color,
                        None,
                    ),
                    server.appearance().icon,
                ),
                access_details: None,
            },
            server_summary,
        );
        Ok(ServerDetailDto {
            summary,
            accesses: server
                .accesses()
                .iter()
                .map(|a| access_detail(&server, a))
                .collect(),
            plans,
        })
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::dto::AccessKindDto;
    use crate::testing::{FINGERPRINT, TestEnv, mysql_access, sftp_access};

    #[test]
    fn shows_access_configuration_without_secrets() {
        let env = TestEnv::new();
        let server = env.seed_server(
            "web-01",
            vec![mysql_access(), sftp_access(Some(FINGERPRINT))],
        );
        let dto = block_on(env.queries().ask(GetServer {
            server_id: server.id().to_string(),
        }))
        .unwrap();
        assert_eq!(dto.summary.name, "web-01");
        assert_eq!(dto.accesses.len(), 2);
        assert_eq!(dto.accesses[0].kind, AccessKindDto::Mysql);
        assert_eq!(dto.accesses[0].port, Some(3306));
        assert_eq!(dto.accesses[0].tls.as_deref(), Some("preferred"));
        assert_eq!(dto.accesses[1].auth_method.as_deref(), Some("password"));
        assert_eq!(dto.accesses[1].host_key.as_deref(), Some(FINGERPRINT));
        let err = block_on(env.queries().ask(GetServer {
            server_id: ServerId::new().to_string(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "not_found");
    }
}
