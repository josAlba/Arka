//! Run conditions (SDD §10.13): the gate the scheduler asks before a scheduled copy, and the
//! next wake-up of this computer.

use std::sync::Arc;
use std::time::Duration;

use arka_domain::shared::PlanId;
use arka_domain::tasks::{BackupPlan, PowerState, RunConditions, UnmetCondition};
use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};

use super::ports::{DailyStore, PowerConditions, RunGate};
use crate::context::FireCalendar;
use crate::ports::PlanRepository;

/// How long before a scheduled copy the computer is woken up.
pub const WAKE_AHEAD: Duration = Duration::from_secs(2 * 60);

/// The conditions that apply to a plan: its own, or the general ones.
#[must_use]
pub fn effective_conditions(plan: &BackupPlan, general: &RunConditions) -> RunConditions {
    plan.options()
        .conditions()
        .cloned()
        .unwrap_or_else(|| general.clone())
}

/// The [`RunGate`] of the app: the plan's conditions against the power and network now.
pub struct ConditionGate {
    plans: Arc<dyn PlanRepository>,
    store: Arc<dyn DailyStore>,
    power: Arc<dyn PowerConditions>,
}

impl ConditionGate {
    #[must_use]
    pub fn new(
        plans: Arc<dyn PlanRepository>,
        store: Arc<dyn DailyStore>,
        power: Arc<dyn PowerConditions>,
    ) -> Self {
        Self {
            plans,
            store,
            power,
        }
    }

    /// The conditions of `plan` and what is unmet now (`None`: all met). Unknown plans or
    /// unreadable settings never block.
    pub async fn evaluate(
        &self,
        plan: PlanId,
    ) -> (RunConditions, PowerState, Option<UnmetCondition>) {
        let general = match self.store.settings().await {
            Ok(settings) => settings.conditions,
            Err(e) => {
                tracing::warn!(error = %e, "run conditions not readable; the copy goes on");
                return (RunConditions::NONE, PowerState::default(), None);
            }
        };
        let conditions = match self.plans.get(plan).await {
            Ok(Some(p)) => effective_conditions(&p, &general),
            _ => general,
        };
        if !conditions.is_restrictive() {
            return (conditions, PowerState::default(), None);
        }
        let state = self.power.state().await;
        let unmet = conditions.check(&state);
        (conditions, state, unmet)
    }
}

#[async_trait]
impl RunGate for ConditionGate {
    async fn check(&self, plan: PlanId) -> Option<UnmetCondition> {
        self.evaluate(plan).await.2
    }
}

/// When to wake the computer: [`WAKE_AHEAD`] before the earliest fire of the enabled,
/// scheduled plans after `now` (a fire closer than that needs no wake-up: its next one is
/// taken).
#[must_use]
pub fn next_wake(
    plans: &[BackupPlan],
    calendar: &dyn FireCalendar,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let ahead = TimeDelta::from_std(WAKE_AHEAD).unwrap_or_default();
    plans
        .iter()
        .filter(|p| p.is_enabled() && !p.is_deleted() && p.is_scheduled())
        .filter_map(|p| {
            calendar
                .upcoming(p.schedule(), now, 2)
                .into_iter()
                .map(|fire| fire - ahead)
                .find(|wake| *wake > now)
        })
        .min()
}

#[cfg(test)]
mod tests {
    use arka_domain::services::NextFireCalculator;
    use arka_domain::tasks::{BackupOptions, CronExpr, NetworkCost, Schedule};
    use chrono::TimeZone;
    use futures::executor::block_on;

    use super::*;
    use crate::daily::ports::MemoryDailyStore;
    use crate::daily::testing::FakePower;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn the_plan_overrides_the_general_conditions() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let own = RunConditions::new(false, true, vec![]).unwrap();
        let plan = env.seed_db_plan_with(
            &server,
            "shop",
            arka_domain::tasks::RetentionPolicy::basic(),
            BackupOptions::default().with_conditions(Some(own.clone())),
        );
        let other = env.seed_db_plan(&server, "crm");
        let store = Arc::new(MemoryDailyStore::default());
        let power = Arc::new(FakePower::default());
        power.set_state(PowerState {
            on_battery: Some(true),
            network: NetworkCost::Metered,
            ssid: None,
        });
        let gate = ConditionGate::new(env.plans.clone(), store, power.clone());
        assert_eq!(
            block_on(gate.check(plan.id())),
            Some(UnmetCondition::MeteredNetwork),
            "its own: battery is fine, metered is not"
        );
        assert_eq!(
            block_on(gate.check(other.id())),
            Some(UnmetCondition::OnBattery),
            "the general default: only on AC power"
        );
        power.set_state(PowerState {
            on_battery: Some(false),
            network: NetworkCost::Unmetered,
            ssid: None,
        });
        assert_eq!(block_on(gate.check(plan.id())), None);
        assert_eq!(
            block_on(gate.check(PlanId::new())),
            None,
            "unknown plans go"
        );
    }

    #[test]
    fn wake_two_minutes_before_the_earliest_fire() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let mut plan = env.seed_db_plan(&server, "shop");
        let now = Utc.with_ymd_and_hms(2026, 11, 26, 1, 0, 0).unwrap();
        plan.reschedule(
            Schedule::Cron(CronExpr::new("15 3 * * *").unwrap()),
            plan.misfire_policy(),
            now,
        )
        .unwrap();
        let calendar = NextFireCalculator::utc();
        assert_eq!(
            next_wake(&[plan.clone()], &calendar, now),
            Some(Utc.with_ymd_and_hms(2026, 11, 26, 3, 13, 0).unwrap())
        );
        let late = Utc.with_ymd_and_hms(2026, 11, 26, 3, 14, 0).unwrap();
        assert_eq!(
            next_wake(&[plan.clone()], &calendar, late),
            Some(Utc.with_ymd_and_hms(2026, 11, 27, 3, 13, 0).unwrap()),
            "too close: the next day's"
        );
        plan.disable(now).unwrap();
        assert_eq!(next_wake(&[plan], &calendar, now), None);
    }
}
