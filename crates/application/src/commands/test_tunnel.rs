//! `TestTunnel` ("Probar SSH", SDD §14.4): opens only the SSH tunnel of a database access and
//! reports its latency and host key, before the database credentials are typed. Like
//! `TestAccess`, an unknown key is returned for the user to confirm with `TrustHostKey`.

use std::sync::Arc;

use arka_domain::DomainError;
use arka_domain::inventory::AccessKind;
use arka_domain::shared::ServerId;
use arka_domain::tasks::BackupOptions;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::dto::{AccessKindDto, AccessTestDto};
use crate::error::AppError;
use crate::ports::{ConnectorRegistry, SecretStore, ServerRepository};
use crate::support::{load_server, parse_id, resolve_access};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TestTunnel {
    pub server_id: String,
    /// `mysql` or `postgres`.
    pub kind: AccessKindDto,
}

impl Command for TestTunnel {
    type Output = AccessTestDto;
    const NAME: &'static str = "TestTunnel";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        if AccessKind::from(self.kind).supports_databases() {
            Ok(())
        } else {
            Err(AppError::Validation(DomainError::InvalidValue {
                field: "kind",
                reason: "only a database access has an SSH tunnel".to_owned(),
            }))
        }
    }
}

pub struct TestTunnelHandler {
    servers: Arc<dyn ServerRepository>,
    secrets: Arc<dyn SecretStore>,
    connectors: Arc<ConnectorRegistry>,
}

impl TestTunnelHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            secrets: ctx.secrets.clone(),
            connectors: ctx.connectors.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<TestTunnel> for TestTunnelHandler {
    async fn handle(&self, cmd: TestTunnel) -> Result<AccessTestDto, AppError> {
        let id: ServerId = parse_id(&cmd.server_id)?;
        let kind: AccessKind = cmd.kind.into();
        let server = load_server(&*self.servers, id).await?;
        // Resolved: "same server" and the SFTP login made explicit (SDD §6.2).
        let access = server
            .effective_access(kind)
            .ok_or(DomainError::AccessNotFound(kind.as_str()))?;
        let trusted_key = access
            .tunnel()
            .and_then(|t| t.endpoint())
            .ok_or(DomainError::AccessNotFound("tunnel"))?
            .host_key
            .cloned();
        let conn = resolve_access(
            &*self.secrets,
            id,
            server.host(),
            &access,
            BackupOptions::default().connect_timeout(),
        )
        .await?;
        let report = crate::ports::AccessTestReport::settle(
            self.connectors.tester(kind)?.test_tunnel(&conn).await,
        )?;
        let trusted = report
            .host_key
            .as_ref()
            .is_some_and(|presented| trusted_key.as_ref() == Some(presented));
        Ok(AccessTestDto {
            kind: cmd.kind,
            latency_ms: report.latency_ms,
            server_version: report.server_version,
            host_key: report.host_key.map(|k| k.to_string()),
            host_key_trusted: trusted,
            authenticated: report.authenticated,
            jump: report.jump,
        })
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access, sftp_access};

    #[test]
    fn needs_a_database_access_with_a_tunnel() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access(), sftp_access(None)]);
        let no_tunnel = block_on(env.commands().dispatch(TestTunnel {
            server_id: server.id().to_string(),
            kind: AccessKindDto::Mysql,
        }));
        assert_eq!(no_tunnel.unwrap_err().code(), "validation");
        let sftp = block_on(env.commands().dispatch(TestTunnel {
            server_id: server.id().to_string(),
            kind: AccessKindDto::Sftp,
        }));
        assert_eq!(sftp.unwrap_err().code(), "validation");
    }
}
