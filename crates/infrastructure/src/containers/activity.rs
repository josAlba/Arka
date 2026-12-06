//! The activity entries of the container events (SDD §8.2): readable Spanish lines for the
//! registry and the history of the side panel. The metrics are never written.

use arka_application::dto::{ActivityCategory, ActivityLevel};
use arka_domain::containers::{
    ActionOutcome, ContainerAction, ContainerEvent, ContainerHealth, ContainerState,
    UnreachableKind,
};
use arka_domain::inventory::MonitoringMode;
use arka_domain::shared::ServerId;
use serde_json::{Value, json};

/// One entry of the activity log.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ContainerEntry {
    pub category: ActivityCategory,
    pub level: ActivityLevel,
    pub server_id: Option<ServerId>,
    pub key: &'static str,
    pub params: Value,
    pub message: String,
    /// The container whose history it belongs to.
    pub container: Option<String>,
}

pub(crate) const fn mode_label(mode: MonitoringMode) -> &'static str {
    match mode {
        MonitoringMode::Off => "Desactivada",
        MonitoringMode::OnDemand => "Al mirar",
        MonitoringMode::Always => "Siempre",
    }
}

pub(crate) const fn reason_label(kind: UnreachableKind) -> &'static str {
    match kind {
        UnreachableKind::Credentials => "credenciales rechazadas",
        UnreachableKind::HostKey => "huella SSH sin confirmar o distinta",
        UnreachableKind::SocketPermission => "permiso denegado en el socket",
        UnreachableKind::DockerStopped => "Docker no está en marcha",
        UnreachableKind::ForwardingForbidden => "el servidor no permite reenviar el socket",
        UnreachableKind::Network => "sin conexión",
        UnreachableKind::Api => "error del motor",
    }
}

fn state_text(state: ContainerState) -> String {
    match state {
        ContainerState::Created => "creado".into(),
        ContainerState::Running => "en marcha".into(),
        ContainerState::Paused => "en pausa".into(),
        ContainerState::Restarting => "reiniciándose".into(),
        ContainerState::Exited {
            code,
            oom_killed: true,
        } => format!("se ha detenido: código {code}, sin memoria (OOM)"),
        ContainerState::Exited { code, .. } => format!("se ha detenido: código {code}"),
        ContainerState::Dead => "ha quedado muerto (dead)".into(),
    }
}

fn entry(
    category: ActivityCategory,
    level: ActivityLevel,
    server: Option<ServerId>,
    key: &'static str,
    params: Value,
    message: String,
    container: Option<&str>,
) -> ContainerEntry {
    ContainerEntry {
        category,
        level,
        server_id: server,
        key,
        params,
        message,
        container: container.map(str::to_owned),
    }
}

/// The entry of an event (`server` is the name of its server at that point). `None` for
/// events that are not worth a line (the first inventory, its heartbeats…).
#[allow(clippy::too_many_lines)]
pub(crate) fn describe(event: &ContainerEvent, server: Option<&str>) -> Option<ContainerEntry> {
    use ActivityCategory as Cat;
    use ActivityLevel as Lvl;
    use ContainerEvent as E;
    let host = server.unwrap_or("servidor desconocido");
    let sid = event.server_id();
    Some(match event {
        E::ContainerDiscovered {
            name,
            image,
            initial: false,
            state,
            ..
        } => entry(
            Cat::Health,
            if state.is_failure() {
                Lvl::Warn
            } else {
                Lvl::Info
            },
            sid,
            "container.discovered",
            json!({ "server": host, "container": name.as_str(), "image": image.as_str() }),
            format!("Nuevo contenedor `{name}` ({host}) · {image}"),
            Some(name.as_str()),
        ),
        E::ContainerDiscovered { .. } | E::ContainerInventoryObserved { .. } => return None,
        E::ContainerRecreated { name, image, .. } => entry(
            Cat::Health,
            Lvl::Info,
            sid,
            "container.recreated",
            json!({ "server": host, "container": name.as_str(), "image": image.as_str() }),
            format!("`{name}` ({host}) se ha recreado · {image}"),
            Some(name.as_str()),
        ),
        E::ContainerStateChanged { name, from, to, .. } => {
            let level = if to.is_failure() {
                Lvl::Error
            } else if matches!(to, ContainerState::Restarting) {
                Lvl::Warn
            } else {
                Lvl::Info
            };
            let message = match (from, to) {
                (f, ContainerState::Running) if !f.is_running() => {
                    format!("`{name}` ({host}) vuelve a estar en marcha")
                }
                _ => format!("`{name}` ({host}) {}", state_text(*to)),
            };
            entry(
                Cat::Health,
                level,
                sid,
                "container.state_changed",
                json!({ "server": host, "container": name.as_str(), "from": from.as_str(), "to": to.as_str() }),
                message,
                Some(name.as_str()),
            )
        }
        E::ContainerHealthChanged { name, from, to, .. } => {
            let (level, message) = match (from, to) {
                (_, ContainerHealth::Unhealthy) => (
                    Lvl::Warn,
                    format!("`{name}` ({host}) no supera su healthcheck (unhealthy)"),
                ),
                (ContainerHealth::Unhealthy, ContainerHealth::Healthy) => {
                    (Lvl::Info, format!("`{name}` ({host}) vuelve a estar sano"))
                }
                _ => return None,
            };
            entry(
                Cat::Health,
                level,
                sid,
                "container.health_changed",
                json!({ "server": host, "container": name.as_str(), "from": from.as_str(), "to": to.as_str() }),
                message,
                Some(name.as_str()),
            )
        }
        E::ContainerRestartLoopDetected { name, restarts, .. } => entry(
            Cat::Health,
            Lvl::Warn,
            sid,
            "container.restart_loop",
            json!({ "server": host, "container": name.as_str(), "restarts": restarts }),
            format!("`{name}` ({host}) lleva {restarts} reinicios en 10 min"),
            Some(name.as_str()),
        ),
        E::ContainerVanished { name, .. } => entry(
            Cat::Health,
            Lvl::Warn,
            sid,
            "container.vanished",
            json!({ "server": host, "container": name.as_str() }),
            format!("`{name}` ({host}) ha desaparecido"),
            Some(name.as_str()),
        ),
        E::DockerUnreachable { reason, .. } => entry(
            Cat::Health,
            Lvl::Error,
            sid,
            "docker.unreachable",
            json!({ "server": host, "reason": reason.kind().as_str() }),
            format!(
                "Docker de {host} no responde: {}",
                reason_label(reason.kind())
            ),
            None,
        ),
        E::DockerReachable {
            engine_version,
            recovered,
            ..
        } => entry(
            Cat::Health,
            Lvl::Info,
            sid,
            "docker.reachable",
            json!({ "server": host, "version": engine_version }),
            if *recovered {
                format!("Docker de {host} vuelve a responder (Docker {engine_version})")
            } else {
                format!("Docker de {host} conectado (Docker {engine_version})")
            },
            None,
        ),
        E::ContainerMonitoringChanged { from, to, .. } => entry(
            Cat::Config,
            Lvl::Info,
            sid,
            "docker.monitoring_changed",
            json!({ "server": host, "from": from.as_str(), "to": to.as_str() }),
            format!(
                "Monitorización de contenedores de {host}: {} → {}",
                mode_label(*from),
                mode_label(*to)
            ),
            None,
        ),
        E::ContainerGroupCreated { name, .. } => entry(
            Cat::Config,
            Lvl::Info,
            None,
            "container_group.created",
            json!({ "group": name.as_str() }),
            format!("Grupo de contenedores {name} creado"),
            None,
        ),
        E::ContainerGroupRenamed { previous, name, .. } => entry(
            Cat::Config,
            Lvl::Info,
            None,
            "container_group.renamed",
            json!({ "from": previous.as_str(), "to": name.as_str() }),
            format!("Grupo de contenedores {previous} renombrado a {name}"),
            None,
        ),
        E::ContainerGroupAppearanceChanged { .. } => entry(
            Cat::Config,
            Lvl::Info,
            None,
            "container_group.appearance_changed",
            json!({}),
            "Color o icono de un grupo de contenedores cambiado".to_owned(),
            None,
        ),
        E::ContainerGroupsReordered { order, .. } => entry(
            Cat::Config,
            Lvl::Info,
            None,
            "container_group.reordered",
            json!({ "groups": order.len() }),
            "Grupos de contenedores reordenados".to_owned(),
            None,
        ),
        E::ContainerGroupSelectorsChanged {
            name, selectors, ..
        } => entry(
            Cat::Config,
            Lvl::Info,
            None,
            "container_group.selectors_changed",
            json!({ "group": name.as_str(), "selectors": selectors }),
            format!(
                "Reglas del grupo {name}: {selectors} {}",
                if *selectors == 1 { "regla" } else { "reglas" }
            ),
            None,
        ),
        E::ContainerActionPerformed {
            name,
            action,
            outcome,
            ..
        } => {
            let verb = match action {
                ContainerAction::Start => "arrancado",
                ContainerAction::Stop => "parado",
                ContainerAction::Restart => "reiniciado",
                ContainerAction::ViewLogs => "logs abiertos",
                ContainerAction::Pause => "en pausa para copiar su volumen",
                ContainerAction::Unpause => "reanudado tras copiar su volumen",
            };
            let (level, message) = match (action, outcome) {
                (ContainerAction::ViewLogs, _) => (
                    Lvl::Info,
                    format!("Logs de {name} ({host}) abiertos desde Arka"),
                ),
                (ContainerAction::Pause | ContainerAction::Unpause, ActionOutcome::Done) => {
                    (Lvl::Info, format!("{name} ({host}) {verb}"))
                }
                (_, ActionOutcome::Done) => {
                    (Lvl::Info, format!("{name} ({host}) {verb} desde Arka"))
                }
                (_, ActionOutcome::AlreadyInState) => (
                    Lvl::Info,
                    format!("{name} ({host}): ya estaba {verb}, no se hizo nada"),
                ),
                (_, ActionOutcome::Failed { message }) => (
                    Lvl::Error,
                    format!("No se pudo dejar {name} ({host}) {verb}: {message}"),
                ),
            };
            entry(
                Cat::Containers,
                level,
                sid,
                "container.action",
                json!({ "server": host, "container": name.as_str(), "action": action.as_str(), "outcome": outcome.as_str() }),
                message,
                Some(name.as_str()),
            )
        }
        E::ContainerGroupDeleted { name, .. } => entry(
            Cat::Config,
            Lvl::Info,
            None,
            "container_group.deleted",
            json!({ "group": name.as_str() }),
            format!("Grupo de contenedores {name} borrado: sus contenedores pasan a Sin grupo"),
            None,
        ),
    })
}

#[cfg(test)]
mod tests {
    use arka_domain::containers::{ContainerId, ContainerName, UnreachableReason};
    use arka_time::Timestamp;

    use super::*;

    fn name() -> ContainerName {
        ContainerName::new("shop-db").unwrap()
    }

    #[test]
    fn messages_of_the_transitions() {
        let server_id = ServerId::new();
        let id = ContainerId::new("a".repeat(64)).unwrap();
        let oom = describe(
            &ContainerEvent::ContainerStateChanged {
                server_id,
                container_id: id.clone(),
                name: name(),
                from: ContainerState::Running,
                to: ContainerState::Exited {
                    code: 137,
                    oom_killed: true,
                },
                occurred_at: Timestamp::now(),
            },
            Some("web-01"),
        )
        .unwrap();
        assert_eq!(
            oom.message,
            "`shop-db` (web-01) se ha detenido: código 137, sin memoria (OOM)"
        );
        assert_eq!(oom.level, ActivityLevel::Error);
        assert_eq!(oom.container.as_deref(), Some("shop-db"));
        let down = describe(
            &ContainerEvent::DockerUnreachable {
                server_id,
                reason: UnreachableReason::new(UnreachableKind::SocketPermission, "x"),
                occurred_at: Timestamp::now(),
            },
            Some("web-01"),
        )
        .unwrap();
        assert_eq!(
            down.message,
            "Docker de web-01 no responde: permiso denegado en el socket"
        );
        let initial = ContainerEvent::ContainerDiscovered {
            server_id,
            container_id: id,
            name: name(),
            image: arka_domain::containers::ImageRef::new("mysql:8.4").unwrap(),
            project: None,
            state: ContainerState::Running,
            health: ContainerHealth::None,
            initial: true,
            occurred_at: Timestamp::now(),
        };
        assert!(describe(&initial, Some("web-01")).is_none());
    }
}
