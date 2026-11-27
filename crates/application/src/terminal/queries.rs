//! `ListTerminalTargets`: whether each server can open a terminal, and why not (the UI
//! disables its buttons with the reason, SDD §14.11).

use std::sync::Arc;

use arka_domain::inventory::AccessKind;
use async_trait::async_trait;

use super::TerminalContext;
use super::availability::terminal_access;
use super::dto::{TerminalKindDto, TerminalTargetDto};
use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::ports::ServerRepository;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type)
)]
pub struct ListTerminalTargets;

impl Query for ListTerminalTargets {
    type Output = Vec<TerminalTargetDto>;
    const NAME: &'static str = "ListTerminalTargets";
}

pub struct ListTerminalTargetsHandler {
    servers: Arc<dyn ServerRepository>,
}

impl ListTerminalTargetsHandler {
    #[must_use]
    pub fn new(ctx: &TerminalContext) -> Self {
        Self {
            servers: Arc::clone(&ctx.servers),
        }
    }
}

#[async_trait]
impl QueryHandler<ListTerminalTargets> for ListTerminalTargetsHandler {
    async fn handle(&self, _: ListTerminalTargets) -> Result<Vec<TerminalTargetDto>, AppError> {
        let servers = self.servers.list().await?;
        Ok(servers
            .iter()
            .map(|server| match terminal_access(server) {
                Ok(kind) => TerminalTargetDto {
                    server_id: server.id().to_string(),
                    kind: Some(if kind == AccessKind::Local {
                        TerminalKindDto::Local
                    } else {
                        TerminalKindDto::Ssh
                    }),
                    unavailable: None,
                },
                Err(u) => TerminalTargetDto {
                    server_id: server.id().to_string(),
                    kind: None,
                    unavailable: Some(u.into()),
                },
            })
            .collect())
    }
}
