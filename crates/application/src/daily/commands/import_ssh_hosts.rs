//! `ImportSshHosts`: creates the chosen `Host`s of `~/.ssh/config` as servers with an SFTP
//! access by key (SDD §14.4). The key is referenced by its path; with an SSH agent no
//! passphrase is asked for. The host key is confirmed on the first connection (TOFU).

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::commands::inputs::{AccessInput, SftpJumpInput, SshAuthInput};
use crate::commands::{RegisterServer, RegisterServerHandler};
use crate::context::AppContext;
use crate::daily::DailyContext;
use crate::daily::dto::{SshImportCreatedDto, SshImportItem, SshImportResultDto, SshSkippedDto};
use crate::daily::ports::SshConfigSource;
use crate::daily::ssh_import::preview;
use crate::dto::{ActivityCategory, ActivityLevel};
use crate::error::AppError;
use crate::ops::ports::ActivityRecorder;
use crate::ports::{Clock, ServerRepository};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ImportSshHosts {
    pub hosts: Vec<SshImportItem>,
}

impl Command for ImportSshHosts {
    type Output = SshImportResultDto;
    const NAME: &'static str = "ImportSshHosts";
    // One server after the other through `RegisterServer` (each atomic with its events).
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        if self.hosts.is_empty() || self.hosts.len() > 500 {
            return Err(AppError::Validation(
                arka_domain::DomainError::InvalidValue {
                    field: "hosts",
                    reason: "1 to 500 hosts".into(),
                },
            ));
        }
        Ok(())
    }
}

pub struct ImportSshHostsHandler {
    source: Arc<dyn SshConfigSource>,
    servers: Arc<dyn ServerRepository>,
    register: RegisterServerHandler,
    activity: Arc<dyn ActivityRecorder>,
    clock: Arc<dyn Clock>,
}

impl ImportSshHostsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, daily: &DailyContext) -> Self {
        Self {
            source: daily.ssh_config.clone(),
            servers: ctx.servers.clone(),
            register: RegisterServerHandler::new(ctx),
            activity: daily.activity.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<ImportSshHosts> for ImportSshHostsHandler {
    async fn handle(&self, cmd: ImportSshHosts) -> Result<SshImportResultDto, AppError> {
        let scan = self.source.scan().await?;
        let servers = self.servers.list().await?;
        let (hosts, _) = preview(&scan, &servers, self.source.default_user().as_deref());
        let mut result = SshImportResultDto {
            created: Vec::new(),
            skipped: Vec::new(),
        };
        for item in &cmd.hosts {
            let skip = |reason: &str| SshSkippedDto {
                pattern: item.alias.clone(),
                reason: reason.to_owned(),
            };
            let Some(host) = hosts.iter().find(|h| h.alias == item.alias) else {
                result.skipped.push(skip("notFound"));
                continue;
            };
            let Some(user) = host.user.clone().filter(|_| host.importable) else {
                result.skipped.push(skip("notImportable"));
                continue;
            };
            let jump = host.jump.as_ref().map(|j| SftpJumpInput {
                host: Some(j.host.clone()),
                port: Some(j.port),
                user: Some(j.user.clone().unwrap_or_else(|| user.clone())),
                auth: Some(SshAuthInput::PrivateKey {
                    key_path: j.identity_file.clone().unwrap_or_default(),
                    passphrase: None,
                }),
            });
            let register = RegisterServer {
                name: item.name.trim().to_owned(),
                host: host.host.clone(),
                tags: vec![],
                accesses: vec![AccessInput::Sftp {
                    port: Some(host.port),
                    user,
                    auth: SshAuthInput::PrivateKey {
                        key_path: host.identity_file.clone().unwrap_or_default(),
                        passphrase: None,
                    },
                    jump,
                }],
                group_id: item.group_id.clone(),
            };
            if let Err(e) = crate::bus::Command::validate(&register) {
                result.skipped.push(skip(e.code()));
                continue;
            }
            match self.register.handle(register).await {
                Ok(id) => result.created.push(SshImportCreatedDto {
                    alias: item.alias.clone(),
                    server_id: id.to_string(),
                    name: item.name.trim().to_owned(),
                }),
                Err(e) => result.skipped.push(skip(e.code())),
            }
        }
        if !result.created.is_empty()
            && let Err(e) = self
                .activity
                .record(
                    self.clock.now(),
                    ActivityCategory::Config,
                    ActivityLevel::Info,
                    "daily.ssh_imported",
                    format!(
                        "{} servidores importados desde {}",
                        result.created.len(),
                        scan.path
                    ),
                )
                .await
        {
            tracing::warn!(error = %e, "activity entry not recorded");
        }
        Ok(result)
    }
}
