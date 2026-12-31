use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arka_application::ports::{HealthProbe, HealthReport, PlanRepository};
use arka_application::testing::{TestEnv, mysql_access};
use arka_domain::execution::{RunState, RunTrigger};
use arka_domain::inventory::{Server, ServerHealth};
use arka_domain::services::NextFireCalculator;
use arka_domain::shared::{PlanId, ServerId};
use arka_domain::tasks::{BackupPlan, MisfirePolicy, Schedule, ScheduleInterval};
use arka_time::{SignedDuration, Timestamp};
use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use super::*;

fn at(d: u32, h: u32, m: u32, s: u32) -> Timestamp {
    arka_time::utc_at(2026, 11, d, h, m, s).unwrap()
}

fn scheduler(env: &TestEnv, log: Arc<dyn FireLog>) -> Scheduler {
    Scheduler::new(
        env.plans.clone(),
        Arc::new(env.commands()),
        env.clock.clone(),
        log,
    )
    .with_calculator(NextFireCalculator::utc())
}

/// Fire times of the scheduled runs of `plan`.
fn fires(env: &TestEnv, plan: PlanId) -> Vec<Timestamp> {
    let mut out: Vec<_> = env
        .runs
        .all()
        .iter()
        .filter(|r| r.plan().plan_id() == plan)
        .filter_map(|r| match r.trigger() {
            RunTrigger::Scheduled { fire_time } => Some(fire_time),
            _ => None,
        })
        .collect();
    out.sort();
    out
}

/// Finishes the queued runs so the next fire is not skipped as "already running".
async fn settle(env: &TestEnv) {
    for mut run in env.runs.all() {
        if run.state() == RunState::Queued {
            run.cancel(env.clock.now()).unwrap();
            arka_application::ports::RunRepository::save(&*env.runs, &mut run)
                .await
                .unwrap();
        }
    }
}

fn reschedule(env: &TestEnv, plan: &BackupPlan, schedule: Schedule, misfire: MisfirePolicy) {
    let mut plan = env.plan(plan.id());
    plan.reschedule(schedule, misfire, env.clock.now()).unwrap();
    futures::executor::block_on(env.plans.save(&mut plan)).unwrap();
}

fn db_plan(env: &TestEnv) -> BackupPlan {
    let server = env.seed_server("web-01", vec![mysql_access()]);
    env.seed_db_plan(&server, "shop") // cron "15 3 * * *"
}

#[tokio::test]
async fn cron_fires_once_per_occurrence() {
    let env = TestEnv::new();
    env.clock.set(at(26, 3, 14, 0));
    let plan = db_plan(&env);
    let sched = scheduler(&env, Arc::new(MemoryFireLog::default()));

    assert!(sched.tick().await.unwrap().fired.is_empty());
    env.clock.set(at(26, 3, 15, 0));
    let report = sched.tick().await.unwrap();
    assert_eq!(report.fired, vec![(plan.id(), at(26, 3, 15, 0))]);
    assert_eq!(env.executor.submitted().len(), 1);

    // Further ticks within the same minute do not fire again.
    for s in 1..5 {
        env.clock.set(at(26, 3, 15, s));
        assert!(sched.tick().await.unwrap().fired.is_empty());
    }
    assert_eq!(fires(&env, plan.id()), vec![at(26, 3, 15, 0)]);
    assert_eq!(sched.last_fire(plan.id()).await, Some(at(26, 3, 15, 0)));

    settle(&env).await;
    env.clock.set(at(27, 3, 15, 2));
    sched.tick().await.unwrap();
    assert_eq!(
        fires(&env, plan.id()),
        vec![at(26, 3, 15, 0), at(27, 3, 15, 0)]
    );
    assert_eq!(env.executor.submitted().len(), 2);
}

#[tokio::test]
async fn interval_fires_every_period() {
    let env = TestEnv::new();
    env.clock.set(at(26, 10, 0, 0));
    let plan = db_plan(&env);
    let every = ScheduleInterval::new(Duration::from_secs(300)).unwrap();
    reschedule(
        &env,
        &plan,
        Schedule::Interval(every),
        MisfirePolicy::RunOnce,
    );
    let sched = scheduler(&env, Arc::new(MemoryFireLog::default()));
    sched.tick().await.unwrap();
    env.clock.set(at(26, 10, 4, 59));
    assert!(sched.tick().await.unwrap().fired.is_empty());
    env.clock.set(at(26, 10, 5, 0));
    assert_eq!(sched.tick().await.unwrap().fired.len(), 1);
    env.clock.set(at(26, 10, 5, 1));
    assert!(sched.tick().await.unwrap().fired.is_empty());
    settle(&env).await;
    env.clock.set(at(26, 10, 10, 0));
    assert_eq!(sched.tick().await.unwrap().fired.len(), 1);
    assert_eq!(
        fires(&env, plan.id()),
        vec![at(26, 10, 5, 0), at(26, 10, 10, 0)]
    );
}

#[tokio::test]
async fn misfire_run_once_coalesces_missed_fires() {
    let env = TestEnv::new();
    let plan = db_plan(&env);
    // The app was closed for two days.
    let log = Arc::new(MemoryFireLog::with(HashMap::from([(
        plan.id(),
        at(24, 3, 15, 0),
    )])));
    env.clock.set(at(26, 10, 0, 0));
    let sched = scheduler(&env, log.clone());
    let report = sched.tick().await.unwrap();
    assert_eq!(report.fired, vec![(plan.id(), at(26, 3, 15, 0))]);
    assert_eq!(fires(&env, plan.id()), vec![at(26, 3, 15, 0)]);
    assert_eq!(log.get(plan.id()), Some(at(26, 3, 15, 0)), "persisted");
    env.clock.advance(SignedDuration::from_secs(1));
    assert!(
        sched.tick().await.unwrap().fired.is_empty(),
        "no double fire"
    );
}

#[tokio::test]
async fn misfire_skip_drops_missed_fires() {
    let env = TestEnv::new();
    let plan = db_plan(&env);
    reschedule(&env, &plan, plan.schedule().clone(), MisfirePolicy::Skip);
    let log = Arc::new(MemoryFireLog::with(HashMap::from([(
        plan.id(),
        at(24, 3, 15, 0),
    )])));
    env.clock.set(at(26, 10, 0, 0));
    let sched = scheduler(&env, log);
    let report = sched.tick().await.unwrap();
    assert!(report.fired.is_empty());
    assert_eq!(report.skipped, vec![(plan.id(), 2)]);
    assert!(fires(&env, plan.id()).is_empty());
    assert_eq!(sched.last_fire(plan.id()).await, Some(at(26, 3, 15, 0)));

    env.clock.set(at(27, 3, 15, 0));
    assert_eq!(
        sched.tick().await.unwrap().fired.len(),
        1,
        "next fire is on time"
    );
}

#[tokio::test]
async fn refresh_picks_up_plan_changes() {
    let env = TestEnv::new();
    env.clock.set(at(26, 3, 0, 0));
    let plan = db_plan(&env);
    let sched = scheduler(&env, Arc::new(MemoryFireLog::default()));
    sched.tick().await.unwrap();

    // Disabled before its fire: nothing happens.
    let mut disabled = env.plan(plan.id());
    disabled.disable(env.clock.now()).unwrap();
    env.plans.save(&mut disabled).await.unwrap();
    sched.refresh();
    env.clock.set(at(26, 3, 15, 0));
    assert!(sched.tick().await.unwrap().fired.is_empty());

    // Re-enabled later: the missed fire is not caught up; the next one fires.
    let mut enabled = env.plan(plan.id());
    enabled.enable(env.clock.now()).unwrap();
    env.plans.save(&mut enabled).await.unwrap();
    env.clock.set(at(26, 9, 0, 0));
    sched.refresh();
    assert!(sched.tick().await.unwrap().fired.is_empty());
    env.clock.set(at(27, 3, 15, 0));
    assert_eq!(sched.tick().await.unwrap().fired.len(), 1);
}

#[tokio::test]
async fn file_fire_log_survives_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Arka/scheduler.state");
    let plan = PlanId::new();
    FileFireLog::new(&path)
        .record(plan, at(26, 3, 15, 0))
        .await
        .unwrap();
    let loaded = FileFireLog::new(&path).load().await.unwrap();
    assert_eq!(loaded.get(&plan), Some(&at(26, 3, 15, 0)));
    assert!(
        FileFireLog::new(dir.path().join("missing"))
            .load()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(start_paused = true)]
async fn run_loop_ticks_until_shutdown() {
    let env = TestEnv::new();
    env.clock.set(at(26, 3, 14, 58));
    let plan = db_plan(&env);
    let sched = Arc::new(scheduler(&env, Arc::new(MemoryFireLog::default())));
    let shutdown = CancellationToken::new();
    let handle = sched.clone().spawn(shutdown.clone());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    env.clock.set(at(26, 3, 15, 0));
    tokio::time::sleep(Duration::from_millis(2000)).await;
    shutdown.cancel();
    handle.await.unwrap();
    assert_eq!(fires(&env, plan.id()), vec![at(26, 3, 15, 0)]);
}

// --- Health monitor --------------------------------------------------------------------------

#[derive(Default)]
struct ScriptedProbe {
    health: Mutex<HashMap<ServerId, ServerHealth>>,
}

#[async_trait]
impl HealthProbe for ScriptedProbe {
    async fn probe(&self, server: &Server) -> HealthReport {
        let health = self
            .health
            .lock()
            .unwrap()
            .get(&server.id())
            .copied()
            .unwrap_or(ServerHealth::Online);
        HealthReport {
            health,
            latency_ms: (health == ServerHealth::Online).then_some(7),
        }
    }
}

#[tokio::test]
async fn health_changes_are_recorded_once() {
    let env = TestEnv::new();
    let web = env.seed_server("web-01", vec![mysql_access()]);
    let db = env.seed_server("db-01", vec![mysql_access()]);
    let probe = Arc::new(ScriptedProbe::default());
    probe
        .health
        .lock()
        .unwrap()
        .insert(db.id(), ServerHealth::Offline);
    let observed = Arc::new(Mutex::new(Vec::new()));
    let seen = observed.clone();
    let monitor = HealthMonitor::new(env.servers.clone(), probe.clone(), env.clock.clone())
        .with_observer(Arc::new(move |id, report| {
            seen.lock().unwrap().push((id, report.health));
        }));

    let reports = monitor.check_all().await.unwrap();
    assert_eq!(reports.len(), 2);
    assert_eq!(env.server(web.id()).health(), ServerHealth::Online);
    assert_eq!(env.server(db.id()).health(), ServerHealth::Offline);
    assert_eq!(env.events_named("ServerHealthChanged"), 2);
    assert_eq!(monitor.last_reports()[&web.id()].latency_ms, Some(7));
    assert_eq!(observed.lock().unwrap().len(), 2);

    // Same results: no new events.
    monitor.check_all().await.unwrap();
    assert_eq!(env.events_named("ServerHealthChanged"), 2);

    // The database server comes back.
    probe
        .health
        .lock()
        .unwrap()
        .insert(db.id(), ServerHealth::Online);
    let report = monitor.check(db.id()).await.unwrap().unwrap();
    assert_eq!(report.health, ServerHealth::Online);
    assert_eq!(env.server(db.id()).health(), ServerHealth::Online);
    assert_eq!(env.events_named("ServerHealthChanged"), 3);
    assert_eq!(monitor.check(ServerId::new()).await.unwrap(), None);
}

#[tokio::test(start_paused = true)]
async fn health_monitor_polls_periodically() {
    let env = TestEnv::new();
    let web = env.seed_server("web-01", vec![mysql_access()]);
    let probe = Arc::new(ScriptedProbe::default());
    let monitor = Arc::new(
        HealthMonitor::new(env.servers.clone(), probe.clone(), env.clock.clone())
            .with_interval(Duration::from_secs(60)),
    );
    let shutdown = CancellationToken::new();
    let handle = monitor.clone().spawn(shutdown.clone());
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(env.server(web.id()).health(), ServerHealth::Online);
    probe
        .health
        .lock()
        .unwrap()
        .insert(web.id(), ServerHealth::Offline);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(
        env.server(web.id()).health(),
        ServerHealth::Online,
        "not yet"
    );
    tokio::time::sleep(Duration::from_secs(31)).await;
    assert_eq!(env.server(web.id()).health(), ServerHealth::Offline);
    shutdown.cancel();
    handle.await.unwrap();
}

/// The app is only open during the day (10:00–18:00) and the plan fires at 03:15: the
/// activation baseline must survive restarts, or the plan never runs (`RunOnce` must catch
/// up the missed 03:15 at the next start).
#[tokio::test]
async fn a_plan_that_never_fired_catches_up_after_a_restart() {
    let env = TestEnv::new();
    env.clock.set(at(25, 10, 0, 0));
    let plan = db_plan(&env); // cron 03:15, RunOnce
    let log: Arc<dyn FireLog> = Arc::new(MemoryFireLog::default());
    let first = scheduler(&env, log.clone());
    assert!(first.tick().await.unwrap().fired.is_empty());
    drop(first); // the app quits at 18:00

    env.clock.set(at(26, 10, 0, 0));
    let second = scheduler(&env, log);
    let report = second.tick().await.unwrap();
    assert_eq!(report.fired, vec![(plan.id(), at(26, 3, 15, 0))]);
}

/// A plan re-enabled (or rescheduled) after a long pause does not catch up the fires missed
/// while it was disabled, not even after a restart.
#[tokio::test]
async fn re_enabled_plan_does_not_catch_up_after_a_restart() {
    let env = TestEnv::new();
    let plan = db_plan(&env);
    let log: Arc<dyn FireLog> = Arc::new(MemoryFireLog::with(HashMap::from([(
        plan.id(),
        at(20, 3, 15, 0),
    )])));
    let mut disabled = env.plan(plan.id());
    disabled.disable(env.clock.now()).unwrap();
    env.plans.save(&mut disabled).await.unwrap();
    env.clock.set(at(26, 9, 0, 0));
    let first = scheduler(&env, log.clone());
    first.tick().await.unwrap();
    let mut enabled = env.plan(plan.id());
    enabled.enable(env.clock.now()).unwrap();
    env.plans.save(&mut enabled).await.unwrap();
    first.refresh();
    assert!(first.tick().await.unwrap().fired.is_empty());
    drop(first);

    env.clock.set(at(26, 9, 30, 0));
    let second = scheduler(&env, log);
    let report = second.tick().await.unwrap();
    assert!(report.fired.is_empty(), "{report:?}");
}

// --- Pause of the scheduled copies (SDD §14.15) ------------------------------------------------

mod pause {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use arka_application::background::ports::{
        MemorySchedulePauseStore, SchedulePause, SchedulePauseStore,
    };
    use arka_application::ops::testing::RecordingActivity;

    use super::*;

    struct Paused {
        store: Arc<MemorySchedulePauseStore>,
        activity: Arc<RecordingActivity>,
        ended: Arc<AtomicUsize>,
    }

    fn paused(env: &TestEnv, log: Arc<dyn FireLog>) -> (Scheduler, Paused) {
        let store = Arc::new(MemorySchedulePauseStore::default());
        let activity = Arc::new(RecordingActivity::default());
        let ended = Arc::new(AtomicUsize::new(0));
        let counter = ended.clone();
        let sched = scheduler(env, log).with_pause(
            store.clone(),
            Some(activity.clone()),
            Some(Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            })),
        );
        (
            sched,
            Paused {
                store,
                activity,
                ended,
            },
        )
    }

    fn pause(from: Timestamp, until: Option<Timestamp>) -> Option<SchedulePause> {
        Some(SchedulePause { since: from, until })
    }

    #[tokio::test]
    async fn nothing_fires_while_paused_and_the_end_is_a_misfire() {
        let env = TestEnv::new();
        env.clock.set(at(26, 3, 0, 0));
        let plan = db_plan(&env); // 03:15, RunOnce
        let (sched, p) = paused(&env, Arc::new(MemoryFireLog::default()));
        sched.tick().await.unwrap();
        p.store
            .set(pause(at(26, 3, 0, 0), Some(at(26, 5, 0, 0))))
            .await
            .unwrap();

        for minute in [15, 16, 59] {
            env.clock.set(at(26, 3, minute, 0));
            let report = sched.tick().await.unwrap();
            assert!(report.paused && report.fired.is_empty(), "{minute}");
        }
        env.clock.set(at(26, 4, 59, 59));
        assert!(sched.tick().await.unwrap().paused);
        assert!(fires(&env, plan.id()).is_empty(), "no launch while paused");
        assert_eq!(sched.last_fire(plan.id()).await, Some(at(26, 3, 0, 0)));

        // The pause ends by itself: the 03:15 fire is a misfire, RunOnce launches it once.
        env.clock.set(at(26, 5, 0, 0));
        let report = sched.tick().await.unwrap();
        assert!(report.pause_ended && !report.paused);
        assert_eq!(report.fired, vec![(plan.id(), at(26, 3, 15, 0))]);
        assert_eq!(p.store.current(), None, "cleared");
        assert_eq!(p.activity.keys(), vec!["schedule.resumed"]);
        assert_eq!(p.ended.load(Ordering::SeqCst), 1);
        env.clock.set(at(26, 5, 0, 1));
        let report = sched.tick().await.unwrap();
        assert!(report.fired.is_empty() && !report.pause_ended, "once");
        assert_eq!(p.ended.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn resuming_applies_the_skip_policy() {
        let env = TestEnv::new();
        env.clock.set(at(25, 12, 0, 0));
        let plan = db_plan(&env);
        reschedule(&env, &plan, plan.schedule().clone(), MisfirePolicy::Skip);
        let (sched, p) = paused(&env, Arc::new(MemoryFireLog::default()));
        sched.tick().await.unwrap();
        // Paused "until resumed" for two nights.
        p.store.set(pause(at(25, 12, 0, 0), None)).await.unwrap();
        for day in [26, 27] {
            env.clock.set(at(day, 3, 15, 0));
            assert!(sched.tick().await.unwrap().paused);
        }
        // `ResumeSchedule` clears it; the scheduler does not record an "end" of its own.
        env.clock.set(at(27, 9, 0, 0));
        p.store.set(None).await.unwrap();
        let report = sched.tick().await.unwrap();
        assert!(!report.pause_ended);
        assert!(report.fired.is_empty());
        assert_eq!(report.skipped, vec![(plan.id(), 2)]);
        assert!(fires(&env, plan.id()).is_empty());
        assert!(p.activity.keys().is_empty());
        env.clock.set(at(28, 3, 15, 0));
        assert_eq!(
            sched.tick().await.unwrap().fired,
            vec![(plan.id(), at(28, 3, 15, 0))],
            "the next fire is on time"
        );
    }

    /// A restart while paused: the fire log and the pause are both persisted, so the new
    /// process launches nothing until the pause ends, and then catches up per the policy.
    #[tokio::test]
    async fn the_pause_survives_a_restart() {
        async fn open_db(dir: &std::path::Path) -> crate::persistence::Database {
            crate::persistence::Database::open(dir.join("arka.db"))
                .await
                .unwrap()
        }
        let dir = tempfile::tempdir().unwrap();
        let env = TestEnv::new();
        env.clock.set(at(26, 2, 0, 0));
        let plan = db_plan(&env);
        let log_path = dir.path().join("scheduler.state");
        {
            let db = open_db(dir.path()).await;
            let store = Arc::new(crate::persistence::SqliteBackgroundStore::new(db.clone()));
            let sched = scheduler(&env, Arc::new(FileFireLog::new(&log_path))).with_pause(
                store.clone(),
                None,
                None,
            );
            sched.tick().await.unwrap();
            store
                .set(pause(at(26, 2, 0, 0), Some(at(26, 6, 0, 0))))
                .await
                .unwrap();
            env.clock.set(at(26, 3, 15, 0));
            assert!(sched.tick().await.unwrap().paused);
            db.close().await;
        }
        // The app restarts at 04:00, still paused.
        let db = open_db(dir.path()).await;
        let store = Arc::new(crate::persistence::SqliteBackgroundStore::new(db.clone()));
        let sched = scheduler(&env, Arc::new(FileFireLog::new(&log_path))).with_pause(
            store.clone(),
            None,
            None,
        );
        env.clock.set(at(26, 4, 0, 0));
        assert!(sched.tick().await.unwrap().paused);
        assert!(fires(&env, plan.id()).is_empty());
        env.clock.set(at(26, 6, 0, 0));
        let report = sched.tick().await.unwrap();
        assert!(report.pause_ended);
        assert_eq!(report.fired, vec![(plan.id(), at(26, 3, 15, 0))]);
        assert_eq!(store.get().await.unwrap(), None);
    }

    #[tokio::test]
    async fn suspend_stops_new_fires() {
        let env = TestEnv::new();
        env.clock.set(at(26, 3, 0, 0));
        let plan = db_plan(&env);
        let sched = scheduler(&env, Arc::new(MemoryFireLog::default()));
        sched.tick().await.unwrap();
        sched.suspend();
        env.clock.set(at(26, 3, 15, 0));
        assert!(sched.tick().await.unwrap().paused);
        assert!(fires(&env, plan.id()).is_empty());
        // A cancelled update: the copy that was due runs.
        sched.unsuspend();
        let report = sched.tick().await.unwrap();
        assert_eq!(report.fired, vec![(plan.id(), at(26, 3, 15, 0))]);
    }

    /// The running loop (multi-thread runtime) sees `ResumeSchedule` at once: the store is
    /// shared with the command handlers.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_running_loop_follows_the_pause() {
        let env = TestEnv::new();
        env.clock.set(at(26, 3, 0, 0));
        let plan = db_plan(&env);
        let (sched, p) = paused(&env, Arc::new(MemoryFireLog::default()));
        let sched = Arc::new(sched);
        sched.tick().await.unwrap();
        p.store.set(pause(at(26, 3, 0, 0), None)).await.unwrap();
        env.clock.set(at(26, 3, 15, 0));
        let cancel = CancellationToken::new();
        let task = sched.clone().spawn(cancel.clone());
        tokio::time::sleep(Duration::from_millis(2_500)).await;
        assert!(fires(&env, plan.id()).is_empty(), "paused in the loop too");
        p.store.set(None).await.unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while fires(&env, plan.id()).is_empty() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        cancel.cancel();
        task.await.unwrap();
        assert_eq!(fires(&env, plan.id()), vec![at(26, 3, 15, 0)]);
    }
}
