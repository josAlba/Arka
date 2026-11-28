//! `RunContainerAction` (RF-32): restart, stop or start a container.
//!
//! 1. The monitoring of the server must be on and not paused (`container_monitoring_off`).
//! 2. The user confirmed with the container name (`ContainerActionNotConfirmed`).
//! 3. It waits for a slot of the server: it never overlaps a backup or a restore of it.
//! 4. Success or failure, `ContainerActionPerformed` stays in the activity (audit). The
//!    new state arrives with the next observation of the monitor.

use std::sync::Arc;

use arka_domain::containers::{ActionOutcome, ContainerAction, ContainerId};
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::containers::ContainersContext;
use crate::containers::dto::{ActionOutcomeDto, ContainerActionDto, ContainerActionResultDto};
use crate::containers::ports::{ActionDone, ContainerActuator, ContainerInventoryRepository};
use crate::containers::support::{docker_access, ensure_actions_available};
use crate::error::AppError;
use crate::ports::{Clock, SecretStore, ServerRepository, ServerSlots};
use crate::support::{load_server, parse_id};

/// Attempts to store the audit when the monitor saved the inventory in between.
const AUDIT_ATTEMPTS: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RunContainerAction {
    pub server_id: String,
    pub container_id: String,
    pub action: ContainerActionDto,
    /// The container name the user typed (stop, restart) or confirmed (start).
    pub confirmation: Option<String>,
}

impl Command for RunContainerAction {
    type Output = ContainerActionResultDto;
    const NAME: &'static str = "RunContainerAction";
    /// It waits for the server and for Docker: never inside the single writer.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        ContainerId::new(&self.container_id)?;
        Ok(())
    }
}

pub struct RunContainerActionHandler {
    servers: Arc<dyn ServerRepository>,
    inventories: Arc<dyn ContainerInventoryRepository>,
    switch: Arc<dyn crate::containers::ports::ContainerMonitoringSwitch>,
    actuator: Arc<dyn ContainerActuator>,
    slots: Arc<dyn ServerSlots>,
    secrets: Arc<dyn SecretStore>,
    clock: Arc<dyn Clock>,
}

impl RunContainerActionHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            inventories: ctx.inventories.clone(),
            switch: ctx.switch.clone(),
            actuator: ctx.actuator.clone(),
            slots: ctx.slots.clone(),
            secrets: ctx.secrets.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

/// Stores `ContainerActionPerformed` (retries when the monitor saved the inventory in
/// between; best effort: the action already happened).
pub(crate) async fn audit(
    inventories: &dyn ContainerInventoryRepository,
    clock: &dyn Clock,
    server: ServerId,
    id: &ContainerId,
    action: ContainerAction,
    outcome: ActionOutcome,
) -> Result<(), AppError> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        let mut inventory = inventories
            .get(server)
            .await?
            .ok_or_else(|| AppError::not_found("container_inventory", server))?;
        inventory.record_action(id, action, outcome.clone(), clock.now())?;
        match inventories.save(&mut inventory).await {
            Ok(()) => return Ok(()),
            Err(crate::ports::RepoError::Conflict { .. }) if attempt < AUDIT_ATTEMPTS => {}
            Err(e) => return Err(e.into()),
        }
    }
}

#[async_trait]
impl CommandHandler<RunContainerAction> for RunContainerActionHandler {
    async fn handle(&self, cmd: RunContainerAction) -> Result<ContainerActionResultDto, AppError> {
        let server_id: ServerId = parse_id(&cmd.server_id)?;
        let id = ContainerId::new(&cmd.container_id)?;
        let action = ContainerAction::from(cmd.action);
        let server = load_server(&*self.servers, server_id).await?;
        ensure_actions_available(&server, self.switch.paused())?;
        let inventory = self
            .inventories
            .get(server_id)
            .await?
            .ok_or_else(|| AppError::not_found("container_inventory", server_id))?;
        let container = inventory
            .container(&id)
            .ok_or_else(|| AppError::not_found("container", id.short()))?;
        action.authorize(&container.name, cmd.confirmation.as_deref())?;
        let conn = docker_access(&*self.secrets, &server).await?;

        // Never while a backup or a restore of the server runs.
        let slot = self.slots.acquire(server_id).await;
        // The monitoring could have been turned off while waiting.
        let server = load_server(&*self.servers, server_id).await?;
        if let Err(e) = ensure_actions_available(&server, self.switch.paused()) {
            drop(slot);
            return Err(e);
        }
        let result = self.actuator.act(&conn, &id, action).await;
        drop(slot);

        let outcome = match &result {
            Ok(ActionDone::Done) => ActionOutcome::Done,
            Ok(ActionDone::AlreadyInState) => ActionOutcome::AlreadyInState,
            Err(e) => ActionOutcome::failed(&e.message),
        };
        tracing::info!(
            server_id = %server_id,
            container = id.short(),
            action = action.as_str(),
            outcome = outcome.as_str(),
            "container action"
        );
        if let Err(e) = audit(
            &*self.inventories,
            &*self.clock,
            server_id,
            &id,
            action,
            outcome,
        )
        .await
        {
            // The action happened (or failed) anyway: only its audit line is missing.
            tracing::warn!(server_id = %server_id, error = %e, "container action not audited");
        }
        match result? {
            ActionDone::Done => Ok(ContainerActionResultDto {
                outcome: ActionOutcomeDto::Done,
            }),
            ActionDone::AlreadyInState => Ok(ContainerActionResultDto {
                outcome: ActionOutcomeDto::AlreadyInState,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use arka_domain::DomainEvent;
    use arka_domain::containers::ContainerEvent;
    use arka_domain::inventory::MonitoringMode;
    use futures::executor::block_on;

    use super::*;
    use crate::containers::commands::SetContainerMonitoring;
    use crate::containers::dto::MonitoringModeDto;
    use crate::containers::ports::ContainerMonitoringSwitch;
    use crate::containers::testing::{ContainersEnv, container_id};
    use crate::error::ConflictKind;

    fn action(server: ServerId, a: ContainerActionDto, typed: Option<&str>) -> RunContainerAction {
        RunContainerAction {
            server_id: server.to_string(),
            container_id: container_id(1).to_string(),
            action: a,
            confirmation: typed.map(str::to_owned),
        }
    }

    fn performed(env: &ContainersEnv) -> Vec<(ContainerAction, ActionOutcome)> {
        env.events()
            .into_iter()
            .filter_map(|e| match e {
                DomainEvent::Containers(ContainerEvent::ContainerActionPerformed {
                    action,
                    outcome,
                    ..
                }) => Some((action, outcome)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn restarts_once_confirmed_and_audits_it_inside_the_slot() {
        let env = ContainersEnv::new();
        let server = env.seed_inventory("web-01", &[("shop-db", None)]);
        let done = block_on(env.commands().dispatch(action(
            server,
            ContainerActionDto::Restart,
            Some("shop-db"),
        )))
        .unwrap();
        assert_eq!(done.outcome, ActionOutcomeDto::Done);
        assert_eq!(
            env.slots.acquired(),
            vec![server],
            "it took the slot of the server"
        );
        let calls = env.actuator.calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![(server, container_id(1), ContainerAction::Restart)]
        );
        assert_eq!(
            performed(&env),
            vec![(ContainerAction::Restart, ActionOutcome::Done)]
        );
    }

    #[test]
    fn nothing_happens_without_the_typed_name() {
        let env = ContainersEnv::new();
        let server = env.seed_inventory("web-01", &[("shop-db", None)]);
        for typed in [None, Some("shop"), Some("SHOP-DB")] {
            let err = block_on(env.commands().dispatch(action(
                server,
                ContainerActionDto::Stop,
                typed,
            )))
            .unwrap_err();
            assert!(matches!(
                err,
                AppError::Validation(arka_domain::DomainError::ContainerActionNotConfirmed(_))
            ));
        }
        assert!(env.actuator.calls.lock().unwrap().is_empty());
        assert!(env.slots.acquired().is_empty());
        assert!(performed(&env).is_empty());
    }

    #[test]
    fn needs_the_monitoring_on_and_not_paused() {
        let env = ContainersEnv::new();
        let server = env.seed_inventory("web-01", &[("shop-db", None)]);
        block_on(env.commands().dispatch(SetContainerMonitoring {
            server_id: server.to_string(),
            mode: MonitoringModeDto::Off,
        }))
        .unwrap();
        assert_eq!(
            env.server(server).container_monitoring(),
            Some(MonitoringMode::Off)
        );
        let off = block_on(env.commands().dispatch(action(
            server,
            ContainerActionDto::Start,
            Some("shop-db"),
        )))
        .unwrap_err();
        assert_eq!(
            off,
            AppError::Conflict(ConflictKind::ContainerMonitoringOff)
        );
        assert_eq!(off.code(), "container_monitoring_off");
        block_on(env.commands().dispatch(SetContainerMonitoring {
            server_id: server.to_string(),
            mode: MonitoringModeDto::Always,
        }))
        .unwrap();
        block_on(env.switch.set_paused(true)).unwrap();
        let paused = block_on(env.commands().dispatch(action(
            server,
            ContainerActionDto::Start,
            Some("shop-db"),
        )))
        .unwrap_err();
        assert_eq!(
            paused,
            AppError::Conflict(ConflictKind::ContainerMonitoringOff)
        );
        assert!(env.actuator.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_failure_is_audited_and_reported() {
        let env = ContainersEnv::new();
        let server = env.seed_inventory("web-01", &[("shop-db", None)]);
        env.actuator.fail.store(true, Ordering::SeqCst);
        let err = block_on(env.commands().dispatch(action(
            server,
            ContainerActionDto::Stop,
            Some("shop-db"),
        )))
        .unwrap_err();
        assert_eq!(err.code(), "connector");
        assert!(matches!(
            performed(&env).as_slice(),
            [(ContainerAction::Stop, ActionOutcome::Failed { .. })]
        ));
        env.actuator.fail.store(false, Ordering::SeqCst);
        env.actuator.already.store(true, Ordering::SeqCst);
        let same = block_on(env.commands().dispatch(action(
            server,
            ContainerActionDto::Start,
            Some("shop-db"),
        )))
        .unwrap();
        assert_eq!(same.outcome, ActionOutcomeDto::AlreadyInState);
    }

    #[test]
    fn an_unknown_container_is_not_found() {
        let env = ContainersEnv::new();
        let server = env.seed_inventory("web-01", &[("shop-db", None)]);
        let mut cmd = action(server, ContainerActionDto::Restart, Some("x"));
        cmd.container_id = container_id(99).to_string();
        assert!(matches!(
            block_on(env.commands().dispatch(cmd)).unwrap_err(),
            AppError::NotFound { .. }
        ));
    }
}
