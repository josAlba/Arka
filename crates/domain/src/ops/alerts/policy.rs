//! `AlertPolicy` (SDD §10.10): which domain events open an alert, which resolve one, and the
//! ones that need time to pass (a server `Offline` for more than 5 minutes, copies pending
//! for more than 3 days). Pure: no I/O and no clock — the caller passes the time to
//! [`AlertPolicy::tick`] and the names it already knows in [`EventFacts`]. It only keeps the
//! state the decisions need (since when a server is offline, the problems of a container).
//!
//! The policy emits [`AlertSignal`]s; grouping (an `Open` of an alert that is already open is
//! a repetition) is the job of whoever applies them to the [`super::Alert`]s.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, TimeDelta, Utc};

use super::{AlertKind, AlertParams, AlertSubject, Severity};
use crate::DomainEvent;
use crate::containers::{ContainerEvent, ContainerHealth, ContainerState};
use crate::inventory::{MonitoringMode, ServerHealth};
use crate::ops::space::{SpaceEvent, SpaceLevel, SpaceSubject};
use crate::restore::RestoreEvent;
use crate::shared::{DestinationId, PlanId, ServerId, VersionId};

/// Error code of a run blocked by a changed SSH host key or TLS certificate.
pub const HOST_KEY_MISMATCH: &str = "HostKeyMismatch";

/// What the policy wants done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlertSignal {
    /// Open an alert, or repeat it if one of this kind and subject is open.
    Open {
        kind: AlertKind,
        severity: Severity,
        subject: AlertSubject,
        params: AlertParams,
        at: DateTime<Utc>,
    },
    /// Resolve the open alert of this kind and subject, if any.
    Resolve {
        kind: AlertKind,
        subject: AlertSubject,
        at: DateTime<Utc>,
    },
    /// Resolve every open alert of a server (it was removed).
    ResolveServer { server: ServerId, at: DateTime<Utc> },
}

impl AlertSignal {
    #[must_use]
    pub const fn at(&self) -> DateTime<Utc> {
        match self {
            Self::Open { at, .. } | Self::Resolve { at, .. } | Self::ResolveServer { at, .. } => {
                *at
            }
        }
    }
}

/// What the caller knows about the ids of an event (names are kept in the alert).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventFacts {
    pub server_name: Option<String>,
    pub plan_name: Option<String>,
    /// The server of a container event monitors its containers with `Always`.
    pub containers_always: bool,
}

/// What is known of a container (by name) to decide whether it has a problem.
#[derive(Debug, Clone, Default)]
struct ContainerTrack {
    server_name: String,
    stopped: Option<(&'static str, i32)>,
    unhealthy: bool,
    loop_at: Option<DateTime<Utc>>,
    restarts: u32,
    /// The problem currently signalled (`None`: no open alert).
    open: Option<&'static str>,
}

/// See the module docs.
#[derive(Debug, Clone, Default)]
pub struct AlertPolicy {
    /// Servers `Offline`: since when, and their name.
    offline: BTreeMap<ServerId, (DateTime<Utc>, String)>,
    /// Servers whose `ServerDown` is open.
    down: BTreeSet<ServerId>,
    /// Plans whose run in flight exceeded the retention quota.
    quota_in_run: BTreeSet<PlanId>,
    containers: BTreeMap<(ServerId, String), ContainerTrack>,
    /// Servers whose Docker is unreachable (an open alert).
    docker_down: BTreeSet<ServerId>,
    /// Copies `Pending` per destination (wave 2B feeds it): since when.
    pending: BTreeMap<DestinationId, BTreeMap<VersionId, DateTime<Utc>>>,
    /// Destinations whose `CopiesPending` is open, with the count it was opened with.
    pending_open: BTreeMap<DestinationId, usize>,
}

impl AlertPolicy {
    /// A server `Offline` for longer than this is down.
    pub const SERVER_DOWN_AFTER: TimeDelta = TimeDelta::minutes(5);
    /// A copy `Pending` for longer than this needs attention.
    pub const PENDING_TOO_LONG: TimeDelta = TimeDelta::days(3);
    /// A restart loop counts as a problem this long after it was detected.
    pub const RESTART_LOOP_WINDOW: TimeDelta = TimeDelta::minutes(10);

    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// At start-up: a server that is `Offline` (and whether its alert is already open).
    pub fn seed_offline(
        &mut self,
        server: ServerId,
        name: String,
        since: DateTime<Utc>,
        already_open: bool,
    ) {
        self.offline.insert(server, (since, name));
        if already_open {
            self.down.insert(server);
        }
    }

    /// Wave 2B: a copy of `version` to `destination` is pending since `since`.
    pub fn copy_pending(
        &mut self,
        destination: DestinationId,
        version: VersionId,
        since: DateTime<Utc>,
    ) {
        self.pending
            .entry(destination)
            .or_default()
            .entry(version)
            .or_insert(since);
    }

    /// Wave 2B: the copy was delivered (or will never be): its alert may resolve.
    pub fn copy_settled(
        &mut self,
        destination: DestinationId,
        version: VersionId,
        now: DateTime<Utc>,
    ) -> Vec<AlertSignal> {
        if let Some(versions) = self.pending.get_mut(&destination) {
            versions.remove(&version);
        }
        self.pending_signals(now)
    }

    /// What became due with the time: servers down, copies pending too long, restart loops
    /// that calmed down.
    pub fn tick(&mut self, now: DateTime<Utc>) -> Vec<AlertSignal> {
        let mut out = Vec::new();
        for (server, (since, name)) in &self.offline {
            if now - *since >= Self::SERVER_DOWN_AFTER && self.down.insert(*server) {
                out.push(AlertSignal::Open {
                    kind: AlertKind::ServerDown,
                    severity: Severity::Critical,
                    subject: AlertSubject::Server(*server),
                    params: params([
                        ("serverName", name.clone()),
                        ("serverId", server.to_string()),
                        ("since", since.to_rfc3339()),
                    ]),
                    at: now,
                });
            }
        }
        out.extend(self.pending_signals(now));
        let keys: Vec<_> = self.containers.keys().cloned().collect();
        for key in keys {
            out.extend(self.container_signal(&key, now, false));
        }
        out
    }

    fn pending_signals(&mut self, now: DateTime<Utc>) -> Vec<AlertSignal> {
        let mut out = Vec::new();
        let destinations: BTreeSet<DestinationId> = self
            .pending
            .keys()
            .chain(self.pending_open.keys())
            .copied()
            .collect();
        for destination in destinations {
            let overdue: Vec<DateTime<Utc>> = self
                .pending
                .get(&destination)
                .map(|v| {
                    v.values()
                        .copied()
                        .filter(|since| now - *since >= Self::PENDING_TOO_LONG)
                        .collect()
                })
                .unwrap_or_default();
            let subject = AlertSubject::Destination(destination);
            match (overdue.len(), self.pending_open.get(&destination).copied()) {
                (0, Some(_)) => {
                    self.pending_open.remove(&destination);
                    out.push(AlertSignal::Resolve {
                        kind: AlertKind::CopiesPending,
                        subject,
                        at: now,
                    });
                }
                (n, open) if n > 0 && open != Some(n) => {
                    self.pending_open.insert(destination, n);
                    let oldest = overdue.iter().min().copied().unwrap_or(now);
                    out.push(AlertSignal::Open {
                        kind: AlertKind::CopiesPending,
                        severity: Severity::Warning,
                        subject,
                        params: params([("count", n.to_string()), ("since", oldest.to_rfc3339())]),
                        at: now,
                    });
                }
                _ => {}
            }
        }
        out
    }

    /// The signals of a domain event.
    #[allow(clippy::too_many_lines)]
    pub fn on_event(&mut self, event: &DomainEvent, facts: &EventFacts) -> Vec<AlertSignal> {
        use DomainEvent as E;
        let server_name = facts.server_name.clone().unwrap_or_default();
        let plan_name = facts.plan_name.clone().unwrap_or_default();
        match event {
            E::RunStarted {
                plan_id, attempt, ..
            } if *attempt <= 1 => {
                self.quota_in_run.remove(plan_id);
                Vec::new()
            }
            E::RunFailed {
                run_id,
                plan_id,
                server_id,
                error,
                occurred_at,
            } => {
                self.quota_in_run.remove(plan_id);
                if error.code().as_str() == HOST_KEY_MISMATCH {
                    vec![AlertSignal::Open {
                        kind: AlertKind::HostKeyChanged,
                        severity: Severity::Critical,
                        subject: AlertSubject::Server(*server_id),
                        params: params([
                            ("serverName", server_name),
                            ("serverId", server_id.to_string()),
                            ("runId", run_id.to_string()),
                            ("message", error.message().to_owned()),
                        ]),
                        at: *occurred_at,
                    }]
                } else {
                    vec![AlertSignal::Open {
                        kind: AlertKind::RunFailed,
                        severity: Severity::Critical,
                        subject: AlertSubject::Plan {
                            plan: *plan_id,
                            server: *server_id,
                        },
                        params: params([
                            ("planName", plan_name),
                            ("serverName", server_name),
                            ("planId", plan_id.to_string()),
                            ("serverId", server_id.to_string()),
                            ("runId", run_id.to_string()),
                            ("code", error.code().as_str().to_owned()),
                            ("message", error.message().to_owned()),
                        ]),
                        at: *occurred_at,
                    }]
                }
            }
            E::RunSucceeded {
                plan_id,
                server_id,
                occurred_at,
                ..
            } => {
                let plan = AlertSubject::Plan {
                    plan: *plan_id,
                    server: *server_id,
                };
                let mut out = vec![
                    AlertSignal::Resolve {
                        kind: AlertKind::RunFailed,
                        subject: plan.clone(),
                        at: *occurred_at,
                    },
                    // The server was reached with its key: a changed key was confirmed.
                    AlertSignal::Resolve {
                        kind: AlertKind::HostKeyChanged,
                        subject: AlertSubject::Server(*server_id),
                        at: *occurred_at,
                    },
                ];
                if !self.quota_in_run.remove(plan_id) {
                    out.push(AlertSignal::Resolve {
                        kind: AlertKind::RetentionQuota,
                        subject: plan,
                        at: *occurred_at,
                    });
                }
                out
            }
            E::RetentionQuotaExceeded {
                plan_id,
                server_id,
                kept_size,
                limit,
                occurred_at,
            } => {
                self.quota_in_run.insert(*plan_id);
                vec![AlertSignal::Open {
                    kind: AlertKind::RetentionQuota,
                    severity: Severity::Warning,
                    subject: AlertSubject::Plan {
                        plan: *plan_id,
                        server: *server_id,
                    },
                    params: params([
                        ("planName", plan_name),
                        ("serverName", server_name),
                        ("planId", plan_id.to_string()),
                        ("serverId", server_id.to_string()),
                        ("kept", kept_size.bytes().to_string()),
                        ("limit", limit.bytes().to_string()),
                    ]),
                    at: *occurred_at,
                }]
            }
            E::PlanDeleted {
                plan_id,
                server_id,
                occurred_at,
            } => {
                let plan = AlertSubject::Plan {
                    plan: *plan_id,
                    server: *server_id,
                };
                [AlertKind::RunFailed, AlertKind::RetentionQuota]
                    .into_iter()
                    .map(|kind| AlertSignal::Resolve {
                        kind,
                        subject: plan.clone(),
                        at: *occurred_at,
                    })
                    .collect()
            }
            E::ServerHealthChanged {
                server_id,
                current,
                occurred_at,
                ..
            } => match current {
                ServerHealth::Offline => {
                    self.offline
                        .entry(*server_id)
                        .or_insert((*occurred_at, server_name));
                    Vec::new()
                }
                ServerHealth::Online | ServerHealth::Degraded => {
                    self.offline.remove(server_id);
                    if self.down.remove(server_id) {
                        vec![AlertSignal::Resolve {
                            kind: AlertKind::ServerDown,
                            subject: AlertSubject::Server(*server_id),
                            at: *occurred_at,
                        }]
                    } else {
                        Vec::new()
                    }
                }
                ServerHealth::Unknown => {
                    self.offline.remove(server_id);
                    Vec::new()
                }
            },
            // A confirmed host key (TrustHostKey) or an edited access.
            E::ServerUpdated {
                server_id,
                occurred_at,
                ..
            } => vec![AlertSignal::Resolve {
                kind: AlertKind::HostKeyChanged,
                subject: AlertSubject::Server(*server_id),
                at: *occurred_at,
            }],
            E::ServerRemoved {
                server_id,
                occurred_at,
            } => {
                self.offline.remove(server_id);
                self.down.remove(server_id);
                self.docker_down.remove(server_id);
                self.containers.retain(|(s, _), _| s != server_id);
                vec![AlertSignal::ResolveServer {
                    server: *server_id,
                    at: *occurred_at,
                }]
            }
            E::VersionCorruptDetected {
                version_id,
                plan_id,
                occurred_at,
            }
            | E::VersionMissingDetected {
                version_id,
                plan_id,
                occurred_at,
            } => {
                let corrupt = matches!(event, E::VersionCorruptDetected { .. });
                vec![AlertSignal::Open {
                    kind: AlertKind::VersionDamaged,
                    severity: if corrupt {
                        Severity::Critical
                    } else {
                        Severity::Warning
                    },
                    subject: AlertSubject::Version {
                        version: *version_id,
                        plan: *plan_id,
                    },
                    params: params([
                        ("planName", plan_name),
                        ("planId", plan_id.to_string()),
                        ("versionId", version_id.to_string()),
                        (
                            "state",
                            if corrupt { "corrupt" } else { "missing" }.to_owned(),
                        ),
                    ]),
                    at: *occurred_at,
                }]
            }
            E::VersionVerified {
                version_id,
                plan_id,
                occurred_at,
            }
            | E::VersionDeleted {
                version_id,
                plan_id,
                occurred_at,
                ..
            } => vec![AlertSignal::Resolve {
                kind: AlertKind::VersionDamaged,
                subject: AlertSubject::Version {
                    version: *version_id,
                    plan: *plan_id,
                },
                at: *occurred_at,
            }],
            E::Restore(RestoreEvent::RestoreFailed {
                restore_id,
                error,
                occurred_at,
            }) => vec![AlertSignal::Open {
                kind: AlertKind::RestoreFailed,
                severity: Severity::Critical,
                subject: AlertSubject::Restore(*restore_id),
                params: params([
                    ("restoreId", restore_id.to_string()),
                    (
                        "message",
                        error
                            .as_ref()
                            .map(|e| e.message().to_owned())
                            .unwrap_or_default(),
                    ),
                ]),
                at: *occurred_at,
            }],
            E::Restore(RestoreEvent::RestorePartiallySucceeded {
                restore_id,
                succeeded,
                failed,
                occurred_at,
            }) => vec![AlertSignal::Open {
                kind: AlertKind::RestoreFailed,
                severity: Severity::Warning,
                subject: AlertSubject::Restore(*restore_id),
                params: params([
                    ("restoreId", restore_id.to_string()),
                    ("partial", "true".to_owned()),
                    ("succeeded", succeeded.to_string()),
                    ("failed", failed.to_string()),
                ]),
                at: *occurred_at,
            }],
            E::Space(SpaceEvent::SpaceLevelChanged {
                subject,
                path,
                to,
                free,
                total,
                shortfall,
                occurred_at,
                ..
            }) => {
                let alert = AlertSubject::Space {
                    subject: *subject,
                    path: path.clone(),
                };
                if to.is_alarm() {
                    let mut p = params([
                        ("subjectKind", subject.kind().as_str().to_owned()),
                        ("subjectId", subject.key()),
                        ("path", path.to_string()),
                        ("level", to.as_str().to_owned()),
                    ]);
                    if let SpaceSubject::Server(id) = subject {
                        p.insert("serverId".into(), id.to_string());
                        p.insert("serverName".into(), server_name);
                    }
                    if let Some(free) = free {
                        p.insert("free".into(), free.bytes().to_string());
                    }
                    if let Some(total) = total {
                        p.insert("total".into(), total.bytes().to_string());
                    }
                    if let Some(s) = shortfall {
                        p.insert("needed".into(), s.needed.bytes().to_string());
                        p.insert("shortfallPlan".into(), s.plan_name.clone());
                    }
                    vec![AlertSignal::Open {
                        kind: AlertKind::LowSpace,
                        severity: if *to == SpaceLevel::Critical {
                            Severity::Critical
                        } else {
                            Severity::Warning
                        },
                        subject: alert,
                        params: p,
                        at: *occurred_at,
                    }]
                } else {
                    vec![AlertSignal::Resolve {
                        kind: AlertKind::LowSpace,
                        subject: alert,
                        at: *occurred_at,
                    }]
                }
            }
            E::Containers(event) => self.on_container(event, facts),
            _ => Vec::new(),
        }
    }

    fn on_container(&mut self, event: &ContainerEvent, facts: &EventFacts) -> Vec<AlertSignal> {
        use ContainerEvent as C;
        let server_name = facts.server_name.clone().unwrap_or_default();
        if let C::ContainerMonitoringChanged {
            server_id,
            to,
            occurred_at,
            ..
        } = event
        {
            if *to == MonitoringMode::Always {
                return Vec::new();
            }
            // Without `Always` the centre does not watch the containers of this server.
            let mut out = Vec::new();
            let keys: Vec<_> = self
                .containers
                .keys()
                .filter(|(s, _)| s == server_id)
                .cloned()
                .collect();
            for key in keys {
                if let Some(track) = self.containers.remove(&key)
                    && track.open.is_some()
                {
                    out.push(AlertSignal::Resolve {
                        kind: AlertKind::ContainerProblem,
                        subject: AlertSubject::Container {
                            server: key.0,
                            name: key.1,
                        },
                        at: *occurred_at,
                    });
                }
            }
            if self.docker_down.remove(server_id) {
                out.push(AlertSignal::Resolve {
                    kind: AlertKind::ContainerProblem,
                    subject: AlertSubject::Server(*server_id),
                    at: *occurred_at,
                });
            }
            return out;
        }
        if !facts.containers_always {
            return Vec::new();
        }
        let at = event.occurred_at();
        let mut track = |server: ServerId, name: &str| {
            let t = self
                .containers
                .entry((server, name.to_owned()))
                .or_default();
            t.server_name.clone_from(&server_name);
            (server, name.to_owned())
        };
        let key = match event {
            C::ContainerDiscovered {
                server_id,
                name,
                state,
                health,
                ..
            } => {
                let key = track(*server_id, name.as_str());
                if let Some(t) = self.containers.get_mut(&key) {
                    t.stopped = stopped(*state);
                    t.unhealthy = *health == ContainerHealth::Unhealthy;
                }
                key
            }
            C::ContainerRecreated {
                server_id, name, ..
            } => {
                let key = track(*server_id, name.as_str());
                if let Some(t) = self.containers.get_mut(&key) {
                    t.stopped = None;
                    t.unhealthy = false;
                }
                key
            }
            C::ContainerStateChanged {
                server_id,
                name,
                to,
                ..
            } => {
                let key = track(*server_id, name.as_str());
                if let Some(t) = self.containers.get_mut(&key) {
                    t.stopped = stopped(*to);
                }
                key
            }
            C::ContainerHealthChanged {
                server_id,
                name,
                to,
                ..
            } => {
                let key = track(*server_id, name.as_str());
                if let Some(t) = self.containers.get_mut(&key) {
                    t.unhealthy = *to == ContainerHealth::Unhealthy;
                }
                key
            }
            C::ContainerRestartLoopDetected {
                server_id,
                name,
                restarts,
                ..
            } => {
                let key = track(*server_id, name.as_str());
                if let Some(t) = self.containers.get_mut(&key) {
                    t.loop_at = Some(at);
                    t.restarts = *restarts;
                }
                return self.container_signal(&key, at, true);
            }
            C::ContainerVanished {
                server_id, name, ..
            } => {
                let key = (*server_id, name.as_str().to_owned());
                return match self.containers.remove(&key) {
                    Some(t) if t.open.is_some() => vec![AlertSignal::Resolve {
                        kind: AlertKind::ContainerProblem,
                        subject: AlertSubject::Container {
                            server: key.0,
                            name: key.1,
                        },
                        at,
                    }],
                    _ => Vec::new(),
                };
            }
            C::DockerUnreachable {
                server_id, reason, ..
            } => {
                self.docker_down.insert(*server_id);
                return vec![AlertSignal::Open {
                    kind: AlertKind::ContainerProblem,
                    severity: Severity::Warning,
                    subject: AlertSubject::Server(*server_id),
                    params: params([
                        ("serverName", server_name),
                        ("serverId", server_id.to_string()),
                        ("problem", "dockerUnreachable".to_owned()),
                        ("reason", reason.kind().as_str().to_owned()),
                        ("detail", reason.detail().to_owned()),
                    ]),
                    at,
                }];
            }
            C::DockerReachable { server_id, .. } => {
                return if self.docker_down.remove(server_id) {
                    vec![AlertSignal::Resolve {
                        kind: AlertKind::ContainerProblem,
                        subject: AlertSubject::Server(*server_id),
                        at,
                    }]
                } else {
                    Vec::new()
                };
            }
            _ => return Vec::new(),
        };
        self.container_signal(&key, at, false)
    }

    /// Opens, updates or resolves the alert of a container from what is known of it.
    fn container_signal(
        &mut self,
        key: &(ServerId, String),
        now: DateTime<Utc>,
        new_loop: bool,
    ) -> Vec<AlertSignal> {
        let Some(t) = self.containers.get_mut(key) else {
            return Vec::new();
        };
        let looping = t
            .loop_at
            .is_some_and(|at| now - at < Self::RESTART_LOOP_WINDOW);
        if !looping {
            t.loop_at = None;
        }
        let problem: Option<&'static str> = match (t.stopped, t.unhealthy, looping) {
            (Some((kind, _)), _, _) => Some(kind),
            (None, true, _) => Some("unhealthy"),
            (None, false, true) => Some("restartLoop"),
            (None, false, false) => None,
        };
        let subject = AlertSubject::Container {
            server: key.0,
            name: key.1.clone(),
        };
        match problem {
            Some(p) if t.open != Some(p) || (new_loop && p == "restartLoop") => {
                t.open = Some(p);
                let mut values = params([
                    ("serverName", t.server_name.clone()),
                    ("serverId", key.0.to_string()),
                    ("name", key.1.clone()),
                    ("problem", p.to_owned()),
                ]);
                if let Some((_, code)) = t.stopped {
                    values.insert("code".into(), code.to_string());
                }
                if p == "restartLoop" {
                    values.insert("restarts".into(), t.restarts.to_string());
                }
                vec![AlertSignal::Open {
                    kind: AlertKind::ContainerProblem,
                    severity: if t.stopped.is_some() {
                        Severity::Critical
                    } else {
                        Severity::Warning
                    },
                    subject,
                    params: values,
                    at: now,
                }]
            }
            None if t.open.is_some() => {
                t.open = None;
                vec![AlertSignal::Resolve {
                    kind: AlertKind::ContainerProblem,
                    subject,
                    at: now,
                }]
            }
            _ => Vec::new(),
        }
    }
}

/// A stop that is a problem: an error code, killed for memory, or dead.
const fn stopped(state: ContainerState) -> Option<(&'static str, i32)> {
    match state {
        ContainerState::Exited {
            oom_killed: true,
            code,
        } => Some(("oom", code)),
        ContainerState::Exited { code, .. } if code != 0 => Some(("stopped", code)),
        ContainerState::Dead => Some(("dead", -1)),
        _ => None,
    }
}

fn params<const N: usize>(pairs: [(&str, String); N]) -> AlertParams {
    pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}
