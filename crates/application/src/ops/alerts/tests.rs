//! The notification centre over the fakes: grouping, resolution, reading, clearing, the list
//! and the engine that drives the policy.

use std::sync::Arc;

use arka_domain::DomainEvent;
use arka_domain::execution::{ErrorCode, RunError};
use arka_domain::inventory::ServerHealth;
use arka_domain::ops::{
    AlertKind, AlertParams, AlertSignal, AlertState, AlertSubject, ResolvedBy, Severity,
};
use arka_domain::shared::{RunId, ServerId};
use arka_time::SignedDuration;
use futures::executor::block_on;
use pretty_assertions::assert_eq;

use super::dto::{AlertKindDto, AlertStateDto};
use super::engine::{AlertEngine, AlertEngineDeps};
use crate::bus::CommandBus;
use crate::dto::Page;
use crate::ops::commands::{ApplyAlertSignals, ClearResolvedAlerts, MarkAlertsRead, ResolveAlert};
use crate::ops::queries::{AlertFilterInput, GetAlertSummary, ListAlerts};
use crate::ops::testing::OpsFakes;
use crate::ports::PageRequest;
use crate::testing::{TestEnv, mysql_access};

fn open(env: &TestEnv, kind: AlertKind, subject: &AlertSubject, name: &str) -> AlertSignal {
    AlertSignal::Open {
        kind,
        severity: Severity::Warning,
        subject: subject.clone(),
        params: AlertParams::from([("serverName".to_owned(), name.to_owned())]),
        at: env.clock.now(),
    }
}

fn apply(bus: &CommandBus, signals: Vec<AlertSignal>) {
    block_on(bus.dispatch(ApplyAlertSignals { signals })).unwrap();
}

fn list(fakes: &OpsFakes, env: &TestEnv, filter: AlertFilterInput) -> Page<super::dto::AlertDto> {
    block_on(fakes.queries(env).ask(ListAlerts {
        filter,
        page: PageRequest::first(50),
    }))
    .unwrap()
}

#[test]
fn every_kind_opens_repeats_and_resolves() {
    let env = TestEnv::new();
    let fakes = OpsFakes::new();
    let bus = fakes.commands(&env);
    for kind in AlertKind::ALL {
        let subject = AlertSubject::Server(ServerId::new());
        apply(&bus, vec![open(&env, kind, &subject, "web-01")]);
        env.clock.advance(SignedDuration::from_mins(1));
        apply(&bus, vec![open(&env, kind, &subject, "web-01")]);
        let alert = fakes.alerts.open(kind).unwrap();
        assert_eq!(alert.count(), 2, "{kind:?} is grouped");
        assert!(alert.last_at() > alert.first_at());
        apply(
            &bus,
            vec![AlertSignal::Resolve {
                kind,
                subject: subject.clone(),
                at: env.clock.now(),
            }],
        );
        assert!(fakes.alerts.open(kind).is_none(), "{kind:?} resolves");
        // A new occurrence after the resolution is a new alert.
        apply(&bus, vec![open(&env, kind, &subject, "web-01")]);
        assert_eq!(fakes.alerts.open(kind).unwrap().count(), 1);
    }
    let kinds = AlertKind::ALL.len();
    assert_eq!(fakes.alerts.events_named("AlertRaised"), 2 * kinds);
    assert_eq!(fakes.alerts.events_named("AlertRepeated"), kinds);
    assert_eq!(fakes.alerts.events_named("AlertResolved"), kinds);
}

#[test]
fn a_removed_server_resolves_all_its_alerts() {
    let env = TestEnv::new();
    let fakes = OpsFakes::new();
    let bus = fakes.commands(&env);
    let server = ServerId::new();
    let other = ServerId::new();
    apply(
        &bus,
        vec![
            open(
                &env,
                AlertKind::ServerDown,
                &AlertSubject::Server(server),
                "a",
            ),
            open(
                &env,
                AlertKind::ContainerProblem,
                &AlertSubject::Container {
                    server,
                    name: "db".into(),
                },
                "a",
            ),
            open(
                &env,
                AlertKind::ServerDown,
                &AlertSubject::Server(other),
                "b",
            ),
            AlertSignal::ResolveServer {
                server,
                at: env.clock.now(),
            },
        ],
    );
    let open: Vec<_> = fakes
        .alerts
        .all()
        .into_iter()
        .filter(|a| a.is_open())
        .collect();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].subject(), &AlertSubject::Server(other));
}

#[test]
fn read_resolve_clear_and_the_bell() {
    let env = TestEnv::new();
    let fakes = OpsFakes::new();
    let bus = fakes.commands(&env);
    let a = AlertSubject::Server(ServerId::new());
    let b = AlertSubject::Server(ServerId::new());
    apply(
        &bus,
        vec![
            AlertSignal::Open {
                kind: AlertKind::RunFailed,
                severity: Severity::Critical,
                subject: a.clone(),
                params: AlertParams::from([("planName".into(), "shop".into())]),
                at: env.clock.now(),
            },
            open(&env, AlertKind::ServerDown, &b, "crm-db"),
        ],
    );
    let summary = block_on(fakes.queries(&env).ask(GetAlertSummary)).unwrap();
    assert_eq!((summary.unread, summary.unread_critical), (2, 1));
    assert_eq!((summary.open_critical, summary.open_warning), (1, 1));
    // Read one, then all.
    let first = fakes.alerts.open(AlertKind::RunFailed).unwrap();
    let n = block_on(bus.dispatch(MarkAlertsRead {
        alert_ids: Some(vec![first.id().to_string()]),
    }))
    .unwrap();
    assert_eq!(n, 1);
    let n = block_on(bus.dispatch(MarkAlertsRead { alert_ids: None })).unwrap();
    assert_eq!(n, 1);
    assert_eq!(env.outbox.count("AlertsRead"), 2);
    let summary = block_on(fakes.queries(&env).ask(GetAlertSummary)).unwrap();
    assert_eq!(summary.unread, 0);
    // A repetition is unread again.
    apply(&bus, vec![open(&env, AlertKind::ServerDown, &b, "crm-db")]);
    assert_eq!(
        block_on(fakes.queries(&env).ask(GetAlertSummary))
            .unwrap()
            .unread,
        1
    );
    // Resolved by hand.
    block_on(bus.dispatch(ResolveAlert {
        alert_id: first.id().to_string(),
    }))
    .unwrap();
    let resolved = block_on(async { fakes.alerts.all() })
        .into_iter()
        .find(|x| x.id() == first.id())
        .unwrap();
    assert!(matches!(
        resolved.state(),
        AlertState::Resolved {
            by: ResolvedBy::Manual,
            ..
        }
    ));
    // Lists: open by default tab, all, by kind, by search.
    let page = list(
        &fakes,
        &env,
        AlertFilterInput {
            open_only: true,
            ..Default::default()
        },
    );
    assert_eq!(page.total, 1);
    let page = list(&fakes, &env, AlertFilterInput::default());
    assert_eq!(page.total, 2);
    assert_eq!(page.items[0].kind, AlertKindDto::ServerDown, "newest first");
    let page = list(
        &fakes,
        &env,
        AlertFilterInput {
            search: Some("SHOP".into()),
            ..Default::default()
        },
    );
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].state, AlertStateDto::Resolved);
    assert_eq!(page.items[0].title_key, "alerts.kind.runFailed");
    // Clear the resolved ones: the open one stays.
    let n = block_on(bus.dispatch(ClearResolvedAlerts::default())).unwrap();
    assert_eq!(n, 1);
    assert_eq!(env.outbox.count("AlertsCleared"), 1);
    assert_eq!(fakes.alerts.all().len(), 1);
    // The 90-day purge leaves a fresh resolution alone.
    apply(
        &bus,
        vec![AlertSignal::Resolve {
            kind: AlertKind::ServerDown,
            subject: b,
            at: env.clock.now(),
        }],
    );
    let n = block_on(bus.dispatch(ClearResolvedAlerts {
        older_than_days: Some(90),
    }))
    .unwrap();
    assert_eq!(n, 0);
    env.clock.advance(SignedDuration::from_hours(2184));
    let n = block_on(bus.dispatch(ClearResolvedAlerts {
        older_than_days: Some(90),
    }))
    .unwrap();
    assert_eq!(n, 1);
}

fn engine(env: &TestEnv, fakes: &OpsFakes) -> AlertEngine {
    AlertEngine::new(AlertEngineDeps {
        servers: env.servers.clone(),
        plans: env.plans.clone(),
        alerts: fakes.alerts.clone(),
        sink: Arc::new(fakes.commands(env)),
        clock: env.clock.clone(),
        storage: None,
    })
}

#[test]
fn the_engine_names_the_alerts_and_waits_for_a_server_to_be_down() {
    let env = TestEnv::new();
    let fakes = OpsFakes::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let plan = env.seed_db_plan(&server, "shop");
    let e = engine(&env, &fakes);
    block_on(e.on_event(&DomainEvent::RunFailed {
        run_id: RunId::new(),
        plan_id: plan.id(),
        server_id: server.id(),
        error: RunError::permanent(ErrorCode::new("AuthFailed").unwrap(), "Credenciales"),
        occurred_at: env.clock.now(),
    }));
    let alert = fakes.alerts.open(AlertKind::RunFailed).unwrap();
    assert_eq!(alert.params()["planName"], plan.name().as_str());
    assert_eq!(alert.params()["serverName"], "web-01");
    // Down: only after 5 minutes.
    block_on(e.on_event(&DomainEvent::ServerHealthChanged {
        server_id: server.id(),
        previous: ServerHealth::Online,
        current: ServerHealth::Offline,
        occurred_at: env.clock.now(),
    }));
    block_on(e.tick());
    assert!(fakes.alerts.open(AlertKind::ServerDown).is_none());
    env.clock.advance(SignedDuration::from_mins(6));
    block_on(e.tick());
    assert!(fakes.alerts.open(AlertKind::ServerDown).is_some());
    // Alert events themselves are ignored.
    let before = fakes.alerts.all().len();
    block_on(e.on_event(&DomainEvent::Alert(
        arka_domain::ops::AlertEvent::AlertsRead {
            alert_ids: vec![],
            occurred_at: env.clock.now(),
        },
    )));
    assert_eq!(fakes.alerts.all().len(), before);
}

#[test]
fn the_engine_seeds_offline_servers_at_start_up() {
    let env = TestEnv::new();
    let fakes = OpsFakes::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    env.set_server_health(server.id(), ServerHealth::Offline);
    let e = engine(&env, &fakes);
    block_on(e.start());
    env.clock.advance(SignedDuration::from_mins(5));
    block_on(e.tick());
    let alert = fakes.alerts.open(AlertKind::ServerDown).unwrap();
    assert_eq!(alert.params()["serverName"], "web-01");
    // A second start does not open it again.
    let again = engine(&env, &fakes);
    block_on(again.start());
    env.clock.advance(SignedDuration::from_mins(5));
    block_on(again.tick());
    assert_eq!(fakes.alerts.open(AlertKind::ServerDown).unwrap().count(), 1);
}
