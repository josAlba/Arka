//! `SetContainerMonitoring`: the switch `[◉]` of a server (`Off` / `OnDemand` / `Always`).
//! It stays in the configuration audit (`ContainerMonitoringChanged`).

use std::sync::Arc;

use arka_domain::inventory::MonitoringMode;
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::containers::ContainersContext;
use crate::containers::dto::MonitoringModeDto;
use crate::error::AppError;
use crate::ports::{Clock, ServerRepository};
use crate::support::{load_server, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SetContainerMonitoring {
    pub server_id: String,
    pub mode: MonitoringModeDto,
}

impl Command for SetContainerMonitoring {
    type Output = ();
    const NAME: &'static str = "SetContainerMonitoring";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id).map(drop)
    }
}

pub struct SetContainerMonitoringHandler {
    servers: Arc<dyn ServerRepository>,
    clock: Arc<dyn Clock>,
}

impl SetContainerMonitoringHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<SetContainerMonitoring> for SetContainerMonitoringHandler {
    async fn handle(&self, cmd: SetContainerMonitoring) -> Result<(), AppError> {
        let id: ServerId = parse_id(&cmd.server_id)?;
        let mut server = load_server(&*self.servers, id).await?;
        let before = server.container_monitoring();
        server.set_container_monitoring(MonitoringMode::from(cmd.mode), self.clock.now())?;
        if server.container_monitoring() != before {
            self.servers.save(&mut server).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::containers::testing::ContainersEnv;

    #[test]
    fn changes_the_mode_once_and_needs_docker() {
        let env = ContainersEnv::new();
        let server = env.seed_inventory("web-01", &[]);
        let set = |mode| {
            block_on(env.commands().dispatch(SetContainerMonitoring {
                server_id: server.to_string(),
                mode,
            }))
        };
        set(MonitoringModeDto::Always).unwrap();
        set(MonitoringModeDto::Always).unwrap();
        assert_eq!(env.events_named("ContainerMonitoringChanged"), 1);
        assert_eq!(
            env.server(server).container_monitoring(),
            Some(MonitoringMode::Always)
        );
        let plain = env.seed_plain_server("db-01");
        let err = block_on(env.commands().dispatch(SetContainerMonitoring {
            server_id: plain.to_string(),
            mode: MonitoringModeDto::Off,
        }))
        .unwrap_err();
        assert_eq!(err.code(), "validation");
    }
}
