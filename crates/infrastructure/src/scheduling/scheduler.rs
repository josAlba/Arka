//! [`Scheduler`]: fires scheduled plans (SDD §10.1).
//!
//! Every tick (1 s) it asks [`NextFireCalculator::decide`] about each enabled, scheduled plan
//! and dispatches `RunPlanNow::scheduled(plan, fire_time)` through the command bus. The
//! last fire of each plan is kept in memory and in a [`FireLog`], so a fire is never
//! dispatched twice and the misfire policy (`RunOnce` / `Skip`) can be applied to the fires
//! missed while the app was closed or the Mac asleep.
//!
//! `last_fire` of a plan:
//! - at start-up, the one stored in the fire log (missed fires are then misfires), or "now"
//!   for a plan that never fired;
//! - "now" for a plan that appears later (created or re-enabled) or whose schedule changed:
//!   fires missed while it was disabled are not caught up.
//!
//! **Pause** (SDD §14.15, `PauseSchedule`): while the [`SchedulePauseStore`] holds an active
//! pause no fire is decided and `last_fire` does not move, so when the pause ends (by
//! `ResumeSchedule` or by itself at `until`) the fires due meanwhile are misfires and each plan
//! applies its policy. The scheduler clears an expired pause itself, records it in the
//! activity log and tells its observer (the UI refetches the panel and the band).
//!
//! **Run conditions** (SDD §10.13, [`Scheduler::with_conditions`]): before dispatching a
//! scheduled fire the scheduler asks the [`RunGate`]. When a condition is not met the fire is
//! **deferred**, not failed: it is kept in [`DeferredRuns`] (the line shows "Esperando
//! corriente") and checked again every 5 minutes until the conditions hold — then it is
//! dispatched with its original fire time — or until the next fire of the plan, which
//! replaces it. "Copiar ahora" is never gated.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_application::AppError;
use arka_application::background::ports::SchedulePauseStore;
use arka_application::bus::CommandBus;
use arka_application::commands::RunPlanNow;
use arka_application::daily::ports::{DeferredRun, DeferredRuns, RunGate};
use arka_application::dto::{ActivityCategory, ActivityLevel};
use arka_application::ops::ports::ActivityRecorder;
use arka_application::ports::{Clock, PlanRepository, RepoError};
use arka_domain::services::{FireDecision, NextFireCalculator};
use arka_domain::shared::PlanId;
use arka_domain::tasks::{MisfirePolicy, Schedule};
use arka_time::{SignedDuration, Timestamp};
use async_trait::async_trait;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

/// Persistence of the last fire of every plan (misfires across restarts).
#[async_trait]
pub trait FireLog: Send + Sync {
    async fn load(&self) -> Result<HashMap<PlanId, Timestamp>, RepoError>;
    async fn record(&self, plan: PlanId, fired_at: Timestamp) -> Result<(), RepoError>;
}

/// In-memory [`FireLog`] (tests, or no catch-up after a restart).
#[derive(Debug, Default)]
pub struct MemoryFireLog {
    fires: Mutex<HashMap<PlanId, Timestamp>>,
}

impl MemoryFireLog {
    #[must_use]
    pub fn with(fires: HashMap<PlanId, Timestamp>) -> Self {
        Self {
            fires: Mutex::new(fires),
        }
    }

    #[must_use]
    pub fn get(&self, plan: PlanId) -> Option<Timestamp> {
        self.fires
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&plan)
            .copied()
    }
}

#[async_trait]
impl FireLog for MemoryFireLog {
    async fn load(&self) -> Result<HashMap<PlanId, Timestamp>, RepoError> {
        Ok(self
            .fires
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone())
    }

    async fn record(&self, plan: PlanId, fired_at: Timestamp) -> Result<(), RepoError> {
        self.fires
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(plan, fired_at);
        Ok(())
    }
}

/// [`FireLog`] in a small text file (`<plan id>\t<RFC 3339>` per line), e.g.
/// `~/Library/Application Support/Arka/scheduler.state`. Written atomically.
#[derive(Debug)]
pub struct FileFireLog {
    path: PathBuf,
    cache: tokio::sync::Mutex<Option<HashMap<PlanId, Timestamp>>>,
}

fn backend(e: impl std::fmt::Display) -> RepoError {
    RepoError::Backend(e.to_string())
}

impl FileFireLog {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            cache: tokio::sync::Mutex::new(None),
        }
    }

    fn parse(text: &str) -> HashMap<PlanId, Timestamp> {
        text.lines()
            .filter_map(|line| {
                let (id, at) = line.split_once('\t')?;
                let id: PlanId = id.trim().parse().ok()?;
                let at = arka_time::parse(at.trim()).ok()?;
                Some((id, at))
            })
            .collect()
    }

    async fn read(&self) -> Result<HashMap<PlanId, Timestamp>, RepoError> {
        match tokio::fs::read_to_string(&self.path).await {
            Ok(text) => Ok(Self::parse(&text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
            Err(e) => Err(backend(e)),
        }
    }
}

#[async_trait]
impl FireLog for FileFireLog {
    async fn load(&self) -> Result<HashMap<PlanId, Timestamp>, RepoError> {
        let mut cache = self.cache.lock().await;
        if cache.is_none() {
            *cache = Some(self.read().await?);
        }
        Ok(cache.clone().unwrap_or_default())
    }

    async fn record(&self, plan: PlanId, fired_at: Timestamp) -> Result<(), RepoError> {
        let mut cache = self.cache.lock().await;
        if cache.is_none() {
            *cache = Some(self.read().await?);
        }
        let fires = cache.get_or_insert_with(HashMap::new);
        fires.insert(plan, fired_at);
        let mut text = String::new();
        for (id, at) in fires.iter() {
            text.push_str(&format!("{id}\t{}\n", arka_time::format_rfc3339(*at)));
        }
        if let Some(dir) = self.path.parent() {
            tokio::fs::create_dir_all(dir).await.map_err(backend)?;
        }
        let tmp = self.path.with_extension("tmp");
        tokio::fs::write(&tmp, text).await.map_err(backend)?;
        tokio::fs::rename(&tmp, &self.path).await.map_err(backend)
    }
}

/// Dispatches the scheduled runs (the [`CommandBus`] in the app).
#[async_trait]
pub trait RunDispatcher: Send + Sync {
    async fn dispatch(&self, command: RunPlanNow) -> Result<(), AppError>;
}

#[async_trait]
impl RunDispatcher for CommandBus {
    async fn dispatch(&self, command: RunPlanNow) -> Result<(), AppError> {
        Self::dispatch(self, command).await.map(drop)
    }
}

/// Decides fires in one time zone (object-safe view of [`NextFireCalculator`]).
trait Decide: Send + Sync {
    fn decide(
        &self,
        schedule: &Schedule,
        policy: MisfirePolicy,
        last_fire: Timestamp,
        now: Timestamp,
    ) -> FireDecision;

    /// The first fire strictly after `after`.
    fn next_after(&self, schedule: &Schedule, after: Timestamp) -> Option<Timestamp>;
}

impl Decide for super::SystemCalendar {
    fn decide(
        &self,
        schedule: &Schedule,
        policy: MisfirePolicy,
        last_fire: Timestamp,
        now: Timestamp,
    ) -> FireDecision {
        Self::decide(schedule, policy, last_fire, now)
    }

    fn next_after(&self, schedule: &Schedule, after: Timestamp) -> Option<Timestamp> {
        arka_application::FireCalendar::upcoming(self, schedule, after, 1)
            .into_iter()
            .next()
    }
}

impl Decide for NextFireCalculator {
    fn decide(
        &self,
        schedule: &Schedule,
        policy: MisfirePolicy,
        last_fire: Timestamp,
        now: Timestamp,
    ) -> FireDecision {
        Self::decide(self, schedule, policy, last_fire, now)
    }

    fn next_after(&self, schedule: &Schedule, after: Timestamp) -> Option<Timestamp> {
        Self::upcoming(self, schedule, after, 1).into_iter().next()
    }
}

#[derive(Debug, Clone)]
struct Entry {
    schedule: Schedule,
    misfire: MisfirePolicy,
    last_fire: Timestamp,
}

#[derive(Default)]
struct State {
    loaded: bool,
    entries: HashMap<PlanId, Entry>,
}

/// What one tick did (tests and logs).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TickReport {
    /// `(plan, fire time)` dispatched.
    pub fired: Vec<(PlanId, Timestamp)>,
    /// `(plan, missed fires)` dropped by `MisfirePolicy::Skip`.
    pub skipped: Vec<(PlanId, u32)>,
    /// The scheduled copies are paused (or suspended): nothing was decided.
    pub paused: bool,
    /// The pause expired in this tick.
    pub pause_ended: bool,
    /// Fires deferred because a run condition is not met (SDD §10.13).
    pub deferred: Vec<(PlanId, arka_domain::tasks::UnmetCondition)>,
}

/// Whether a tick may decide fires.
enum Gate {
    Open,
    /// Paused or suspended.
    Closed,
    /// An expired pause was just ended.
    Reopened,
}

/// How often a deferred fire is checked again.
fn recheck_every() -> SignedDuration {
    arka_time::signed_from_std(DeferredRuns::RECHECK_EVERY)
}

/// Told when the scheduler ends a pause by itself.
pub type PauseObserver = Arc<dyn Fn() + Send + Sync>;

/// The pause of the scheduled copies and what follows its end.
struct PauseGate {
    store: Arc<dyn SchedulePauseStore>,
    activity: Option<Arc<dyn ActivityRecorder>>,
    observer: Option<PauseObserver>,
}

/// The run conditions and the fires they hold back.
struct ConditionsGate {
    gate: Arc<dyn RunGate>,
    deferred: Arc<DeferredRuns>,
    observer: Option<PauseObserver>,
}

impl ConditionsGate {
    fn changed(&self) {
        if let Some(observer) = &self.observer {
            observer();
        }
    }
}

/// The scheduler. Cheap to share (`Arc`).
pub struct Scheduler {
    plans: Arc<dyn PlanRepository>,
    dispatcher: Arc<dyn RunDispatcher>,
    clock: Arc<dyn Clock>,
    fire_log: Arc<dyn FireLog>,
    calculator: Box<dyn Decide>,
    state: tokio::sync::Mutex<State>,
    dirty: AtomicBool,
    pause: Option<PauseGate>,
    /// Quitting once the copies end ("esperar a que terminen"): no new fires, not persisted.
    suspended: AtomicBool,
    /// Run conditions (SDD §10.13).
    conditions: Option<ConditionsGate>,
}

impl std::fmt::Debug for Scheduler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scheduler").finish_non_exhaustive()
    }
}

impl Scheduler {
    /// Tick period.
    pub const TICK: Duration = Duration::from_secs(1);
    /// Safety net: the plans are reloaded at least this often even without `refresh()`.
    pub const RELOAD_EVERY: Duration = Duration::from_secs(300);

    /// Cron expressions are evaluated in the local time zone of the Mac.
    #[must_use]
    pub fn new(
        plans: Arc<dyn PlanRepository>,
        dispatcher: Arc<dyn RunDispatcher>,
        clock: Arc<dyn Clock>,
        fire_log: Arc<dyn FireLog>,
    ) -> Self {
        Self {
            plans,
            dispatcher,
            clock,
            fire_log,
            calculator: Box::new(super::SystemCalendar),
            state: tokio::sync::Mutex::new(State::default()),
            dirty: AtomicBool::new(true),
            pause: None,
            suspended: AtomicBool::new(false),
            conditions: None,
        }
    }

    /// Scheduled fires wait for the run conditions of their plan (SDD §10.13): unmet ones
    /// go to `deferred`, checked again every 5 minutes; `observer` is told whenever the
    /// deferred fires change (the UI refetches the lines).
    #[must_use]
    pub fn with_conditions(
        mut self,
        gate: Arc<dyn RunGate>,
        deferred: Arc<DeferredRuns>,
        observer: Option<PauseObserver>,
    ) -> Self {
        self.conditions = Some(ConditionsGate {
            gate,
            deferred,
            observer,
        });
        self
    }

    /// Forgets the deferred fire of a plan (it was copied by hand, or changed).
    pub fn clear_deferred(&self, plan: PlanId) {
        if let Some(c) = &self.conditions
            && c.deferred.remove(plan).is_some()
        {
            c.changed();
        }
    }

    /// Dispatches a scheduled fire, or defers it when a run condition is not met.
    async fn fire(
        &self,
        plan: PlanId,
        schedule: &Schedule,
        fire_time: Timestamp,
        now: Timestamp,
        report: &mut TickReport,
    ) {
        if let Some(c) = &self.conditions
            && let Some(reason) = c.gate.check(plan).await
        {
            tracing::info!(plan_id = %plan, reason = reason.as_str(), "scheduled run deferred");
            c.deferred.set(DeferredRun {
                plan_id: plan,
                fire_time,
                reason,
                since: now,
                next_check: now + recheck_every(),
                until: self.calculator.next_after(schedule, fire_time),
            });
            c.changed();
            report.deferred.push((plan, reason));
            return;
        }
        match self
            .dispatcher
            .dispatch(RunPlanNow::scheduled(plan, fire_time))
            .await
        {
            Ok(()) => {
                tracing::info!(plan_id = %plan, fire_time = %fire_time, "scheduled run dispatched");
            }
            // Recorded anyway: a failing plan must not be retried every second.
            Err(e) => {
                tracing::warn!(plan_id = %plan, error = %e, "scheduled run not dispatched");
            }
        }
        report.fired.push((plan, fire_time));
    }

    /// The deferred fires: dropped when their plan's next fire comes (or the plan is gone),
    /// dispatched once their conditions hold, checked again every 5 minutes otherwise.
    async fn recheck_deferred(&self, state: &State, now: Timestamp, report: &mut TickReport) {
        let Some(c) = &self.conditions else {
            return;
        };
        for waiting in c.deferred.list() {
            let live = state.entries.contains_key(&waiting.plan_id);
            if !live || waiting.until.is_some_and(|until| now >= until) {
                tracing::info!(plan_id = %waiting.plan_id, "deferred run dropped: the next fire takes over");
                c.deferred.remove(waiting.plan_id);
                c.changed();
                continue;
            }
            if now < waiting.next_check {
                continue;
            }
            match c.gate.check(waiting.plan_id).await {
                Some(reason) => {
                    c.deferred.set(DeferredRun {
                        reason,
                        next_check: now + recheck_every(),
                        ..waiting.clone()
                    });
                    if reason != waiting.reason {
                        c.changed();
                    }
                }
                None => {
                    c.deferred.remove(waiting.plan_id);
                    c.changed();
                    match self
                        .dispatcher
                        .dispatch(RunPlanNow::scheduled(waiting.plan_id, waiting.fire_time))
                        .await
                    {
                        Ok(()) => {
                            tracing::info!(plan_id = %waiting.plan_id, "deferred run dispatched: conditions met")
                        }
                        Err(e) => {
                            tracing::warn!(plan_id = %waiting.plan_id, error = %e, "deferred run not dispatched")
                        }
                    }
                    report.fired.push((waiting.plan_id, waiting.fire_time));
                }
            }
        }
    }

    /// Honours the pause of the scheduled copies (SDD §14.15). `activity` records its end and
    /// `observer` is told about it.
    #[must_use]
    pub fn with_pause(
        mut self,
        store: Arc<dyn SchedulePauseStore>,
        activity: Option<Arc<dyn ActivityRecorder>>,
        observer: Option<PauseObserver>,
    ) -> Self {
        self.pause = Some(PauseGate {
            store,
            activity,
            observer,
        });
        self
    }

    /// No new fires until the process ends (quitting once the copies in progress end). Not
    /// persisted and not a pause: the next start decides as usual.
    pub fn suspend(&self) {
        self.suspended.store(true, Ordering::SeqCst);
    }

    /// Undoes [`Self::suspend`] (an update that was waiting for the copies was cancelled):
    /// the fires missed meanwhile are misfires, as after a pause.
    pub fn unsuspend(&self) {
        self.suspended.store(false, Ordering::SeqCst);
    }

    /// Whether [`Self::suspend`] was called.
    #[must_use]
    pub fn is_suspended(&self) -> bool {
        self.suspended.load(Ordering::SeqCst)
    }

    /// Whether fires may be decided at `now`; ends an expired pause.
    async fn gate(&self, now: Timestamp) -> Gate {
        if self.is_suspended() {
            return Gate::Closed;
        }
        let Some(gate) = &self.pause else {
            return Gate::Open;
        };
        match gate.store.get().await {
            Ok(Some(pause)) if pause.is_active(now) => Gate::Closed,
            Ok(Some(_)) => match gate.store.expire(now).await {
                Ok(Some(pause)) => {
                    tracing::info!(since = %pause.since, "pause of the scheduled copies ended");
                    if let Some(activity) = &gate.activity
                        && let Err(e) = activity
                            .record(
                                now,
                                ActivityCategory::System,
                                ActivityLevel::Info,
                                "schedule.resumed",
                                "Copias programadas reanudadas: terminó la pausa".to_owned(),
                            )
                            .await
                    {
                        tracing::warn!(error = %e, "end of the pause not recorded");
                    }
                    if let Some(observer) = &gate.observer {
                        observer();
                    }
                    Gate::Reopened
                }
                Ok(None) => Gate::Open,
                Err(e) => {
                    tracing::warn!(error = %e, "expired pause not cleared");
                    Gate::Open
                }
            },
            Ok(None) => Gate::Open,
            // Fail open: a pause that cannot be read must not stop the copies for good.
            Err(e) => {
                tracing::warn!(error = %e, "pause of the scheduled copies not readable");
                Gate::Open
            }
        }
    }

    /// Another calculator (e.g. `NextFireCalculator::utc()` in tests).
    #[must_use]
    pub fn with_calculator(mut self, calculator: NextFireCalculator) -> Self {
        self.calculator = Box::new(calculator);
        self
    }

    /// The plans changed (`Plan*` events): they are reloaded on the next tick.
    pub fn refresh(&self) {
        self.dirty.store(true, Ordering::SeqCst);
    }

    /// Last fire known for a plan.
    pub async fn last_fire(&self, plan: PlanId) -> Option<Timestamp> {
        self.state
            .lock()
            .await
            .entries
            .get(&plan)
            .map(|e| e.last_fire)
    }

    async fn reload(&self, state: &mut State, now: Timestamp) -> Result<(), AppError> {
        let plans = self.plans.list().await?;
        let stored = if state.loaded {
            HashMap::new()
        } else {
            self.fire_log.load().await.unwrap_or_else(|e| {
                tracing::warn!(error = %e, "fire log not readable; missed fires are lost");
                HashMap::new()
            })
        };
        let mut entries = HashMap::new();
        let mut baselines = Vec::new();
        for plan in plans
            .iter()
            .filter(|p| p.is_enabled() && !p.is_deleted() && p.is_scheduled())
        {
            let previous = state.entries.get(&plan.id());
            let known = match previous {
                Some(e) if e.schedule == *plan.schedule() => Some(e.last_fire),
                Some(_) => None,
                None if !state.loaded => stored.get(&plan.id()).copied(),
                None => None,
            };
            // A new baseline ("now") is persisted too: otherwise a restart forgets it, and a
            // plan that never fired while the app was open would never catch up, or a
            // re-enabled one would catch up the fires missed while it was disabled.
            let last_fire = known.unwrap_or_else(|| {
                baselines.push(plan.id());
                now
            });
            entries.insert(
                plan.id(),
                Entry {
                    schedule: plan.schedule().clone(),
                    misfire: plan.misfire_policy(),
                    last_fire,
                },
            );
        }
        state.entries = entries;
        state.loaded = true;
        for plan in baselines {
            if let Err(e) = self.fire_log.record(plan, now).await {
                tracing::warn!(plan_id = %plan, error = %e, "schedule baseline not persisted");
            }
        }
        tracing::debug!(plans = state.entries.len(), "scheduler reloaded");
        Ok(())
    }

    /// One evaluation at `clock.now()`.
    pub async fn tick(&self) -> Result<TickReport, AppError> {
        let now = self.clock.now();
        let mut state = self.state.lock().await;
        let stale = self.dirty.swap(false, Ordering::SeqCst) || !state.loaded;
        if stale && let Err(e) = self.reload(&mut state, now).await {
            self.dirty.store(true, Ordering::SeqCst);
            return Err(e);
        }
        let mut report = TickReport::default();
        match self.gate(now).await {
            Gate::Closed => {
                report.paused = true;
                return Ok(report);
            }
            Gate::Reopened => report.pause_ended = true,
            Gate::Open => {}
        }
        self.recheck_deferred(&state, now, &mut report).await;
        let mut ids: Vec<PlanId> = state.entries.keys().copied().collect();
        ids.sort();
        for id in ids {
            let Some(entry) = state.entries.get(&id).cloned() else {
                continue;
            };
            match self
                .calculator
                .decide(&entry.schedule, entry.misfire, entry.last_fire, now)
            {
                FireDecision::Wait { .. } => continue,
                FireDecision::Fire {
                    scheduled_for,
                    missed,
                } => {
                    if missed > 0 {
                        tracing::info!(plan_id = %id, missed, "missed fires coalesced into one run");
                    }
                    self.fire(id, &entry.schedule, scheduled_for, now, &mut report)
                        .await;
                    self.advance(&mut state, id, scheduled_for).await;
                }
                FireDecision::SkipMissed {
                    missed,
                    latest_missed,
                    ..
                } => {
                    tracing::info!(plan_id = %id, missed, "missed fires skipped (misfire policy)");
                    self.advance(&mut state, id, latest_missed).await;
                    report.skipped.push((id, missed));
                }
            }
        }
        Ok(report)
    }

    async fn advance(&self, state: &mut State, plan: PlanId, fire: Timestamp) {
        // A newer fire replaces a deferred one of the same plan.
        if let Some(c) = &self.conditions
            && c.deferred.get(plan).is_some_and(|d| d.fire_time < fire)
        {
            c.deferred.remove(plan);
            c.changed();
        }
        if let Some(entry) = state.entries.get_mut(&plan) {
            entry.last_fire = fire;
        }
        if let Err(e) = self.fire_log.record(plan, fire).await {
            tracing::warn!(plan_id = %plan, error = %e, "last fire not persisted");
        }
    }

    /// Ticks every second until `shutdown`.
    pub async fn run(self: Arc<Self>, shutdown: CancellationToken) {
        let mut ticker = tokio::time::interval(Self::TICK);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut since_reload = Duration::ZERO;
        loop {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                _ = ticker.tick() => {}
            }
            since_reload += Self::TICK;
            if since_reload >= Self::RELOAD_EVERY {
                since_reload = Duration::ZERO;
                self.refresh();
            }
            if let Err(e) = self.tick().await {
                tracing::error!(error = %e, "scheduler tick failed");
            }
        }
        tracing::info!("scheduler stopped");
    }

    /// Spawns [`Self::run`].
    pub fn spawn(self: Arc<Self>, shutdown: CancellationToken) -> JoinHandle<()> {
        tokio::spawn(self.run(shutdown))
    }
}
