//! JSON of the Containers context: `containers_json`, `reachability_json`, `selectors_json`
//! and the payload of its events in the outbox. Rehydration goes through the domain
//! constructors, so a stored value that no longer validates is reported as corrupt.

use arka_application::ports::RepoError;
use arka_domain::containers::{
    ActionOutcome, ComposeProject, ComposeService, ContainerAction, ContainerEvent,
    ContainerGroupName, ContainerHealth, ContainerId, ContainerName, ContainerState,
    DockerReachability, ImageRef, MembershipSelector, NamePattern, ObservedContainer, PortProtocol,
    PublishedPort, RestartHistory, UnreachableKind, UnreachableReason,
};
use arka_domain::inventory::MonitoringMode;
use serde::{Deserialize, Serialize};

use crate::persistence::codec::{corrupt, parse, parse_opt_ts, parse_ts, ts, valid};
use crate::persistence::model::appearance::{AppearanceJson, color_from_db, color_to_db};

// --- Values --------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StateJson {
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
    #[serde(default)]
    pub oom: bool,
}

impl From<ContainerState> for StateJson {
    fn from(s: ContainerState) -> Self {
        match s {
            ContainerState::Exited { code, oom_killed } => Self {
                state: "exited".into(),
                code: Some(code),
                oom: oom_killed,
            },
            other => Self {
                state: other.as_str().into(),
                code: None,
                oom: false,
            },
        }
    }
}

impl StateJson {
    pub(crate) fn into_domain(self) -> Result<ContainerState, RepoError> {
        valid(ContainerState::parse(&self.state, self.code, self.oom))
    }
}

pub(crate) fn health_of(raw: &str) -> Result<ContainerHealth, RepoError> {
    valid(ContainerHealth::parse(raw))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PortJson {
    private: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    public: Option<u16>,
    protocol: String,
}

/// One `ObservedContainer`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ContainerJson {
    id: String,
    name: String,
    image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    service: Option<String>,
    state: StateJson,
    health: String,
    #[serde(default)]
    restarts: Vec<String>,
    #[serde(default)]
    in_loop: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restart_count: Option<u32>,
    #[serde(default)]
    ports: Vec<PortJson>,
    changed_at: String,
}

impl From<&ObservedContainer> for ContainerJson {
    fn from(c: &ObservedContainer) -> Self {
        Self {
            id: c.id.to_string(),
            name: c.name.to_string(),
            image: c.image.to_string(),
            project: c.project.as_ref().map(ToString::to_string),
            service: c.service.as_ref().map(ToString::to_string),
            state: c.state.into(),
            health: c.health.as_str().into(),
            restarts: c.restarts.restarts().iter().map(|t| ts(*t)).collect(),
            in_loop: c.restarts.in_loop(),
            started_at: c.started_at.map(ts),
            restart_count: c.restart_count,
            ports: c
                .ports
                .iter()
                .map(|p| PortJson {
                    private: p.private,
                    public: p.public,
                    protocol: p.protocol.as_str().into(),
                })
                .collect(),
            changed_at: ts(c.changed_at),
        }
    }
}

impl ContainerJson {
    pub(crate) fn into_domain(self) -> Result<ObservedContainer, RepoError> {
        Ok(ObservedContainer {
            id: valid(ContainerId::new(&self.id))?,
            name: valid(ContainerName::new(&self.name))?,
            image: valid(ImageRef::new(&self.image))?,
            project: self
                .project
                .map(|p| valid(ComposeProject::new(p)))
                .transpose()?,
            service: self
                .service
                .map(|s| valid(ComposeService::new(s)))
                .transpose()?,
            state: self.state.into_domain()?,
            health: health_of(&self.health)?,
            restarts: RestartHistory::restore(
                self.restarts
                    .iter()
                    .map(|t| parse_ts(t))
                    .collect::<Result<_, _>>()?,
                self.in_loop,
            ),
            started_at: parse_opt_ts(self.started_at.as_deref())?,
            restart_count: self.restart_count,
            ports: self
                .ports
                .into_iter()
                .map(|p| {
                    Ok(PublishedPort {
                        private: p.private,
                        public: p.public,
                        protocol: valid(PortProtocol::parse(&p.protocol))?,
                    })
                })
                .collect::<Result<_, RepoError>>()?,
            changed_at: parse_ts(&self.changed_at)?,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ReasonJson {
    kind: String,
    #[serde(default)]
    detail: String,
}

impl From<&UnreachableReason> for ReasonJson {
    fn from(r: &UnreachableReason) -> Self {
        Self {
            kind: r.kind().as_str().into(),
            detail: r.detail().into(),
        }
    }
}

impl ReasonJson {
    fn into_domain(self) -> Result<UnreachableReason, RepoError> {
        Ok(UnreachableReason::new(
            valid(UnreachableKind::parse(&self.kind))?,
            self.detail,
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum ReachabilityJson {
    Unknown,
    Reachable { engine_version: String },
    Unreachable { since: String, reason: ReasonJson },
}

impl From<&DockerReachability> for ReachabilityJson {
    fn from(r: &DockerReachability) -> Self {
        match r {
            DockerReachability::Unknown => Self::Unknown,
            DockerReachability::Reachable { engine_version } => Self::Reachable {
                engine_version: engine_version.clone(),
            },
            DockerReachability::Unreachable { since, reason } => Self::Unreachable {
                since: ts(*since),
                reason: reason.into(),
            },
        }
    }
}

impl ReachabilityJson {
    pub(crate) fn into_domain(self) -> Result<DockerReachability, RepoError> {
        Ok(match self {
            Self::Unknown => DockerReachability::Unknown,
            Self::Reachable { engine_version } => DockerReachability::Reachable { engine_version },
            Self::Unreachable { since, reason } => DockerReachability::Unreachable {
                since: parse_ts(&since)?,
                reason: reason.into_domain()?,
            },
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum SelectorJson {
    Container {
        server: String,
        name: String,
    },
    ComposeService {
        server: String,
        project: String,
        service: String,
    },
    ComposeProject {
        server: String,
        project: String,
    },
    Pattern {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
    },
}

impl From<&MembershipSelector> for SelectorJson {
    fn from(s: &MembershipSelector) -> Self {
        match s {
            MembershipSelector::Container { server, name } => Self::Container {
                server: server.to_string(),
                name: name.to_string(),
            },
            MembershipSelector::ComposeService {
                server,
                project,
                service,
            } => Self::ComposeService {
                server: server.to_string(),
                project: project.to_string(),
                service: service.to_string(),
            },
            MembershipSelector::ComposeProject { server, project } => Self::ComposeProject {
                server: server.to_string(),
                project: project.to_string(),
            },
            MembershipSelector::Pattern {
                server,
                name,
                image,
            } => Self::Pattern {
                server: server.map(|s| s.to_string()),
                name: name.as_ref().map(ToString::to_string),
                image: image.as_ref().map(ToString::to_string),
            },
        }
    }
}

impl SelectorJson {
    pub(crate) fn into_domain(self) -> Result<MembershipSelector, RepoError> {
        Ok(match self {
            Self::Container { server, name } => MembershipSelector::Container {
                server: parse(&server)?,
                name: valid(ContainerName::new(name))?,
            },
            Self::ComposeService {
                server,
                project,
                service,
            } => MembershipSelector::ComposeService {
                server: parse(&server)?,
                project: valid(ComposeProject::new(project))?,
                service: valid(ComposeService::new(service))?,
            },
            Self::ComposeProject { server, project } => MembershipSelector::ComposeProject {
                server: parse(&server)?,
                project: valid(ComposeProject::new(project))?,
            },
            Self::Pattern {
                server,
                name,
                image,
            } => valid(MembershipSelector::pattern(
                server.as_deref().map(parse).transpose()?,
                name.map(|n| valid(NamePattern::new(n))).transpose()?,
                image.map(|i| valid(NamePattern::new(i))).transpose()?,
            ))?,
        })
    }
}

// --- Events ----------------------------------------------------------------------------------

/// Every container event (`kind` = its name).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub(crate) enum ContainerEventJson {
    ContainerDiscovered {
        server_id: String,
        container_id: String,
        name: String,
        image: String,
        #[serde(default)]
        project: Option<String>,
        state: StateJson,
        health: String,
        #[serde(default)]
        initial: bool,
        occurred_at: String,
    },
    ContainerRecreated {
        server_id: String,
        previous_id: String,
        container_id: String,
        name: String,
        image: String,
        occurred_at: String,
    },
    ContainerStateChanged {
        server_id: String,
        container_id: String,
        name: String,
        from: StateJson,
        to: StateJson,
        occurred_at: String,
    },
    ContainerHealthChanged {
        server_id: String,
        container_id: String,
        name: String,
        from: String,
        to: String,
        occurred_at: String,
    },
    ContainerRestartLoopDetected {
        server_id: String,
        container_id: String,
        name: String,
        restarts: u32,
        occurred_at: String,
    },
    ContainerVanished {
        server_id: String,
        container_id: String,
        name: String,
        occurred_at: String,
    },
    DockerUnreachable {
        server_id: String,
        reason: ReasonJson,
        occurred_at: String,
    },
    DockerReachable {
        server_id: String,
        engine_version: String,
        #[serde(default)]
        recovered: bool,
        occurred_at: String,
    },
    ContainerInventoryObserved {
        server_id: String,
        containers: u32,
        running: u32,
        occurred_at: String,
    },
    ContainerMonitoringChanged {
        server_id: String,
        from: String,
        to: String,
        occurred_at: String,
    },
    ContainerGroupCreated {
        group_id: String,
        name: String,
        color: String,
        occurred_at: String,
    },
    ContainerGroupRenamed {
        group_id: String,
        previous: String,
        name: String,
        occurred_at: String,
    },
    ContainerGroupAppearanceChanged {
        group_id: String,
        previous: AppearanceJson,
        appearance: AppearanceJson,
        occurred_at: String,
    },
    ContainerGroupsReordered {
        order: Vec<String>,
        occurred_at: String,
    },
    ContainerGroupSelectorsChanged {
        group_id: String,
        name: String,
        selectors: u32,
        occurred_at: String,
    },
    ContainerActionPerformed {
        server_id: String,
        container_id: String,
        name: String,
        action: String,
        outcome: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        occurred_at: String,
    },
    ContainerGroupDeleted {
        group_id: String,
        name: String,
        occurred_at: String,
    },
}

#[allow(clippy::too_many_lines)]
impl From<&ContainerEvent> for ContainerEventJson {
    fn from(e: &ContainerEvent) -> Self {
        use ContainerEvent as E;
        match e {
            E::ContainerDiscovered {
                server_id,
                container_id,
                name,
                image,
                project,
                state,
                health,
                initial,
                occurred_at,
            } => Self::ContainerDiscovered {
                server_id: server_id.to_string(),
                container_id: container_id.to_string(),
                name: name.to_string(),
                image: image.to_string(),
                project: project.as_ref().map(ToString::to_string),
                state: (*state).into(),
                health: health.as_str().into(),
                initial: *initial,
                occurred_at: ts(*occurred_at),
            },
            E::ContainerRecreated {
                server_id,
                previous_id,
                container_id,
                name,
                image,
                occurred_at,
            } => Self::ContainerRecreated {
                server_id: server_id.to_string(),
                previous_id: previous_id.to_string(),
                container_id: container_id.to_string(),
                name: name.to_string(),
                image: image.to_string(),
                occurred_at: ts(*occurred_at),
            },
            E::ContainerStateChanged {
                server_id,
                container_id,
                name,
                from,
                to,
                occurred_at,
            } => Self::ContainerStateChanged {
                server_id: server_id.to_string(),
                container_id: container_id.to_string(),
                name: name.to_string(),
                from: (*from).into(),
                to: (*to).into(),
                occurred_at: ts(*occurred_at),
            },
            E::ContainerHealthChanged {
                server_id,
                container_id,
                name,
                from,
                to,
                occurred_at,
            } => Self::ContainerHealthChanged {
                server_id: server_id.to_string(),
                container_id: container_id.to_string(),
                name: name.to_string(),
                from: from.as_str().into(),
                to: to.as_str().into(),
                occurred_at: ts(*occurred_at),
            },
            E::ContainerRestartLoopDetected {
                server_id,
                container_id,
                name,
                restarts,
                occurred_at,
            } => Self::ContainerRestartLoopDetected {
                server_id: server_id.to_string(),
                container_id: container_id.to_string(),
                name: name.to_string(),
                restarts: *restarts,
                occurred_at: ts(*occurred_at),
            },
            E::ContainerVanished {
                server_id,
                container_id,
                name,
                occurred_at,
            } => Self::ContainerVanished {
                server_id: server_id.to_string(),
                container_id: container_id.to_string(),
                name: name.to_string(),
                occurred_at: ts(*occurred_at),
            },
            E::DockerUnreachable {
                server_id,
                reason,
                occurred_at,
            } => Self::DockerUnreachable {
                server_id: server_id.to_string(),
                reason: reason.into(),
                occurred_at: ts(*occurred_at),
            },
            E::DockerReachable {
                server_id,
                engine_version,
                recovered,
                occurred_at,
            } => Self::DockerReachable {
                server_id: server_id.to_string(),
                engine_version: engine_version.clone(),
                recovered: *recovered,
                occurred_at: ts(*occurred_at),
            },
            E::ContainerInventoryObserved {
                server_id,
                containers,
                running,
                occurred_at,
            } => Self::ContainerInventoryObserved {
                server_id: server_id.to_string(),
                containers: *containers,
                running: *running,
                occurred_at: ts(*occurred_at),
            },
            E::ContainerMonitoringChanged {
                server_id,
                from,
                to,
                occurred_at,
            } => Self::ContainerMonitoringChanged {
                server_id: server_id.to_string(),
                from: from.as_str().into(),
                to: to.as_str().into(),
                occurred_at: ts(*occurred_at),
            },
            E::ContainerGroupCreated {
                group_id,
                name,
                color,
                occurred_at,
            } => Self::ContainerGroupCreated {
                group_id: group_id.to_string(),
                name: name.to_string(),
                color: color_to_db(Some(*color)).unwrap_or_default(),
                occurred_at: ts(*occurred_at),
            },
            E::ContainerGroupRenamed {
                group_id,
                previous,
                name,
                occurred_at,
            } => Self::ContainerGroupRenamed {
                group_id: group_id.to_string(),
                previous: previous.to_string(),
                name: name.to_string(),
                occurred_at: ts(*occurred_at),
            },
            E::ContainerGroupAppearanceChanged {
                group_id,
                previous,
                appearance,
                occurred_at,
            } => Self::ContainerGroupAppearanceChanged {
                group_id: group_id.to_string(),
                previous: previous.into(),
                appearance: appearance.into(),
                occurred_at: ts(*occurred_at),
            },
            E::ContainerGroupsReordered { order, occurred_at } => Self::ContainerGroupsReordered {
                order: order.iter().map(ToString::to_string).collect(),
                occurred_at: ts(*occurred_at),
            },
            E::ContainerGroupSelectorsChanged {
                group_id,
                name,
                selectors,
                occurred_at,
            } => Self::ContainerGroupSelectorsChanged {
                group_id: group_id.to_string(),
                name: name.to_string(),
                selectors: *selectors,
                occurred_at: ts(*occurred_at),
            },
            E::ContainerActionPerformed {
                server_id,
                container_id,
                name,
                action,
                outcome,
                occurred_at,
            } => Self::ContainerActionPerformed {
                server_id: server_id.to_string(),
                container_id: container_id.to_string(),
                name: name.to_string(),
                action: action.as_str().into(),
                outcome: outcome.as_str().into(),
                message: match outcome {
                    ActionOutcome::Failed { message } => Some(message.clone()),
                    _ => None,
                },
                occurred_at: ts(*occurred_at),
            },
            E::ContainerGroupDeleted {
                group_id,
                name,
                occurred_at,
            } => Self::ContainerGroupDeleted {
                group_id: group_id.to_string(),
                name: name.to_string(),
                occurred_at: ts(*occurred_at),
            },
        }
    }
}

fn mode(raw: &str) -> Result<MonitoringMode, RepoError> {
    valid(MonitoringMode::parse(raw))
}

fn name(raw: String) -> Result<ContainerName, RepoError> {
    valid(ContainerName::new(raw))
}

fn id(raw: &str) -> Result<ContainerId, RepoError> {
    valid(ContainerId::new(raw))
}

fn group_name(raw: String) -> Result<ContainerGroupName, RepoError> {
    valid(ContainerGroupName::new(raw))
}

impl ContainerEventJson {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn into_domain(self) -> Result<ContainerEvent, RepoError> {
        use ContainerEvent as E;
        let at = |raw: &str| parse_ts(raw);
        Ok(match self {
            Self::ContainerDiscovered {
                server_id,
                container_id,
                name: n,
                image,
                project,
                state,
                health,
                initial,
                occurred_at,
            } => E::ContainerDiscovered {
                server_id: parse(&server_id)?,
                container_id: id(&container_id)?,
                name: name(n)?,
                image: valid(ImageRef::new(image))?,
                project: project.map(|p| valid(ComposeProject::new(p))).transpose()?,
                state: state.into_domain()?,
                health: health_of(&health)?,
                initial,
                occurred_at: at(&occurred_at)?,
            },
            Self::ContainerRecreated {
                server_id,
                previous_id,
                container_id,
                name: n,
                image,
                occurred_at,
            } => E::ContainerRecreated {
                server_id: parse(&server_id)?,
                previous_id: id(&previous_id)?,
                container_id: id(&container_id)?,
                name: name(n)?,
                image: valid(ImageRef::new(image))?,
                occurred_at: at(&occurred_at)?,
            },
            Self::ContainerStateChanged {
                server_id,
                container_id,
                name: n,
                from,
                to,
                occurred_at,
            } => E::ContainerStateChanged {
                server_id: parse(&server_id)?,
                container_id: id(&container_id)?,
                name: name(n)?,
                from: from.into_domain()?,
                to: to.into_domain()?,
                occurred_at: at(&occurred_at)?,
            },
            Self::ContainerHealthChanged {
                server_id,
                container_id,
                name: n,
                from,
                to,
                occurred_at,
            } => E::ContainerHealthChanged {
                server_id: parse(&server_id)?,
                container_id: id(&container_id)?,
                name: name(n)?,
                from: health_of(&from)?,
                to: health_of(&to)?,
                occurred_at: at(&occurred_at)?,
            },
            Self::ContainerRestartLoopDetected {
                server_id,
                container_id,
                name: n,
                restarts,
                occurred_at,
            } => E::ContainerRestartLoopDetected {
                server_id: parse(&server_id)?,
                container_id: id(&container_id)?,
                name: name(n)?,
                restarts,
                occurred_at: at(&occurred_at)?,
            },
            Self::ContainerVanished {
                server_id,
                container_id,
                name: n,
                occurred_at,
            } => E::ContainerVanished {
                server_id: parse(&server_id)?,
                container_id: id(&container_id)?,
                name: name(n)?,
                occurred_at: at(&occurred_at)?,
            },
            Self::DockerUnreachable {
                server_id,
                reason,
                occurred_at,
            } => E::DockerUnreachable {
                server_id: parse(&server_id)?,
                reason: reason.into_domain()?,
                occurred_at: at(&occurred_at)?,
            },
            Self::DockerReachable {
                server_id,
                engine_version,
                recovered,
                occurred_at,
            } => E::DockerReachable {
                server_id: parse(&server_id)?,
                engine_version,
                recovered,
                occurred_at: at(&occurred_at)?,
            },
            Self::ContainerInventoryObserved {
                server_id,
                containers,
                running,
                occurred_at,
            } => E::ContainerInventoryObserved {
                server_id: parse(&server_id)?,
                containers,
                running,
                occurred_at: at(&occurred_at)?,
            },
            Self::ContainerMonitoringChanged {
                server_id,
                from,
                to,
                occurred_at,
            } => E::ContainerMonitoringChanged {
                server_id: parse(&server_id)?,
                from: mode(&from)?,
                to: mode(&to)?,
                occurred_at: at(&occurred_at)?,
            },
            Self::ContainerGroupCreated {
                group_id,
                name: n,
                color,
                occurred_at,
            } => E::ContainerGroupCreated {
                group_id: parse(&group_id)?,
                name: group_name(n)?,
                color: color_from_db(Some(&color))?
                    .ok_or_else(|| corrupt("group without colour"))?,
                occurred_at: at(&occurred_at)?,
            },
            Self::ContainerGroupRenamed {
                group_id,
                previous,
                name: n,
                occurred_at,
            } => E::ContainerGroupRenamed {
                group_id: parse(&group_id)?,
                previous: group_name(previous)?,
                name: group_name(n)?,
                occurred_at: at(&occurred_at)?,
            },
            Self::ContainerGroupAppearanceChanged {
                group_id,
                previous,
                appearance,
                occurred_at,
            } => E::ContainerGroupAppearanceChanged {
                group_id: parse(&group_id)?,
                previous: previous.into_domain()?,
                appearance: appearance.into_domain()?,
                occurred_at: at(&occurred_at)?,
            },
            Self::ContainerGroupsReordered { order, occurred_at } => E::ContainerGroupsReordered {
                order: order.iter().map(|g| parse(g)).collect::<Result<_, _>>()?,
                occurred_at: at(&occurred_at)?,
            },
            Self::ContainerGroupSelectorsChanged {
                group_id,
                name: n,
                selectors,
                occurred_at,
            } => E::ContainerGroupSelectorsChanged {
                group_id: parse(&group_id)?,
                name: group_name(n)?,
                selectors,
                occurred_at: at(&occurred_at)?,
            },
            Self::ContainerActionPerformed {
                server_id,
                container_id,
                name: n,
                action,
                outcome,
                message,
                occurred_at,
            } => E::ContainerActionPerformed {
                server_id: parse(&server_id)?,
                container_id: id(&container_id)?,
                name: name(n)?,
                action: valid(ContainerAction::parse(&action))?,
                outcome: match outcome.as_str() {
                    "done" => ActionOutcome::Done,
                    "already_in_state" => ActionOutcome::AlreadyInState,
                    "failed" => ActionOutcome::Failed {
                        message: message.unwrap_or_default(),
                    },
                    other => return Err(corrupt(format!("unknown action outcome '{other}'"))),
                },
                occurred_at: at(&occurred_at)?,
            },
            Self::ContainerGroupDeleted {
                group_id,
                name: n,
                occurred_at,
            } => E::ContainerGroupDeleted {
                group_id: parse(&group_id)?,
                name: group_name(n)?,
                occurred_at: at(&occurred_at)?,
            },
        })
    }
}
