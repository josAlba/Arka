//! `PreviewSshImport`: the `Host`s of `~/.ssh/config` against the servers Arka already has
//! (Servidores → Importar, SDD §14.4).

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::daily::DailyContext;
use crate::daily::dto::SshImportPreviewDto;
use crate::daily::ports::SshConfigSource;
use crate::daily::ssh_import::preview;
use crate::error::AppError;
use crate::ports::ServerRepository;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewSshImport {}

impl Query for PreviewSshImport {
    type Output = SshImportPreviewDto;
    const NAME: &'static str = "PreviewSshImport";
}

pub struct PreviewSshImportHandler {
    source: Arc<dyn SshConfigSource>,
    servers: Arc<dyn ServerRepository>,
}

impl PreviewSshImportHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, daily: &DailyContext) -> Self {
        Self {
            source: daily.ssh_config.clone(),
            servers: ctx.servers.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<PreviewSshImport> for PreviewSshImportHandler {
    async fn handle(&self, _q: PreviewSshImport) -> Result<SshImportPreviewDto, AppError> {
        let scan = self.source.scan().await?;
        let servers = self.servers.list().await?;
        let (hosts, skipped) = preview(&scan, &servers, self.source.default_user().as_deref());
        Ok(SshImportPreviewDto {
            path: scan.path,
            found: scan.found,
            hosts,
            skipped,
            agent_available: self.source.agent_available(),
        })
    }
}
