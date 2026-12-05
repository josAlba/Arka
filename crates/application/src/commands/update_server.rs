//! `UpdateServer`: name, host, tags and the configuration of existing accesses.

use std::sync::Arc;

use arka_domain::DomainError;
use arka_domain::inventory::{Host, ServerName};
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use super::inputs::AccessInput;
use super::register_server::parse_tags;
use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, SecretStore, ServerRepository};
use crate::support::{
    ensure_server_name_free, forget_secrets, load_server, parse_id, share_login, store_secrets,
};

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct UpdateServer {
    pub server_id: String,
    pub name: String,
    pub host: String,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub tags: Vec<String>,
    /// New configuration of accesses the server already has (one per kind). A `None` secret
    /// keeps the stored one. Use `AddAccess` / `RemoveAccess` to change the set of accesses.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub accesses: Vec<AccessInput>,
}

impl Command for UpdateServer {
    type Output = ();
    const NAME: &'static str = "UpdateServer";
    /// It calls the keychain, which may block for a long time (macOS can ask the user):
    /// a transaction would hold the only write connection meanwhile and make every other
    /// writer (e.g. a running backup) time out. It saves one aggregate, atomically with its
    /// events, and the repository guards concurrency (unique name / version).
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        ServerName::new(&self.name)?;
        // An empty host is checked against the accesses in the handler (`Host::of_server`).
        if !self.host.trim().is_empty() {
            Host::parse(&self.host)?;
        }
        parse_tags(&self.tags)?;
        self.accesses.iter().try_for_each(AccessInput::check)
    }
}

pub struct UpdateServerHandler {
    servers: Arc<dyn ServerRepository>,
    secrets: Arc<dyn SecretStore>,
    clock: Arc<dyn Clock>,
}

impl UpdateServerHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            secrets: ctx.secrets.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<UpdateServer> for UpdateServerHandler {
    async fn handle(&self, cmd: UpdateServer) -> Result<(), AppError> {
        let id: ServerId = parse_id(&cmd.server_id)?;
        let mut server = load_server(&*self.servers, id).await?;
        let name = ServerName::new(&cmd.name)?;
        ensure_server_name_free(&*self.servers, &name, Some(id)).await?;
        let now = self.clock.now();
        let mut secrets = Vec::new();
        let mut unused = Vec::new();
        // The accesses that stop borrowing a login first, then the ones that lend it (SFTP, FTP)
        // and last the ones that borrow it: so SFTP can give up its password once nobody uses
        // it, and a new borrower sees the lender as it ends up.
        let mut inputs: Vec<&AccessInput> = cmd.accesses.iter().collect();
        inputs.sort_by_key(|i| {
            if i.login_from().is_some() {
                2
            } else {
                u8::from(i.kind().can_lend_login())
            }
        });
        for input in inputs {
            let kind = input.kind();
            let existing = server
                .access(kind)
                .ok_or(DomainError::AccessNotFound(kind.as_str()))?;
            let was_shared = server.login_source(kind).is_some();
            // Its own password, given up to share another one: forgotten once saved.
            if !was_shared
                && input.login_from().is_some()
                && let Some((_, own)) = existing.password_login()
            {
                unused.push(own.clone());
            }
            let draft = input.build_with(id, Some(existing), was_shared)?;
            let access = share_login(draft.access, input.login_from(), server.accesses())?;
            server.update_access(access, now)?;
            secrets.extend(draft.secrets);
        }
        let host = Host::of_server(&cmd.host, server.accesses())?;
        server.update_details(name, host, parse_tags(&cmd.tags)?, now);
        store_secrets(&*self.secrets, &secrets).await?;
        self.servers.save(&mut server).await?;
        // Never one another access still uses.
        unused.retain(|r| {
            !server
                .accesses()
                .iter()
                .any(|a| a.password_login().is_some_and(|(_, s)| s == r))
        });
        forget_secrets(&*self.secrets, &unused).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::inventory::{Access, AccessKind};
    use futures::executor::block_on;

    use super::*;
    use crate::error::ConflictKind;
    use crate::testing::{TestEnv, mysql_access};

    fn cmd(id: ServerId, name: &str, accesses: Vec<AccessInput>) -> UpdateServer {
        UpdateServer {
            server_id: id.to_string(),
            name: name.into(),
            host: "web01.example.com".into(),
            tags: vec![],
            accesses,
        }
    }

    #[test]
    fn updates_details_and_access_keeping_secret() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let input = AccessInput::Mysql {
            login_from: None,
            port: Some(3307),
            user: "root".into(),
            password: None,
            tls: None,
            tunnel: None,
        };
        block_on(
            env.commands()
                .dispatch(cmd(server.id(), "web-02", vec![input])),
        )
        .unwrap();
        let stored = env.server(server.id());
        assert_eq!(stored.name().as_str(), "web-02");
        assert_eq!(stored.host().to_string(), "web01.example.com");
        assert!(matches!(
            stored.access(AccessKind::MySql),
            Some(Access::MySql { port, .. }) if port.get() == 3307
        ));
        assert_eq!(env.secrets.len(), 0, "no new secret was sent");
        assert_eq!(stored.version(), 2);
    }

    #[test]
    fn name_of_another_server_is_a_conflict() {
        let env = TestEnv::new();
        env.seed_server("web-01", vec![mysql_access()]);
        let other = env.seed_server("web-02", vec![Access::local()]);
        let err = block_on(env.commands().dispatch(cmd(other.id(), "web-01", vec![]))).unwrap_err();
        assert_eq!(
            err,
            AppError::Conflict(ConflictKind::NameTaken("web-01".into()))
        );
        // Keeping its own name is fine.
        block_on(env.commands().dispatch(cmd(other.id(), "web-02", vec![]))).unwrap();
    }

    #[test]
    fn unknown_access_or_server_fails() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![Access::local()]);
        let input = AccessInput::Mysql {
            login_from: None,
            port: None,
            user: "u".into(),
            password: Some("p".into()),
            tls: None,
            tunnel: None,
        };
        let err = block_on(
            env.commands()
                .dispatch(cmd(server.id(), "web-01", vec![input])),
        )
        .unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.accessNotFound");
        let err = block_on(env.commands().dispatch(cmd(ServerId::new(), "x", vec![]))).unwrap_err();
        assert_eq!(err.code(), "not_found");
    }

    /// The trusted SSH host key belongs to the old host/port: changing either resets the
    /// TOFU trust (the user must test and confirm the key again).
    #[test]
    fn changing_host_or_port_resets_the_trusted_host_key() {
        use crate::commands::inputs::SshAuthInput;
        use crate::testing::{FINGERPRINT, sftp_access};

        let sftp = |port: Option<u16>| AccessInput::Sftp {
            port,
            user: "deploy".into(),
            auth: SshAuthInput::Password { password: None },
            jump: None,
        };
        let host_key = |env: &TestEnv, id| match env.server(id).access(AccessKind::Sftp) {
            Some(Access::Sftp { host_key, .. }) => host_key.clone(),
            other => panic!("{other:?}"),
        };
        let env = TestEnv::new();
        // Same host and port: the trust is kept.
        let server = env.seed_server("web-01", vec![sftp_access(Some(FINGERPRINT))]);
        let mut same = cmd(server.id(), "web-01", vec![sftp(None)]);
        same.host = "10.0.0.12".into();
        block_on(env.commands().dispatch(same)).unwrap();
        assert!(host_key(&env, server.id()).is_some());
        // Another host (access not even edited): reset.
        block_on(env.commands().dispatch(cmd(server.id(), "web-01", vec![]))).unwrap();
        assert!(host_key(&env, server.id()).is_none());

        // Another port: reset.
        let other = env.seed_server("web-02", vec![sftp_access(Some(FINGERPRINT))]);
        let mut moved = cmd(other.id(), "web-02", vec![sftp(Some(2222))]);
        moved.host = "10.0.0.12".into();
        block_on(env.commands().dispatch(moved)).unwrap();
        assert!(host_key(&env, other.id()).is_none());
    }

    /// Stop sharing the SFTP password and switch SFTP to a key in the same edit.
    #[test]
    fn a_shared_login_can_be_given_up_while_the_lender_changes() {
        let env = TestEnv::new();
        let sftp = crate::testing::sftp_access(None);
        let shared = mysql_access().sharing_login_of(&sftp).unwrap();
        let server = env.seed_server("web-01", vec![sftp, shared]);
        assert_eq!(
            env.server(server.id()).login_source(AccessKind::MySql),
            Some(AccessKind::Sftp)
        );
        let key = AccessInput::Sftp {
            port: None,
            user: "deploy".into(),
            auth: crate::commands::inputs::SshAuthInput::PrivateKey {
                key_path: "~/.ssh/id_ed25519".into(),
                passphrase: None,
            },
            jump: None,
        };
        // Without a password of its own, MySQL cannot stop sharing.
        let own = |password: Option<&str>| AccessInput::Mysql {
            login_from: None,
            port: None,
            user: "backup".into(),
            password: password.map(Into::into),
            tls: None,
            tunnel: None,
        };
        let err = block_on(env.commands().dispatch(cmd(
            server.id(),
            "web-01",
            vec![key.clone(), own(None)],
        )))
        .unwrap_err();
        assert_eq!(err.code(), "validation");
        block_on(env.commands().dispatch(cmd(
            server.id(),
            "web-01",
            vec![key, own(Some("own-pw"))],
        )))
        .unwrap();
        let stored = env.server(server.id());
        assert_eq!(stored.login_source(AccessKind::MySql), None);
        let (_, secret) = stored
            .access(AccessKind::MySql)
            .and_then(Access::password_login)
            .unwrap();
        assert_ne!(secret.as_str(), "arka/web-01/sftp", "its own keychain item");
    }
}
