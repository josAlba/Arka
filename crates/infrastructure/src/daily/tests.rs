//! The daily operations over real adapters: the scheduler with run conditions (deferred,
//! resumed, dropped at the next fire, also with the scheduler running on its own), the
//! wake-up planner, the report scheduler, the SQLite store and reader, and scripts run as
//! processes of this computer.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use arka_application::daily::conditions::ConditionGate;
use arka_application::daily::ports::{
    DailySettings, DailyStore, DeferredRuns, EmailSecurity, EmailServer, MemoryDailyStore,
    ReportFrequency,
};
use arka_application::daily::report_service::ReportService;
use arka_application::daily::testing::{DailyFakes, FakePower};
use arka_application::ports::PlanRepository;
use arka_application::testing::{TestEnv, mysql_access};
use arka_domain::execution::{RunState, RunTrigger};
use arka_domain::inventory::SecretRef;
use arka_domain::services::NextFireCalculator;
use arka_domain::shared::PlanId;
use arka_domain::tasks::{NetworkCost, PowerState, RunConditions, UnmetCondition};
use chrono::{DateTime, TimeZone, Utc};
use tokio_util::sync::CancellationToken;

use crate::scheduling::{MemoryFireLog, Scheduler};

fn at(d: u32, h: u32, m: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, d, h, m, 0).unwrap()
}

struct Lab {
    env: TestEnv,
    power: Arc<FakePower>,
    deferred: Arc<DeferredRuns>,
    scheduler: Arc<Scheduler>,
    plan: PlanId,
    changes: Arc<std::sync::atomic::AtomicU32>,
}

/// A plan at 03:15 every day, the general conditions "only on AC power".
fn lab() -> Lab {
    let env = TestEnv::new();
    env.clock.set(at(26, 3, 0));
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let plan = env.seed_db_plan(&server, "shop");
    let power = Arc::new(FakePower::default());
    let deferred = Arc::new(DeferredRuns::default());
    let store = Arc::new(MemoryDailyStore::default());
    let gate = Arc::new(ConditionGate::new(env.plans.clone(), store, power.clone()));
    let changes = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let observer = {
        let changes = changes.clone();
        Arc::new(move || {
            changes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        })
    };
    let scheduler = Arc::new(
        Scheduler::new(
            env.plans.clone(),
            Arc::new(env.commands()),
            env.clock.clone(),
            Arc::new(MemoryFireLog::default()),
        )
        .with_calculator(NextFireCalculator::utc())
        .with_conditions(gate, deferred.clone(), Some(observer)),
    );
    Lab {
        env,
        power,
        deferred,
        scheduler,
        plan: plan.id(),
        changes,
    }
}

fn scheduled_fires(env: &TestEnv) -> Vec<DateTime<Utc>> {
    env.runs
        .all()
        .iter()
        .filter_map(|r| match r.trigger() {
            RunTrigger::Scheduled { fire_time } => Some(fire_time),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn an_unmet_condition_defers_the_run_and_it_resumes_when_met() {
    let lab = lab();
    lab.power.on_battery(true);
    lab.scheduler.tick().await.unwrap();
    lab.env.clock.set(at(26, 3, 15));
    let report = lab.scheduler.tick().await.unwrap();
    assert!(report.fired.is_empty(), "deferred, not dispatched");
    assert_eq!(report.deferred, vec![(lab.plan, UnmetCondition::OnBattery)]);
    assert!(lab.env.runs.all().is_empty(), "no run: not failed either");
    let waiting = lab.deferred.get(lab.plan).unwrap();
    assert_eq!(waiting.fire_time, at(26, 3, 15));
    assert_eq!(waiting.next_check, at(26, 3, 20));
    assert_eq!(waiting.until, Some(at(27, 3, 15)));
    assert!(lab.changes.load(std::sync::atomic::Ordering::SeqCst) >= 1);

    // Back on AC power, but it is only checked every 5 minutes.
    lab.power.on_battery(false);
    lab.env.clock.set(at(26, 3, 17));
    assert!(lab.scheduler.tick().await.unwrap().fired.is_empty());
    lab.env.clock.set(at(26, 3, 20));
    let report = lab.scheduler.tick().await.unwrap();
    assert_eq!(
        report.fired,
        vec![(lab.plan, at(26, 3, 15))],
        "its original fire time"
    );
    assert_eq!(scheduled_fires(&lab.env), vec![at(26, 3, 15)]);
    assert!(lab.deferred.get(lab.plan).is_none());
    // Not fired again.
    lab.env.clock.set(at(26, 3, 30));
    assert!(lab.scheduler.tick().await.unwrap().fired.is_empty());
}

#[tokio::test]
async fn a_deferred_run_gives_way_to_the_next_fire() {
    let lab = lab();
    lab.power.set_state(PowerState {
        on_battery: Some(true),
        network: NetworkCost::Unknown,
        ssid: None,
    });
    lab.scheduler.tick().await.unwrap();
    for h in [3, 9, 15, 21] {
        lab.env.clock.set(at(26, h, 15));
        lab.scheduler.tick().await.unwrap();
    }
    assert_eq!(lab.deferred.get(lab.plan).unwrap().fire_time, at(26, 3, 15));
    lab.env.clock.set(at(27, 3, 15));
    let report = lab.scheduler.tick().await.unwrap();
    assert_eq!(report.deferred, vec![(lab.plan, UnmetCondition::OnBattery)]);
    assert_eq!(
        lab.deferred.get(lab.plan).unwrap().fire_time,
        at(27, 3, 15),
        "the new fire replaces the old one"
    );
    assert!(lab.env.runs.all().is_empty());
    lab.scheduler.clear_deferred(lab.plan);
    assert!(lab.deferred.list().is_empty());
}

#[tokio::test]
async fn a_plan_with_its_own_conditions_is_not_held_by_the_general_ones() {
    let lab = lab();
    let mut plan = lab.env.plan(lab.plan);
    let options = plan
        .options()
        .clone()
        .with_conditions(Some(RunConditions::NONE));
    plan.change_options(options, lab.env.clock.now()).unwrap();
    lab.env.plans.save(&mut plan).await.unwrap();
    lab.power.on_battery(true);
    lab.scheduler.refresh();
    lab.scheduler.tick().await.unwrap();
    lab.env.clock.set(at(26, 3, 15));
    let report = lab.scheduler.tick().await.unwrap();
    assert_eq!(report.fired, vec![(lab.plan, at(26, 3, 15))]);
}

/// The scheduler running on its own (multi-thread runtime, real ticks): a deferral and its
/// resumption, with the clock moved from outside.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_running_scheduler_defers_and_resumes() {
    let lab = lab();
    lab.power.on_battery(true);
    let cancel = CancellationToken::new();
    let task = lab.scheduler.clone().spawn(cancel.clone());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    lab.env.clock.set(at(26, 3, 15));
    let mut deferred = false;
    for _ in 0..50 {
        if lab.deferred.get(lab.plan).is_some() {
            deferred = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(deferred, "deferred by the running scheduler");
    lab.power.on_battery(false);
    lab.env.clock.set(at(26, 3, 21));
    let mut resumed = false;
    for _ in 0..50 {
        if scheduled_fires(&lab.env) == vec![at(26, 3, 15)] {
            resumed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    cancel.cancel();
    task.await.unwrap();
    assert!(resumed, "dispatched once the computer was on AC power");
    assert!(
        lab.env
            .runs
            .all()
            .iter()
            .all(|r| r.state() == RunState::Queued)
    );
}

#[tokio::test]
async fn the_wake_planner_follows_the_setting_and_the_plans() {
    let env = TestEnv::new();
    env.clock.set(at(26, 1, 0));
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let _plan = env.seed_db_plan(&server, "shop");
    let fakes = DailyFakes::new(&env);
    let planner = super::runtime::WakePlanner {
        plans: env.plans.clone(),
        calendar: Arc::new(NextFireCalculator::utc()),
        store: fakes.store.clone(),
        power: fakes.power.clone(),
        clock: env.clock.clone(),
        scheduled: tokio::sync::Mutex::new(None),
    };
    assert_eq!(planner.tick().await, None, "off by default");
    let mut settings = fakes.store.settings().await.unwrap();
    settings.wake_for_copies = true;
    fakes.store.save_settings(&settings).await.unwrap();
    assert_eq!(planner.tick().await, Some(at(26, 3, 13)));
    assert_eq!(
        planner.tick().await,
        Some(at(26, 3, 13)),
        "not scheduled twice"
    );
    assert_eq!(fakes.power.wakes(), vec![at(26, 3, 13)]);
    env.clock.set(at(26, 3, 20));
    assert_eq!(planner.tick().await, Some(at(27, 3, 13)), "the next one");
    settings.wake_for_copies = false;
    fakes.store.save_settings(&settings).await.unwrap();
    assert_eq!(planner.tick().await, None);
    assert_eq!(fakes.power.cancels(), 1);
}

#[tokio::test]
async fn the_report_goes_out_on_schedule() {
    let env = TestEnv::new();
    // Thursday 26/11.
    env.clock.set(at(26, 12, 0));
    let fakes = DailyFakes::new(&env);
    let scheduler = super::runtime::ReportScheduler {
        service: ReportService::new(&env.ctx, &fakes.ctx),
        store: fakes.store.clone(),
        activity: fakes.ops.activity.clone(),
        clock: env.clock.clone(),
    };
    assert!(!scheduler.tick().await, "the first start is a baseline");
    env.clock.set(at(29, 12, 0));
    assert!(!scheduler.tick().await);
    // Monday 30/11 after 09:00 (local time of the machine: any offset up to ±12 h).
    env.clock.set(at(30, 23, 0));
    assert!(scheduler.tick().await);
    assert!(!scheduler.tick().await, "once");
    assert_eq!(fakes.ops.notifier.shown().len(), 1);
    assert_eq!(fakes.ops.activity.keys(), vec!["daily.report_sent"]);
    assert_eq!(
        fakes.store.report_sent_at().await.unwrap(),
        Some(at(30, 23, 0))
    );
}

#[tokio::test]
async fn the_sqlite_store_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::persistence::Database::open(dir.path().join("arka.db"))
        .await
        .unwrap();
    let store = super::SqliteDailyStore::new(db);
    assert_eq!(store.settings().await.unwrap(), DailySettings::default());
    let mut settings = DailySettings {
        conditions: RunConditions::new(false, true, vec!["Casa".into()]).unwrap(),
        wake_for_copies: true,
        ..DailySettings::default()
    };
    settings.report.frequency = ReportFrequency::Monthly;
    settings.report.day_of_month = 15;
    settings.email = Some(EmailServer {
        host: "smtp.example.com".into(),
        port: 465,
        security: EmailSecurity::Tls,
        user: Some("ana".into()),
        password: Some(SecretRef::new("arka/email/smtp").unwrap()),
        from: "arka@example.com".into(),
        to: vec!["ana@example.com".into()],
    });
    settings.email_alerts.run_succeeded = true;
    store.save_settings(&settings).await.unwrap();
    assert_eq!(store.settings().await.unwrap(), settings);
    assert_eq!(store.report_sent_at().await.unwrap(), None);
    store.set_report_sent_at(at(30, 8, 0)).await.unwrap();
    assert_eq!(store.report_sent_at().await.unwrap(), Some(at(30, 8, 0)));
}

#[tokio::test]
async fn the_sqlite_reader_answers_from_the_tables() {
    use arka_application::daily::ports::{DailyReader, SpanOutcome};
    let dir = tempfile::tempdir().unwrap();
    let db = crate::persistence::Database::open(dir.path().join("arka.db"))
        .await
        .unwrap();
    let plan = PlanId::new();
    let server = arka_domain::shared::ServerId::new();
    let ts = crate::persistence::codec::ts;
    let insert_run = |id: String,
                      state: &str,
                      start: DateTime<Utc>,
                      end: DateTime<Utc>,
                      version: Option<String>| {
        format!(
            "INSERT INTO runs (id, plan_id, server_id, plan_snapshot_json, trigger, trigger_json, state, active, attempt, version_id, queued_at, started_at, finished_at)
             VALUES ('{id}', '{plan}', '{server}', '{{}}', 'scheduled', '{{}}', '{state}', 0, 1, {}, '{}', '{}', '{}')",
            version.map_or("NULL".to_owned(), |v| format!("'{v}'")),
            ts(start), ts(start), ts(end)
        )
    };
    let version = arka_domain::shared::VersionId::new().to_string();
    let statements = vec![
        insert_run(arka_domain::shared::RunId::new().to_string(), "succeeded", at(26, 3, 0), at(26, 3, 10), Some(version.clone())),
        insert_run(arka_domain::shared::RunId::new().to_string(), "succeeded", at(27, 3, 0), at(27, 3, 20), None),
        insert_run(arka_domain::shared::RunId::new().to_string(), "failed", at(28, 3, 0), at(28, 3, 1), None),
        format!(
            "INSERT INTO versions (id, plan_id, server_id, run_id, kind, created_at, file, original_size, stored_size, sha256, contents_json, warnings, pinned, status)
             VALUES ('{version}', '{plan}', '{server}', 'r', 'database', '{}', 'f.zip', 100, 40, 'x', '{{}}', 2, 0, 'corrupt')",
            ts(at(26, 3, 10))
        ),
        format!(
            "INSERT INTO rm_alerts (id, kind, severity, subject_kind, subject_id, params_json, search_text, first_at, last_at, count, state)
             VALUES ('a1', 'runFailed', 'critical', 'plan', '{plan}', '{{\"planName\":\"shop\"}}', 'shop', '{0}', '{0}', 3, 'open')",
            ts(at(28, 3, 1))
        ),
    ];
    for sql in statements {
        sqlx::query(sqlx::AssertSqlSafe((sql).as_str()))
            .execute(&db.write)
            .await
            .unwrap();
    }
    let reader = super::SqliteDailyReader::new(db);
    let runs = reader
        .runs_between(at(26, 0, 0), at(29, 0, 0))
        .await
        .unwrap();
    assert_eq!(
        runs.iter().map(|r| r.outcome).collect::<Vec<_>>(),
        vec![
            SpanOutcome::Warning,
            SpanOutcome::Succeeded,
            SpanOutcome::Failed
        ]
    );
    assert_eq!(runs[0].stored_bytes, Some(40));
    let averages = reader.average_durations(10).await.unwrap();
    assert_eq!(averages[&plan], Duration::from_secs(15 * 60));
    assert_eq!(reader.stored_bytes_at(at(26, 3, 5)).await.unwrap(), 0);
    assert_eq!(reader.stored_bytes_at(at(27, 0, 0)).await.unwrap(), 40);
    let alerts = reader.open_alerts().await.unwrap();
    assert_eq!((alerts[0].subject.as_str(), alerts[0].count), ("shop", 3));
    let v = reader
        .verification_between(at(1, 0, 0), at(30, 0, 0))
        .await
        .unwrap();
    assert_eq!(v.damaged_now, 1);
    assert!(reader.space().await.unwrap().is_empty());
}

/// Scripts as processes of this computer (the `Local` access), through the real runner.
#[cfg(unix)]
#[tokio::test]
async fn local_scripts_run_time_out_and_are_capped() {
    use arka_application::daily::hooks::HookRunner;
    use arka_application::source_control::ports::RemoteCommands;
    use arka_domain::inventory::Access;
    use arka_domain::tasks::{HookCommand, HookFailurePolicy, HookStage, HookVariables};

    let env = TestEnv::new();
    let server = env.seed_server("este-mac", vec![Access::local()]);
    let runner = HookRunner::new(
        RemoteCommands::new(vec![Arc::new(crate::source_control::LocalRemoteCommand)]),
        env.servers.clone(),
        env.secrets.clone(),
    );
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("marker");
    let vars = HookVariables {
        plan: "shop".into(),
        server: "este-mac".into(),
        run_id: "r1".into(),
        outcome: None,
    };
    let hook = |program: &str, args: &[&str], secs: u64| {
        HookCommand::new(
            HookStage::Before,
            program,
            args.iter().map(|s| (*s).to_owned()).collect(),
            Duration::from_secs(secs),
            HookFailurePolicy::AbortRun,
        )
        .unwrap()
    };
    let touch = hook("touch", &[marker.to_str().unwrap()], 10);
    let run = runner
        .run(server.id(), &touch, &vars, CancellationToken::new())
        .await;
    assert!(run.succeeded(), "{run:?}");
    assert!(marker.exists());

    let echo = hook("echo", &["{plan}", "{server}", "{run_id}"], 10);
    let run = runner
        .run(server.id(), &echo, &vars, CancellationToken::new())
        .await;
    assert_eq!(run.output.trim(), "shop este-mac r1");

    let slow = hook("sleep", &["5"], 1);
    let run = runner
        .run(server.id(), &slow, &vars, CancellationToken::new())
        .await;
    assert!(run.timed_out, "{run:?}");
    assert!(!run.succeeded());

    let big = hook("head", &["-c", "100000", "/dev/zero"], 10);
    let run = runner
        .run(server.id(), &big, &vars, CancellationToken::new())
        .await;
    assert!(run.truncated, "{run:?}");
    assert!(run.output.len() <= HookCommand::MAX_OUTPUT);

    let failing = hook("false", &[], 10);
    let run = runner
        .run(server.id(), &failing, &vars, CancellationToken::new())
        .await;
    assert_eq!(run.exit_code, Some(1));
}
