//! `PauseContainerMonitoring` / `ResumeContainerMonitoring`: the global switch. Every
//! Docker connection closes and every server behaves as `Off`, without touching their
//! configuration. A setting, not a domain event.

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::containers::ContainersContext;
use crate::containers::ports::ContainerMonitoringSwitch;
use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type)
)]
pub struct PauseContainerMonitoring;

impl Command for PauseContainerMonitoring {
    type Output = ();
    const NAME: &'static str = "PauseContainerMonitoring";
    // The monitor must see it at once (it cuts the connections).
    const TRANSACTIONAL: bool = false;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type)
)]
pub struct ResumeContainerMonitoring;

impl Command for ResumeContainerMonitoring {
    type Output = ();
    const NAME: &'static str = "ResumeContainerMonitoring";
    const TRANSACTIONAL: bool = false;
}

pub struct PauseContainerMonitoringHandler {
    switch: Arc<dyn ContainerMonitoringSwitch>,
}

impl PauseContainerMonitoringHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            switch: ctx.switch.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<PauseContainerMonitoring> for PauseContainerMonitoringHandler {
    async fn handle(&self, _cmd: PauseContainerMonitoring) -> Result<(), AppError> {
        tracing::info!("container monitoring paused");
        Ok(self.switch.set_paused(true).await?)
    }
}

#[async_trait]
impl CommandHandler<ResumeContainerMonitoring> for PauseContainerMonitoringHandler {
    async fn handle(&self, _cmd: ResumeContainerMonitoring) -> Result<(), AppError> {
        tracing::info!("container monitoring resumed");
        Ok(self.switch.set_paused(false).await?)
    }
}
