use arka_time::Timestamp;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use arka_application::AppError;
use arka_application::execution::RunOutcome;
use arka_application::ports::{RunExecutor, RunRepository};
use arka_application::testing::{TestEnv, mysql_access};
use arka_domain::execution::RunState;
use arka_domain::shared::RunId;
use async_trait::async_trait;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use super::*;

/// Records concurrency; each run waits for a permit of `gate` (or its cancellation).
struct Gate {
    gate: Arc<Semaphore>,
    current: AtomicUsize,
    max: AtomicUsize,
    started: Mutex<Vec<RunId>>,
    cancelled: Mutex<Vec<RunId>>,
    panic_on: Mutex<Option<RunId>>,
    start_before_panic: bool,
    runs: Option<Arc<dyn RunRepository>>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            gate: Arc::new(Semaphore::new(0)),
            current: AtomicUsize::new(0),
            max: AtomicUsize::new(0),
            started: Mutex::default(),
            cancelled: Mutex::default(),
            panic_on: Mutex::default(),
            start_before_panic: false,
            runs: None,
        }
    }
}

impl Gate {
    fn started(&self) -> Vec<RunId> {
        self.started.lock().unwrap().clone()
    }

    fn cancelled(&self) -> Vec<RunId> {
        self.cancelled.lock().unwrap().clone()
    }
}

#[async_trait]
impl RunHandler for Gate {
    async fn execute(&self, run: RunId, cancel: CancellationToken) -> Result<RunOutcome, AppError> {
        if *self.panic_on.lock().unwrap() == Some(run) {
            if self.start_before_panic {
                let repo = self.runs.clone().unwrap();
                let mut stored = repo.get(run).await.unwrap().unwrap();
                stored.start(Timestamp::now()).unwrap();
                repo.save(&mut stored).await.unwrap();
            }
            panic!("boom in {run}");
        }
        if cancel.is_cancelled() {
            self.cancelled.lock().unwrap().push(run);
            return Ok(RunOutcome::Cancelled);
        }
        let now = self.current.fetch_add(1, Ordering::SeqCst) + 1;
        self.max.fetch_max(now, Ordering::SeqCst);
        self.started.lock().unwrap().push(run);
        let outcome = tokio::select! {
            permit = self.gate.acquire() => {
                permit.unwrap().forget();
                RunOutcome::Cancelled
            }
            () = cancel.cancelled() => {
                self.cancelled.lock().unwrap().push(run);
                RunOutcome::Cancelled
            }
        };
        self.current.fetch_sub(1, Ordering::SeqCst);
        Ok(outcome)
    }
}

async fn eventually(what: &str, cond: impl Fn() -> bool) {
    for _ in 0..500 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("timed out waiting for: {what}");
}

fn executor(env: &TestEnv, global: usize, per_server: usize) -> TokioRunExecutor {
    TokioRunExecutor::new(
        ExecutorDeps {
            runs: env.runs.clone(),
            staging: env.store.clone(),
            destination: env.store.clone(),
            clock: env.clock.clone(),
        },
        ExecutorLimits {
            max_concurrent_runs: global,
            max_runs_per_server: per_server,
            ..ExecutorLimits::default()
        },
    )
}

/// One queued run per (server, database).
fn queue(env: &TestEnv, layout: &[(&str, &str)]) -> Vec<RunId> {
    let mut servers = std::collections::HashMap::new();
    layout
        .iter()
        .map(|(server, db)| {
            let server = servers
                .entry(*server)
                .or_insert_with(|| env.seed_server(server, vec![mysql_access()]))
                .clone();
            let plan = env.seed_db_plan(&server, db);
            env.queue_run(&plan)
        })
        .collect()
}

#[tokio::test]
async fn global_limit_is_respected() {
    let env = TestEnv::new();
    let gate = Arc::new(Gate::default());
    let exec = executor(&env, 2, 1);
    exec.bind(gate.clone()).unwrap();
    let runs = queue(&env, &[("a", "db"), ("b", "db"), ("c", "db"), ("d", "db")]);
    for run in &runs {
        exec.submit(*run).unwrap();
    }
    eventually("two runs start", || gate.started().len() == 2).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(gate.started().len(), 2, "only two slots");
    gate.gate.add_permits(4);
    eventually("all runs finish", || exec.active_runs().is_empty()).await;
    assert_eq!(gate.started().len(), 4);
    assert_eq!(gate.max.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn per_server_limit_is_respected() {
    let env = TestEnv::new();
    let gate = Arc::new(Gate::default());
    let exec = executor(&env, 4, 1);
    exec.bind(gate.clone()).unwrap();
    let runs = queue(
        &env,
        &[
            ("web", "shop"),
            ("web", "crm"),
            ("web", "blog"),
            ("db", "erp"),
        ],
    );
    for run in &runs {
        exec.submit(*run).unwrap();
    }
    eventually("one run per server", || gate.started().len() == 2).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let started = gate.started();
    assert_eq!(started.len(), 2);
    assert!(started.contains(&runs[0]) && started.contains(&runs[3]));

    // Raising the limit lets the waiting runs of `web` start.
    exec.set_limits(ExecutorLimits {
        max_concurrent_runs: 4,
        max_runs_per_server: 3,
        ..ExecutorLimits::default()
    });
    eventually("the other runs of web start", || gate.started().len() == 4).await;
    assert_eq!(gate.max.load(Ordering::SeqCst), 4);
    gate.gate.add_permits(4);
    eventually("all runs finish", || exec.active_runs().is_empty()).await;
}

/// A slow server can have a lower (or higher) limit than the rest (Ajustes → límites por
/// servidor), on the multi-thread runtime with several servers at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn per_server_overrides_are_respected() {
    let env = TestEnv::new();
    let gate = Arc::new(Gate::default());
    let exec = executor(&env, 8, 1);
    exec.bind(gate.clone()).unwrap();
    let runs = queue(
        &env,
        &[
            ("fast", "a"),
            ("fast", "b"),
            ("fast", "c"),
            ("slow", "d"),
            ("slow", "e"),
        ],
    );
    let fast = env.run(runs[0]).plan().server_id();
    let slow = env.run(runs[3]).plan().server_id();
    exec.set_limits(ExecutorLimits {
        max_concurrent_runs: 8,
        max_runs_per_server: 1,
        per_server: std::collections::BTreeMap::from([(fast, 3)]),
    });
    for run in &runs {
        exec.submit(*run).unwrap();
    }
    eventually("three of fast and one of slow", || {
        gate.started().len() == 4
    })
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(gate.started().len(), 4, "slow keeps the default limit of 1");
    let slow_started = gate
        .started()
        .iter()
        .filter(|r| runs[3..].contains(r))
        .count();
    assert_eq!(slow_started, 1);
    assert_eq!(exec.limits().server_limit(fast), 3);
    assert_eq!(exec.limits().server_limit(slow), 1);
    // The override goes away: fast is back to 1 for the next runs, slow gets 2.
    exec.set_limits(ExecutorLimits {
        max_concurrent_runs: 8,
        max_runs_per_server: 1,
        per_server: std::collections::BTreeMap::from([(slow, 2)]),
    });
    eventually("the second run of slow starts", || {
        gate.started().len() == 5
    })
    .await;
    gate.gate.add_permits(8);
    eventually("all runs finish", || exec.active_runs().is_empty()).await;
}

#[tokio::test]
async fn overrides_come_from_the_settings() {
    let env = TestEnv::new();
    let server = arka_domain::shared::ServerId::new();
    env.settings.update(|s| {
        s.max_concurrent_runs = 4;
        s.server_concurrency.insert(server, 3);
    });
    let exec = executor(&env, 1, 1);
    exec.reload_settings(&*env.settings).await.unwrap();
    assert_eq!(exec.limits().server_limit(server), 3);
    assert_eq!(
        exec.limits()
            .server_limit(arka_domain::shared::ServerId::new()),
        1
    );
}

#[tokio::test]
async fn limits_come_from_the_settings() {
    let env = TestEnv::new();
    env.settings.update(|s| {
        s.max_concurrent_runs = 3;
        s.max_runs_per_server = 2;
    });
    let exec = TokioRunExecutor::from_settings(
        ExecutorDeps {
            runs: env.runs.clone(),
            staging: env.store.clone(),
            destination: env.store.clone(),
            clock: env.clock.clone(),
        },
        &*env.settings,
    )
    .await
    .unwrap();
    assert_eq!(
        exec.limits(),
        ExecutorLimits {
            max_concurrent_runs: 3,
            max_runs_per_server: 2,
            ..ExecutorLimits::default()
        }
    );
    env.settings.update(|s| s.max_concurrent_runs = 1);
    exec.reload_settings(&*env.settings).await.unwrap();
    assert_eq!(exec.limits().max_concurrent_runs, 1);
}

#[tokio::test]
async fn cancels_waiting_and_running_runs() {
    let env = TestEnv::new();
    let gate = Arc::new(Gate::default());
    let exec = executor(&env, 4, 1);
    exec.bind(gate.clone()).unwrap();
    let runs = queue(&env, &[("web", "shop"), ("web", "crm")]);
    exec.submit(runs[0]).unwrap();
    exec.submit(runs[1]).unwrap();
    eventually("first run starts", || gate.started().len() == 1).await;

    // The second one waits for the server slot: cancelling it runs the pipeline right away
    // (which records the cancellation) without waiting.
    assert!(exec.cancel(runs[1]));
    eventually("waiting run cancelled", || {
        gate.cancelled().contains(&runs[1])
    })
    .await;
    assert!(gate.started().len() == 1, "it never took the slot");

    assert!(exec.cancel(runs[0]));
    eventually("running run cancelled", || {
        gate.cancelled().contains(&runs[0])
    })
    .await;
    eventually("nothing active", || exec.active_runs().is_empty()).await;
    assert!(!exec.cancel(runs[0]), "finished runs are unknown");
    assert!(!exec.cancel(RunId::new()));
}

#[tokio::test]
async fn a_panic_fails_its_run_cleans_up_and_others_continue() {
    let env = TestEnv::new();
    let runs = queue(&env, &[("web", "shop"), ("db", "crm")]);
    let gate = Arc::new(Gate {
        panic_on: Mutex::new(Some(runs[0])),
        start_before_panic: true,
        runs: Some(env.runs.clone()),
        ..Gate::default()
    });
    let exec = executor(&env, 4, 1);
    exec.bind(gate.clone()).unwrap();
    let plan = env.run(runs[0]).plan().repo_subdir().clone();
    env.store.put_staging(runs[0], "shop.sql", b"partial dump");
    env.store
        .put_orphan_partial(&format!("{plan}/2026-11-26_031500.zip.partial"));

    exec.submit(runs[0]).unwrap();
    exec.submit(runs[1]).unwrap();
    eventually("panicked run failed", || {
        env.run(runs[0]).state() == RunState::Failed
    })
    .await;
    let failed = env.run(runs[0]);
    assert_eq!(failed.error().unwrap().code().as_str(), "Internal");
    assert!(failed.error().unwrap().message().contains("boom"));
    assert!(env.store.staging_is_empty(), "staging removed");
    assert!(env.store.partials_is_empty(), "partials removed");

    // The other run is unaffected and the executor keeps working.
    eventually("other run started", || gate.started().contains(&runs[1])).await;
    gate.gate.add_permits(1);
    eventually("all done", || exec.active_runs().is_empty()).await;
    let more = queue(&env, &[("cache", "kv")]);
    exec.submit(more[0]).unwrap();
    eventually("new run started", || gate.started().contains(&more[0])).await;
    gate.gate.add_permits(1);
    eventually("all done", || exec.active_runs().is_empty()).await;
}

#[tokio::test]
async fn a_panic_before_start_also_fails_the_run() {
    let env = TestEnv::new();
    let runs = queue(&env, &[("web", "shop")]);
    let gate = Arc::new(Gate {
        panic_on: Mutex::new(Some(runs[0])),
        ..Gate::default()
    });
    let exec = executor(&env, 1, 1);
    exec.bind(gate).unwrap();
    exec.submit(runs[0]).unwrap();
    eventually("failed", || env.run(runs[0]).state() == RunState::Failed).await;
    assert_eq!(
        env.run(runs[0]).error().unwrap().code().as_str(),
        "Internal"
    );
}

#[tokio::test]
async fn shutdown_cancels_and_waits() {
    let env = TestEnv::new();
    let gate = Arc::new(Gate::default());
    let exec = executor(&env, 4, 1);
    exec.bind(gate.clone()).unwrap();
    let runs = queue(&env, &[("a", "x"), ("b", "x"), ("a", "y")]);
    for run in &runs {
        exec.submit(*run).unwrap();
    }
    eventually("two running", || gate.started().len() == 2).await;
    assert!(exec.shutdown(Duration::from_secs(5)).await);
    let mut cancelled = gate.cancelled();
    cancelled.sort();
    let mut expected = runs.clone();
    expected.sort();
    assert_eq!(
        cancelled, expected,
        "running and waiting runs were cancelled"
    );
    assert!(exec.active_runs().is_empty());
    assert!(matches!(
        exec.submit(RunId::new()),
        Err(AppError::Unavailable(_))
    ));
}

#[tokio::test]
async fn binding_is_required_and_unique() {
    let env = TestEnv::new();
    let exec = executor(&env, 1, 1);
    assert!(matches!(
        exec.submit(RunId::new()),
        Err(AppError::Unavailable(_))
    ));
    exec.bind(Arc::new(Gate::default())).unwrap();
    assert!(exec.bind(Arc::new(Gate::default())).is_err());
}

#[tokio::test]
async fn runs_interrupted_by_a_restart_are_recovered() {
    let env = TestEnv::new();
    let runs = queue(&env, &[("web", "shop"), ("db", "crm")]);
    let mut running = env.run(runs[0]);
    running.start(env.clock.now()).unwrap();
    env.runs.save(&mut running).await.unwrap();
    env.store.put_staging(runs[0], "shop.sql", b"x");

    let gate = Arc::new(Gate::default());
    let exec = executor(&env, 4, 1);
    exec.bind(gate.clone()).unwrap();
    let resubmitted = exec.recover_interrupted().await.unwrap().resubmitted;
    assert_eq!(resubmitted, vec![runs[1]]);
    let interrupted = env.run(runs[0]);
    assert_eq!(interrupted.state(), RunState::Failed);
    assert_eq!(interrupted.error().unwrap().code().as_str(), "Interrupted");
    assert!(env.store.staging_is_empty());
    eventually("queued run resubmitted", || {
        gate.started().contains(&runs[1])
    })
    .await;
    gate.gate.add_permits(1);
    eventually("done", || exec.active_runs().is_empty()).await;
}

#[tokio::test]
async fn executes_the_real_pipeline() {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    env.secrets.insert("arka/web-01/mysql", "pw");
    let plan = env.seed_db_plan(&server, "shop");
    let run = env.queue_run(&plan);
    let exec = executor(&env, 4, 1);
    exec.bind(Arc::new(env.pipeline())).unwrap();
    exec.submit(run).unwrap();
    eventually("run succeeded", || {
        env.run(run).state() == RunState::Succeeded
    })
    .await;
    eventually("forgotten", || exec.active_runs().is_empty()).await;
    assert_eq!(env.store.zip_files().len(), 1);
    assert!(env.store.staging_is_empty());
}
