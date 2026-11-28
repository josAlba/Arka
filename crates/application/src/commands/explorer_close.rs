//! `CloseDataExplorer` and `StopExplorerQuery` (SDD §14.13): closing an explorer cancels its
//! preparation, stops its statements and deletes its temporary database; "Detener"
//! interrupts one statement.

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::explorer::ExplorerContext;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CloseDataExplorer {
    pub explorer_id: String,
}

impl Command for CloseDataExplorer {
    type Output = ();
    const NAME: &'static str = "CloseDataExplorer";
    const TRANSACTIONAL: bool = false;
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct StopExplorerQuery {
    pub explorer_id: String,
    pub query_id: String,
}

impl Command for StopExplorerQuery {
    /// Whether a statement was running.
    type Output = bool;
    const NAME: &'static str = "StopExplorerQuery";
    const TRANSACTIONAL: bool = false;
}

pub struct ExplorerSessionHandler {
    explorer: ExplorerContext,
}

impl ExplorerSessionHandler {
    #[must_use]
    pub fn new(explorer: &ExplorerContext) -> Arc<Self> {
        Arc::new(Self {
            explorer: explorer.clone(),
        })
    }
}

#[async_trait]
impl CommandHandler<CloseDataExplorer> for ExplorerSessionHandler {
    async fn handle(&self, cmd: CloseDataExplorer) -> Result<(), AppError> {
        // Idempotent: closing twice (or after a restart) is fine.
        self.explorer.runtime.cancel(&cmd.explorer_id);
        let known = self.explorer.sessions.forget(&cmd.explorer_id);
        // A running preparation deletes it again when it notices the cancellation.
        self.explorer.workspace.remove(&cmd.explorer_id).await?;
        tracing::info!(explorer = %cmd.explorer_id, known, "explorer closed");
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<StopExplorerQuery> for ExplorerSessionHandler {
    async fn handle(&self, cmd: StopExplorerQuery) -> Result<bool, AppError> {
        Ok(self
            .explorer
            .sessions
            .stop_query(&cmd.explorer_id, &cmd.query_id))
    }
}
