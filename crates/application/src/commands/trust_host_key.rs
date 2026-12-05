//! `TrustHostKey`: the user confirms the fingerprint shown by `TestAccess` (TOFU): the SSH
//! host key of an SFTP access or of the tunnel of a database, or the TLS certificate of an
//! FTPS access or of a database reached directly.

use std::sync::Arc;

use arka_domain::DomainError;
use arka_domain::inventory::{
    Access, AccessKind, DockerTransport, FtpSecurity, HostKeyFingerprint, SshTunnel,
};
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use super::inputs::fingerprint;
use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, ServerRepository};
use crate::support::{load_server, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TrustHostKey {
    pub server_id: String,
    /// `SHA256:…` as reported by `TestAccess`.
    pub fingerprint: String,
    /// The access whose key it is: `mysql`/`postgres`/`mongo` (its SSH tunnel or, without
    /// one, the TLS certificate of the database), `ftp` (its TLS certificate). `None`: SFTP.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub kind: Option<crate::dto::AccessKindDto>,
    /// The key is the bastion of the SFTP jump (`ProxyJump`), not the target.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub jump: bool,
}

impl Command for TrustHostKey {
    type Output = ();
    const NAME: &'static str = "TrustHostKey";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        fingerprint(&self.fingerprint).map(drop)
    }
}

fn trusted_tunnel(t: &SshTunnel, key: HostKeyFingerprint) -> SshTunnel {
    t.with_host_key(Some(key))
}

/// The database access with its TLS certificate pinned.
fn with_certificate(access: Access, key: HostKeyFingerprint) -> Access {
    match access {
        Access::MySql {
            port,
            user,
            secret,
            tls,
            tunnel,
            ..
        } => Access::MySql {
            port,
            user,
            secret,
            tls,
            tunnel,
            certificate: Some(key),
        },
        Access::Postgres {
            port,
            user,
            secret,
            tls,
            tunnel,
            ..
        } => Access::Postgres {
            port,
            user,
            secret,
            tls,
            tunnel,
            certificate: Some(key),
        },
        Access::Mongo {
            port,
            user,
            secret,
            tls,
            tunnel,
            auth_source,
            ..
        } => Access::Mongo {
            port,
            user,
            secret,
            tls,
            tunnel,
            auth_source,
            certificate: Some(key),
        },
        other => other,
    }
}

pub struct TrustHostKeyHandler {
    servers: Arc<dyn ServerRepository>,
    clock: Arc<dyn Clock>,
}

impl TrustHostKeyHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<TrustHostKey> for TrustHostKeyHandler {
    async fn handle(&self, cmd: TrustHostKey) -> Result<(), AppError> {
        let id: ServerId = parse_id(&cmd.server_id)?;
        let key = fingerprint(&cmd.fingerprint)?;
        let mut server = load_server(&*self.servers, id).await?;
        let mut kind = cmd.kind.map_or(AccessKind::Sftp, AccessKind::from);
        // Docker with the SFTP credentials trusts the key of the SFTP access.
        if let Some(Access::Docker {
            transport: DockerTransport::SftpCredentials { .. },
            ..
        }) = server.access(kind)
        {
            kind = AccessKind::Sftp;
        }
        // So does a database tunnel that logs in with the SFTP credentials (SDD §6.2).
        if server
            .access(kind)
            .and_then(Access::tunnel)
            .is_some_and(SshTunnel::uses_sftp_credentials)
        {
            kind = AccessKind::Sftp;
        }
        let missing = || DomainError::AccessNotFound(kind.as_str());
        let updated = match server.access(kind).cloned().ok_or_else(missing)? {
            Access::Sftp {
                port,
                user,
                auth,
                host_key,
                jump,
            } if cmd.jump => Access::Sftp {
                port,
                user,
                auth,
                host_key,
                jump: Some(jump.ok_or_else(missing)?.with_host_key(Some(key))),
            },
            Access::Sftp {
                port,
                user,
                auth,
                jump,
                ..
            } => Access::Sftp {
                port,
                user,
                auth,
                host_key: Some(key),
                jump,
            },
            Access::Ftp {
                port,
                user,
                secret,
                security,
                ..
            } if security != FtpSecurity::Plain => Access::Ftp {
                port,
                user,
                secret,
                security,
                certificate: Some(key),
            },
            Access::MySql {
                port,
                user,
                secret,
                tls,
                tunnel: Some(t),
                certificate,
            } => Access::MySql {
                port,
                user,
                secret,
                tls,
                tunnel: Some(trusted_tunnel(&t, key)),
                certificate,
            },
            Access::Postgres {
                port,
                user,
                secret,
                tls,
                tunnel: Some(t),
                certificate,
            } => Access::Postgres {
                port,
                user,
                secret,
                tls,
                tunnel: Some(trusted_tunnel(&t, key)),
                certificate,
            },
            Access::Mongo {
                port,
                user,
                secret,
                tls,
                tunnel: Some(t),
                auth_source,
                certificate,
            } => Access::Mongo {
                port,
                user,
                secret,
                tls,
                tunnel: Some(trusted_tunnel(&t, key)),
                auth_source,
                certificate,
            },
            // The TLS certificate of a database reached directly (SDD §16).
            access if access.pins_database_certificate() => with_certificate(access, key),
            Access::Docker {
                transport:
                    DockerTransport::Ssh {
                        port,
                        user,
                        auth,
                        socket,
                        ..
                    },
                monitoring,
            } => Access::Docker {
                transport: DockerTransport::Ssh {
                    port,
                    user,
                    auth,
                    host_key: Some(key),
                    socket,
                },
                monitoring,
            },
            // Nothing to trust (a database without TLS or that checks a CA, plain FTP, this
            // Mac).
            _ => return Err(missing().into()),
        };
        server.update_access(updated, self.clock.now())?;
        self.servers.save(&mut server).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{FINGERPRINT, TestEnv, mysql_access, sftp_access};
    use arka_domain::inventory::{Host, Port, SecretRef, SshAuth, TlsMode, Username};

    #[test]
    fn stores_the_key_of_a_tunnel_and_the_certificate_of_ftps() {
        let env = TestEnv::new();
        let tunnel = SshTunnel::new(
            Host::parse("bastion").unwrap(),
            Port::SSH,
            Username::new("jump").unwrap(),
            SshAuth::Password(SecretRef::new("arka/db/tunnel").unwrap()),
            None,
        );
        let pg = Access::Postgres {
            port: Port::POSTGRES,
            user: Username::new("u").unwrap(),
            secret: SecretRef::new("arka/db/pg").unwrap(),
            tls: TlsMode::Disabled,
            tunnel: Some(tunnel),
            certificate: None,
        };
        let ftp = Access::Ftp {
            port: Port::FTP,
            user: Username::new("u").unwrap(),
            secret: SecretRef::new("arka/db/ftp").unwrap(),
            security: FtpSecurity::ExplicitTls,
            certificate: None,
        };
        let server = env.seed_server("db-01", vec![pg, ftp]);
        for kind in [
            crate::dto::AccessKindDto::Postgres,
            crate::dto::AccessKindDto::Ftp,
        ] {
            block_on(env.commands().dispatch(TrustHostKey {
                server_id: server.id().to_string(),
                fingerprint: FINGERPRINT.into(),
                kind: Some(kind),
                jump: false,
            }))
            .unwrap();
        }
        let stored = env.server(server.id());
        assert_eq!(
            stored
                .access(AccessKind::Postgres)
                .unwrap()
                .tunnel()
                .unwrap()
                .own_host_key()
                .unwrap()
                .as_str(),
            FINGERPRINT
        );
        assert!(matches!(
            stored.access(AccessKind::Ftp),
            Some(Access::Ftp { certificate: Some(k), .. }) if k.as_str() == FINGERPRINT
        ));
    }

    #[test]
    fn a_tunnel_with_the_sftp_credentials_trusts_the_sftp_key() {
        let env = TestEnv::new();
        let tunnel = SshTunnel::build(
            arka_domain::inventory::TunnelHost::SameServer,
            arka_domain::inventory::TunnelLogin::SftpCredentials,
            None,
        )
        .unwrap();
        let mysql = Access::MySql {
            port: Port::MYSQL,
            user: Username::new("u").unwrap(),
            secret: SecretRef::new("arka/web/mysql").unwrap(),
            tls: TlsMode::Disabled,
            tunnel: Some(tunnel),
            certificate: None,
        };
        let server = env.seed_server("web-01", vec![mysql, sftp_access(None)]);
        block_on(env.commands().dispatch(TrustHostKey {
            server_id: server.id().to_string(),
            fingerprint: FINGERPRINT.into(),
            kind: Some(crate::dto::AccessKindDto::Mysql),
            jump: false,
        }))
        .unwrap();
        let stored = env.server(server.id());
        assert!(matches!(
            stored.access(AccessKind::Sftp),
            Some(Access::Sftp { host_key: Some(k), .. }) if k.as_str() == FINGERPRINT
        ));
    }

    #[test]
    fn stores_the_fingerprint() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![sftp_access(None)]);
        block_on(env.commands().dispatch(TrustHostKey {
            server_id: server.id().to_string(),
            fingerprint: FINGERPRINT.into(),
            kind: None,
            jump: false,
        }))
        .unwrap();
        assert!(matches!(
            env.server(server.id()).access(AccessKind::Sftp),
            Some(Access::Sftp { host_key: Some(k), .. }) if k.as_str() == FINGERPRINT
        ));
    }

    #[test]
    fn needs_sftp_and_a_valid_fingerprint() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let err = block_on(env.commands().dispatch(TrustHostKey {
            server_id: server.id().to_string(),
            fingerprint: FINGERPRINT.into(),
            kind: None,
            jump: false,
        }))
        .unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.accessNotFound");
        // A database without tunnel and with `Preferred` TLS pins its certificate (SDD §16).
        block_on(env.commands().dispatch(TrustHostKey {
            server_id: server.id().to_string(),
            fingerprint: FINGERPRINT.into(),
            kind: Some(crate::dto::AccessKindDto::Mysql),
            jump: false,
        }))
        .unwrap();
        assert_eq!(
            env.server(server.id())
                .access(AccessKind::MySql)
                .and_then(Access::database_certificate)
                .map(HostKeyFingerprint::as_str),
            Some(FINGERPRINT)
        );
        // One without TLS has nothing to trust.
        let mut plain = mysql_access();
        if let Access::MySql { tls, .. } = &mut plain {
            *tls = arka_domain::inventory::TlsMode::Disabled;
        }
        let other = env.seed_server("db-02", vec![plain]);
        let err = block_on(env.commands().dispatch(TrustHostKey {
            server_id: other.id().to_string(),
            fingerprint: FINGERPRINT.into(),
            kind: Some(crate::dto::AccessKindDto::Mysql),
            jump: false,
        }))
        .unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.accessNotFound");
        let err = block_on(env.commands().dispatch(TrustHostKey {
            server_id: server.id().to_string(),
            fingerprint: "MD5:aa".into(),
            kind: None,
            jump: false,
        }))
        .unwrap_err();
        assert_eq!(err.code(), "validation");
    }
}
