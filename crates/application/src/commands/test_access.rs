//! `TestAccess`: connects with an access and reports version, latency and SSH host key.
//! It mutates nothing (it is a command because it has side effects on the remote server).

use std::sync::Arc;

use arka_domain::DomainError;
use arka_domain::inventory::{Access, AccessKind};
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
pub struct TestAccess {
    pub server_id: String,
    pub kind: AccessKindDto,
}

impl Command for TestAccess {
    type Output = AccessTestDto;
    const NAME: &'static str = "TestAccess";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id).map(drop)
    }
}

pub struct TestAccessHandler {
    servers: Arc<dyn ServerRepository>,
    secrets: Arc<dyn SecretStore>,
    connectors: Arc<ConnectorRegistry>,
}

impl TestAccessHandler {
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
impl CommandHandler<TestAccess> for TestAccessHandler {
    async fn handle(&self, cmd: TestAccess) -> Result<AccessTestDto, AppError> {
        let id: ServerId = parse_id(&cmd.server_id)?;
        let kind: AccessKind = cmd.kind.into();
        let server = load_server(&*self.servers, id).await?;
        // Docker with the SFTP credentials connects with the SFTP login.
        let access = &server
            .effective_access(kind)
            .ok_or(DomainError::AccessNotFound(kind.as_str()))?;
        let tester = self.connectors.tester(kind)?;
        let conn = resolve_access(
            &*self.secrets,
            id,
            server.host(),
            access,
            BackupOptions::default().connect_timeout(),
        )
        .await?;
        let report = crate::ports::AccessTestReport::settle(tester.test(&conn).await)?;
        // The key the access already trusts: SFTP, the tunnel of a database, or the
        // certificate of FTPS or of a database reached directly.
        let stored = match access {
            Access::Sftp { host_key, jump, .. } => {
                if report.jump {
                    jump.as_ref()
                        .and_then(arka_domain::inventory::SftpJump::host_key)
                } else {
                    host_key.as_ref()
                }
            }
            Access::Ftp { certificate, .. } => certificate.as_ref(),
            Access::Docker {
                transport: arka_domain::inventory::DockerTransport::Ssh { host_key, .. },
                ..
            } => host_key.as_ref(),
            other => match other.tunnel() {
                Some(t) => t.endpoint().and_then(|e| e.host_key),
                None => other.database_certificate(),
            },
        };
        let trusted = report
            .host_key
            .as_ref()
            .is_some_and(|presented| stored == Some(presented));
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
    use arka_domain::inventory::HostKeyFingerprint;
    use futures::executor::block_on;

    use super::*;
    use crate::ports::{AccessTestReport, ConnectorError, ConnectorErrorKind};
    use crate::testing::{FINGERPRINT, TestEnv, mysql_access, sftp_access};

    #[test]
    fn reports_version_latency_and_host_key() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![sftp_access(None)]);
        env.secrets.insert("arka/web-01/sftp", "pw");
        env.tester.respond(Ok(AccessTestReport {
            latency_ms: 4,
            server_version: Some("OpenSSH_9.6".into()),
            host_key: Some(HostKeyFingerprint::new(FINGERPRINT).unwrap()),
            authenticated: true,
            jump: false,
        }));
        let out = block_on(env.commands().dispatch(TestAccess {
            server_id: server.id().to_string(),
            kind: AccessKindDto::Sftp,
        }))
        .unwrap();
        assert_eq!(out.latency_ms, 4);
        assert_eq!(out.host_key.as_deref(), Some(FINGERPRINT));
        assert!(!out.host_key_trusted);
        assert_eq!(env.tester.last_secret_count(), 1, "secrets were resolved");
    }

    #[test]
    fn connector_errors_and_missing_access_are_mapped() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        env.secrets.insert("arka/web-01/mysql", "pw");
        env.tester.respond(Err(ConnectorError::new(
            ConnectorErrorKind::Auth,
            "access denied",
        )));
        let err = block_on(env.commands().dispatch(TestAccess {
            server_id: server.id().to_string(),
            kind: AccessKindDto::Mysql,
        }))
        .unwrap_err();
        assert!(matches!(
            err,
            AppError::Connector {
                transient: false,
                code: "AuthFailed",
                ..
            }
        ));
        let err = block_on(env.commands().dispatch(TestAccess {
            server_id: server.id().to_string(),
            kind: AccessKindDto::Sftp,
        }))
        .unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.accessNotFound");
    }
}
