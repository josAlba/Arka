//! `RegisterServer`: adds a server with its accesses; secrets go to the keychain.

use std::sync::Arc;

use arka_domain::inventory::{Host, Server, ServerName, Tag};
use arka_domain::shared::{ServerGroupId, ServerId};
use async_trait::async_trait;

use super::inputs::AccessInput;
use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, SecretStore, ServerGroupRepository, ServerRepository};
use crate::support::{
    ensure_server_name_free, forget_secrets, load_group, parse_id, share_login, store_secrets,
};

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RegisterServer {
    pub name: String,
    pub host: String,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub tags: Vec<String>,
    pub accesses: Vec<AccessInput>,
    /// Server group (`None` = "Sin grupo").
    #[cfg_attr(feature = "ipc", serde(default))]
    pub group_id: Option<String>,
}

pub(crate) fn parse_tags(tags: &[String]) -> Result<Vec<Tag>, AppError> {
    tags.iter()
        .map(|t| Tag::new(t).map_err(Into::into))
        .collect()
}

impl Command for RegisterServer {
    type Output = ServerId;
    const NAME: &'static str = "RegisterServer";
    /// It calls the keychain, which may block for a long time (macOS can ask the user):
    /// a transaction would hold the only write connection meanwhile and make every other
    /// writer (e.g. a running backup) time out. It saves one aggregate, atomically with its
    /// events, and the repository guards concurrency (unique name / version).
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        ServerName::new(&self.name)?;
        // An empty host is this computer when every access is local (`Host::of_server`).
        let only_local =
            !self.accesses.is_empty() && self.accesses.iter().all(AccessInput::is_on_this_machine);
        if !(only_local && self.host.trim().is_empty()) {
            Host::parse(&self.host)?;
        }
        parse_tags(&self.tags)?;
        if let Some(group) = &self.group_id {
            parse_id::<ServerGroupId>(group)?;
        }
        self.accesses.iter().try_for_each(AccessInput::check)
    }
}

pub struct RegisterServerHandler {
    servers: Arc<dyn ServerRepository>,
    groups: Arc<dyn ServerGroupRepository>,
    secrets: Arc<dyn SecretStore>,
    clock: Arc<dyn Clock>,
}

impl RegisterServerHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            groups: ctx.server_groups.clone(),
            secrets: ctx.secrets.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<RegisterServer> for RegisterServerHandler {
    async fn handle(&self, cmd: RegisterServer) -> Result<ServerId, AppError> {
        let name = ServerName::new(&cmd.name)?;
        ensure_server_name_free(&*self.servers, &name, None).await?;
        let group = match cmd.group_id.as_deref() {
            Some(raw) => Some(load_group(&*self.groups, parse_id(raw)?).await?.id()),
            None => None,
        };
        let id = ServerId::new();
        let mut accesses = Vec::with_capacity(cmd.accesses.len());
        let mut secrets = Vec::new();
        for input in &cmd.accesses {
            let draft = input.build(id, None)?;
            accesses.push(draft.access);
            secrets.extend(draft.secrets);
        }
        // «Usar el usuario y la contraseña de SFTP»: a reference to the lender's keychain item.
        for input in &cmd.accesses {
            if input.login_from().is_some()
                && let Some(i) = accesses.iter().position(|a| a.kind() == input.kind())
            {
                let shared = share_login(accesses[i].clone(), input.login_from(), &accesses)?;
                accesses[i] = shared;
            }
        }
        let mut server = Server::register(
            id,
            name,
            Host::of_server(&cmd.host, &accesses)?,
            accesses,
            parse_tags(&cmd.tags)?,
            self.clock.now(),
        )?;
        server.move_to_group(group, self.clock.now());
        store_secrets(&*self.secrets, &secrets).await?;
        if let Err(e) = self.servers.save(&mut server).await {
            let refs: Vec<_> = secrets.into_iter().map(|(r, _)| r).collect();
            forget_secrets(&*self.secrets, &refs).await;
            return Err(e.into());
        }
        tracing::info!(server_id = %id, "server registered");
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::commands::inputs::{SshAuthInput, TlsModeInput};
    use crate::error::ConflictKind;
    use crate::testing::TestEnv;

    pub(crate) fn mysql() -> AccessInput {
        AccessInput::Mysql {
            login_from: None,
            port: None,
            user: "backup".into(),
            password: Some("s3cret".into()),
            tls: Some(TlsModeInput::Preferred),
            tunnel: None,
        }
    }

    fn cmd(name: &str, accesses: Vec<AccessInput>) -> RegisterServer {
        RegisterServer {
            name: name.into(),
            host: "10.0.0.12".into(),
            tags: vec!["prod".into()],
            accesses,
            group_id: None,
        }
    }

    #[test]
    fn registers_server_and_stores_secrets() {
        let env = TestEnv::new();
        let sftp = AccessInput::Sftp {
            port: None,
            user: "deploy".into(),
            auth: SshAuthInput::Password {
                password: Some("pw".into()),
            },
            jump: None,
        };
        let id = block_on(env.commands().dispatch(cmd("web-01", vec![mysql(), sftp]))).unwrap();
        let server = env.server(id);
        assert_eq!(server.name().as_str(), "web-01");
        assert_eq!(server.accesses().len(), 2);
        assert_eq!(env.secrets.len(), 2);
        assert_eq!(env.events_named("ServerRegistered"), 1);
    }

    #[test]
    fn registers_inside_a_group() {
        let env = TestEnv::new();
        let prod = env.seed_group("Producción");
        let mut input = cmd("web-01", vec![mysql()]);
        input.group_id = Some(prod.id().to_string());
        let id = block_on(env.commands().dispatch(input)).unwrap();
        assert_eq!(env.server(id).group(), Some(prod.id()));
        assert_eq!(env.events_named("ServerMovedToGroup"), 1);
        let mut unknown = cmd("web-02", vec![mysql()]);
        unknown.group_id = Some(ServerGroupId::new().to_string());
        let err = block_on(env.commands().dispatch(unknown)).unwrap_err();
        assert_eq!(err.code(), "not_found");
    }

    #[test]
    fn duplicate_name_is_a_conflict() {
        let env = TestEnv::new();
        block_on(env.commands().dispatch(cmd("web-01", vec![mysql()]))).unwrap();
        let err = block_on(
            env.commands()
                .dispatch(cmd("web-01", vec![AccessInput::Local { folder: None }])),
        )
        .unwrap_err();
        assert_eq!(
            err,
            AppError::Conflict(ConflictKind::NameTaken("web-01".into()))
        );
    }

    #[test]
    fn invalid_input_is_rejected_by_validation() {
        let env = TestEnv::new();
        let mut bad = cmd("web-01", vec![mysql()]);
        bad.host = "not a host".into();
        let err = block_on(env.commands().dispatch(bad)).unwrap_err();
        assert_eq!(err.code(), "validation");
        let none = cmd("web-02", vec![]);
        let err = block_on(env.commands().dispatch(none)).unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.noAccesses");
        assert_eq!(env.secrets.len(), 0);
    }

    #[test]
    fn an_empty_host_is_this_computer_only_with_local_accesses() {
        let env = TestEnv::new();
        let folder = crate::commands::inputs::LocalFolderInput {
            path: "/Users/ana/Fotos".into(),
            volume: None,
        };
        let mut here = cmd(
            "mac",
            vec![AccessInput::Local {
                folder: Some(folder),
            }],
        );
        here.host = "  ".into();
        let id = block_on(env.commands().dispatch(here)).unwrap();
        let server = env.server(id);
        assert!(server.host().is_local());
        let folder = server
            .access(arka_domain::inventory::AccessKind::Local)
            .and_then(arka_domain::inventory::Access::local_folder)
            .unwrap();
        assert_eq!(folder.path().as_str(), "/Users/ana/Fotos");
        // A network access needs its host.
        let mut remote = cmd("web-01", vec![AccessInput::Local { folder: None }, mysql()]);
        remote.host = String::new();
        let err = block_on(env.commands().dispatch(remote)).unwrap_err();
        assert_eq!(err.code(), "validation");
    }

    #[test]
    fn missing_password_is_rejected() {
        let env = TestEnv::new();
        let access = AccessInput::Mysql {
            login_from: None,
            port: None,
            user: "backup".into(),
            password: None,
            tls: None,
            tunnel: None,
        };
        let err = block_on(env.commands().dispatch(cmd("web-01", vec![access]))).unwrap_err();
        assert_eq!(err.code(), "validation");
    }
}
