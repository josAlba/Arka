#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use arka_domain::execution::RunState;
use arka_domain::inventory::ServerHealth;
use arka_domain::ops::{Alert, AlertKind, AlertParams, AlertSubject, Severity};
use arka_domain::shared::RunId;
use arka_time::{SignedDuration, Timestamp};
use futures::executor::block_on;

use super::commands::{PauseSchedule, ResumeSchedule, duration_label};
use super::ports::{MemorySchedulePauseStore, SchedulePause, SchedulePauseStore};
use super::queries::GetTrayStatus;
use super::{BackgroundContext, register_commands, register_queries};
use crate::bus::{CommandBus, QueryBus};
use crate::ops::alerts::ports::AlertRepository;
use crate::ops::testing::{MemoryAlertRepository, RecordingActivity};
use crate::ports::{ActiveRunRow, LastRunRow};
use crate::testing::{TestEnv, resource_row, server_row};

fn at(h: u32, m: u32) -> Timestamp {
    arka_time::utc_at(2026, 11, 27, h, m, 0).unwrap()
}

struct Fixture {
    env: TestEnv,
    pause: Arc<MemorySchedulePauseStore>,
    alerts: Arc<MemoryAlertRepository>,
    activity: Arc<RecordingActivity>,
}

impl Fixture {
    fn new() -> Self {
        let env = TestEnv::new();
        env.clock.set(at(12, 0));
        Self {
            env,
            pause: Arc::default(),
            alerts: Arc::default(),
            activity: Arc::default(),
        }
    }

    fn ctx(&self) -> BackgroundContext {
        BackgroundContext {
            pause: self.pause.clone(),
            alerts: self.alerts.clone(),
            activity: self.activity.clone(),
        }
    }

    fn commands(&self) -> CommandBus {
        register_commands(
            CommandBus::builder_without_transactions(),
            &self.env.ctx,
            &self.ctx(),
        )
        .build()
    }

    fn queries(&self) -> QueryBus {
        register_queries(QueryBus::builder(), &self.env.ctx, &self.ctx()).build()
    }
}

#[test]
fn pauses_until_a_time_and_resumes() {
    let f = Fixture::new();
    let bus = f.commands();
    block_on(bus.dispatch(PauseSchedule {
        until: Some("2026-11-27T13:00:00Z".into()),
    }))
    .unwrap();
    assert_eq!(
        f.pause.current(),
        Some(SchedulePause {
            since: at(12, 0),
            until: Some(at(13, 0)),
        })
    );
    // Pausing again moves the end, not the start.
    f.env.clock.set(at(12, 30));
    block_on(bus.dispatch(PauseSchedule { until: None })).unwrap();
    assert_eq!(
        f.pause.current(),
        Some(SchedulePause {
            since: at(12, 0),
            until: None,
        })
    );
    assert!(block_on(bus.dispatch(ResumeSchedule)).unwrap());
    assert_eq!(f.pause.current(), None);
    assert!(
        !block_on(bus.dispatch(ResumeSchedule)).unwrap(),
        "nothing left to resume"
    );
    assert_eq!(
        f.activity.keys(),
        vec!["schedule.paused", "schedule.paused", "schedule.resumed"]
    );
}

#[test]
fn a_pause_must_end_in_the_future_and_within_a_year() {
    let f = Fixture::new();
    let bus = f.commands();
    for until in [
        "2026-11-27T11:00:00Z",
        "2026-11-27T12:00:00Z",
        "2028-01-01T00:00:00Z",
        "mañana",
    ] {
        let err = block_on(bus.dispatch(PauseSchedule {
            until: Some(until.into()),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "validation", "{until}");
    }
    assert_eq!(f.pause.current(), None);
    assert!(f.activity.keys().is_empty());
}

#[test]
fn durations_read_naturally() {
    assert_eq!(
        duration_label(SignedDuration::from_mins(30)),
        "durante 30 min"
    );
    assert_eq!(duration_label(SignedDuration::from_hours(1)), "durante 1 h");
    assert_eq!(
        duration_label(SignedDuration::from_mins(150)),
        "durante 2 h 30 min"
    );
    assert_eq!(
        duration_label(SignedDuration::from_hours(72)),
        "durante 3 días"
    );
    assert_eq!(
        duration_label(SignedDuration::from_mins(60) - SignedDuration::from_secs(2)),
        "durante 1 h"
    );
}

#[test]
fn the_expiry_is_atomic() {
    let store = MemorySchedulePauseStore::default();
    let pause = SchedulePause {
        since: at(12, 0),
        until: Some(at(13, 0)),
    };
    block_on(store.set(Some(pause))).unwrap();
    assert_eq!(block_on(store.expire(at(12, 59))).unwrap(), None);
    assert_eq!(store.current(), Some(pause));
    assert_eq!(block_on(store.expire(at(13, 0))).unwrap(), Some(pause));
    assert_eq!(store.current(), None);
    // A pause "until resumed" never expires.
    let open = SchedulePause {
        since: at(12, 0),
        until: None,
    };
    block_on(store.set(Some(open))).unwrap();
    assert_eq!(block_on(store.expire(at(23, 0))).unwrap(), None);
    assert!(open.is_active(at(23, 0)));
}

#[test]
fn tray_status_summarises_everything_the_panel_shows() {
    let f = Fixture::new();
    let web = server_row("web-01", ServerHealth::Online);
    let crm = server_row("crm-db", ServerHealth::Offline);
    let mut shop = resource_row(&web, "shop");
    shop.active_run = Some(ActiveRunRow {
        run_id: RunId::new(),
        state: RunState::Running,
    });
    shop.next_run_at = Some(at(15, 0));
    let mut files = resource_row(&web, "/var/www");
    files.last_run = Some(LastRunRow {
        run_id: RunId::new(),
        finished_at: at(3, 15),
        succeeded: false,
        duration_ms: 1_000,
        error: Some("timeout".into()),
        warnings: 0,
    });
    files.next_run_at = Some(at(13, 0));
    let mut crm_db = resource_row(&crm, "crm");
    crm_db.next_run_at = Some(at(14, 0));
    let mut disabled = resource_row(&web, "legacy");
    disabled.enabled = false;
    disabled.next_run_at = Some(at(12, 30));
    let mut late = resource_row(&web, "late");
    late.next_run_at = Some(at(23, 0));
    f.env.reader.set(
        vec![web.clone(), crm.clone()],
        vec![shop.clone(), files.clone(), crm_db, disabled, late],
    );
    for (i, severity) in [
        Severity::Warning,
        Severity::Critical,
        Severity::Warning,
        Severity::Critical,
    ]
    .into_iter()
    .enumerate()
    {
        let mut alert = Alert::raise(
            AlertKind::RunFailed,
            severity,
            AlertSubject::Server(web.id),
            AlertParams::new(),
            at(11, u32::try_from(i).unwrap()),
        );
        block_on(f.alerts.save(&mut alert)).unwrap();
    }
    block_on(f.pause.set(Some(SchedulePause {
        since: at(11, 0),
        until: Some(at(18, 0)),
    })))
    .unwrap();

    let status = block_on(f.queries().ask(GetTrayStatus)).unwrap();
    assert_eq!(status.plans.total, 5);
    assert_eq!(status.plans.enabled, 4);
    assert_eq!(status.plans.busy, 1);
    assert_eq!(status.plans.failed, 1);
    assert_eq!(status.plans.offline, 1);
    assert_eq!(status.runs.len(), 1);
    assert_eq!(status.runs[0].plan_name, "shop");
    assert_eq!(status.runs[0].server_name, "web-01");
    assert!(status.restores.is_empty());
    assert_eq!(status.alerts.open, 4);
    assert_eq!(status.alerts.open_critical, 2);
    assert_eq!(status.latest_alerts.len(), 3, "the three newest");
    assert_eq!(status.latest_alerts[0].last_at, "2026-11-27T11:03:00Z");
    let next: Vec<_> = status
        .next_runs
        .iter()
        .map(|n| (n.plan_name.as_str(), n.at.as_str()))
        .collect();
    assert_eq!(
        next,
        vec![
            ("/var/www", "2026-11-27T13:00:00Z"),
            ("crm", "2026-11-27T14:00:00Z"),
            ("shop", "2026-11-27T15:00:00Z"),
        ],
        "disabled tasks are not next; at most three"
    );
    let pause = status.pause.expect("paused");
    assert_eq!(pause.until.as_deref(), Some("2026-11-27T18:00:00Z"));
    assert!(status.disk.mounted);

    // An expired pause is not shown, even before the scheduler clears it.
    f.env.clock.set(at(18, 0));
    let status = block_on(f.queries().ask(GetTrayStatus)).unwrap();
    assert_eq!(status.pause, None);
}

#[test]
fn tray_status_of_an_empty_app() {
    let f = Fixture::new();
    let status = block_on(f.queries().ask(GetTrayStatus)).unwrap();
    assert_eq!(status.plans.total, 0);
    assert!(status.runs.is_empty() && status.next_runs.is_empty());
    assert!(status.latest_alerts.is_empty());
    assert_eq!(status.alerts.open, 0);
    assert_eq!(status.pause, None);
}
