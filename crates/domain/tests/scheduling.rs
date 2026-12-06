//! `CronExpr`, `NextFireCalculator` and misfire decisions.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::time::Duration as StdDuration;

use arka_domain::services::{FireDecision, NextFireCalculator};
use arka_domain::shared::DomainError;
use arka_domain::tasks::{CronExpr, MisfirePolicy, Schedule, ScheduleInterval};
use arka_time::{Offset, SignedDuration, TimeZone};
use common::{at, cet};
use pretty_assertions::assert_eq;

fn cron(expr: &str) -> Schedule {
    Schedule::Cron(CronExpr::new(expr).unwrap())
}

fn every(minutes: u64) -> Schedule {
    Schedule::Interval(ScheduleInterval::new(StdDuration::from_secs(minutes * 60)).unwrap())
}

#[test]
fn cron_validation() {
    assert!(CronExpr::new("15 3 * * *").is_ok());
    assert!(matches!(
        CronExpr::new("bad cron"),
        Err(DomainError::InvalidValue { .. })
    ));
    assert!(matches!(
        CronExpr::new("*/2 * * * *"),
        Err(DomainError::ScheduleTooFrequent {
            gap_secs: 120,
            min_secs: 300
        })
    ));
}

#[test]
fn next_fire_and_upcoming_for_cron() {
    let calc = NextFireCalculator::utc();
    let schedule = cron("15 3 * * *");
    let now = at(2026, 11, 26, 10, 0);
    assert_eq!(
        calc.next_after(&schedule, now),
        Some(at(2026, 11, 27, 3, 15))
    );
    assert_eq!(
        calc.upcoming(&schedule, now, 3),
        vec![
            at(2026, 11, 27, 3, 15),
            at(2026, 11, 28, 3, 15),
            at(2026, 11, 29, 3, 15)
        ]
    );
}

#[test]
fn cron_is_evaluated_in_the_calculator_time_zone() {
    let madrid_winter = TimeZone::fixed(Offset::from_seconds(3600).unwrap());
    let calc = NextFireCalculator::new(madrid_winter);
    // 03:15 local = 02:15 UTC.
    assert_eq!(
        calc.next_after(&cron("15 3 * * *"), at(2026, 11, 26, 10, 0)),
        Some(at(2026, 11, 27, 2, 15))
    );
}

#[test]
fn interval_and_manual() {
    let calc = NextFireCalculator::utc();
    let start = at(2026, 11, 26, 10, 0);
    assert_eq!(
        calc.upcoming(&every(30), start, 2),
        vec![at(2026, 11, 26, 10, 30), at(2026, 11, 26, 11, 0)]
    );
    assert_eq!(calc.next_after(&Schedule::Manual, start), None);
    assert!(calc.upcoming(&Schedule::Manual, start, 5).is_empty());
}

#[test]
fn nothing_due_waits() {
    let calc = NextFireCalculator::utc();
    let decision = calc.decide(
        &cron("15 3 * * *"),
        MisfirePolicy::RunOnce,
        at(2026, 11, 26, 3, 15),
        at(2026, 11, 26, 12, 0),
    );
    assert_eq!(
        decision,
        FireDecision::Wait {
            next: Some(at(2026, 11, 27, 3, 15))
        }
    );
    assert_eq!(
        calc.decide(
            &Schedule::Manual,
            MisfirePolicy::RunOnce,
            at(2026, 1, 1, 0, 0),
            at(2026, 11, 26, 0, 0)
        ),
        FireDecision::Wait { next: None }
    );
}

#[test]
fn on_time_fire() {
    let calc = NextFireCalculator::utc();
    let decision = calc.decide(
        &cron("15 3 * * *"),
        MisfirePolicy::Skip,
        at(2026, 11, 25, 3, 15),
        at(2026, 11, 26, 3, 15) + SignedDuration::from_secs(1),
    );
    assert_eq!(
        decision,
        FireDecision::Fire {
            scheduled_for: at(2026, 11, 26, 3, 15),
            missed: 0
        }
    );
}

#[test]
fn misfire_run_once_coalesces() {
    let calc = NextFireCalculator::utc();
    // The Mac slept from the 23rd to the 26th at noon: 3 fires were missed.
    let decision = calc.decide(
        &cron("15 3 * * *"),
        MisfirePolicy::RunOnce,
        at(2026, 11, 23, 3, 15),
        at(2026, 11, 26, 12, 0),
    );
    assert_eq!(
        decision,
        FireDecision::Fire {
            scheduled_for: at(2026, 11, 26, 3, 15),
            missed: 3
        }
    );
}

#[test]
fn misfire_skip_drops_missed_fires() {
    let calc = NextFireCalculator::utc();
    let decision = calc.decide(
        &cron("15 3 * * *"),
        MisfirePolicy::Skip,
        at(2026, 11, 23, 3, 15),
        at(2026, 11, 26, 12, 0),
    );
    assert_eq!(
        decision,
        FireDecision::SkipMissed {
            missed: 3,
            latest_missed: at(2026, 11, 26, 3, 15),
            next: Some(at(2026, 11, 27, 3, 15)),
        }
    );
}

#[test]
fn skip_still_fires_the_on_time_occurrence() {
    let calc = NextFireCalculator::utc();
    let decision = calc.decide(
        &every(60),
        MisfirePolicy::Skip,
        at(2026, 11, 26, 7, 0),
        at(2026, 11, 26, 10, 0) + SignedDuration::from_secs(30),
    );
    assert_eq!(
        decision,
        FireDecision::Fire {
            scheduled_for: at(2026, 11, 26, 10, 0),
            missed: 2
        }
    );
}

#[test]
fn interval_misfire() {
    let calc = NextFireCalculator::utc();
    let schedule = every(60);
    let last = at(2026, 11, 26, 0, 0);
    let now = at(2026, 11, 26, 5, 30);
    assert_eq!(
        calc.decide(&schedule, MisfirePolicy::RunOnce, last, now),
        FireDecision::Fire {
            scheduled_for: at(2026, 11, 26, 5, 0),
            missed: 5
        }
    );
    assert_eq!(
        calc.decide(&schedule, MisfirePolicy::Skip, last, now),
        FireDecision::SkipMissed {
            missed: 5,
            latest_missed: at(2026, 11, 26, 5, 0),
            next: Some(at(2026, 11, 26, 6, 0)),
        }
    );
}

#[test]
fn grace_is_configurable() {
    let calc = NextFireCalculator::utc().with_grace(SignedDuration::from_mins(10));
    let decision = calc.decide(
        &cron("0 * * * *"),
        MisfirePolicy::Skip,
        at(2026, 11, 26, 9, 0),
        at(2026, 11, 26, 10, 5),
    );
    assert_eq!(
        decision,
        FireDecision::Fire {
            scheduled_for: at(2026, 11, 26, 10, 0),
            missed: 0
        }
    );
}

/// The fall-back night (2026-10-25, 03:00 CEST → 02:00 CET): a decision never fires "in
/// the future", and `Skip` keeps skipping the fires missed while the Mac slept.
#[test]
fn fall_back_night_never_schedules_a_fire_in_the_future() {
    let calc = NextFireCalculator::new(cet());
    for expr in ["0 * * * *", "30 2 * * *"] {
        let schedule = cron(expr);
        let last_fire = at(2026, 10, 23, 22, 0);
        let mut now = at(2026, 10, 24, 22, 0);
        while now <= at(2026, 10, 25, 3, 0) {
            for policy in [MisfirePolicy::RunOnce, MisfirePolicy::Skip] {
                match calc.decide(&schedule, policy, last_fire, now) {
                    FireDecision::Fire { scheduled_for, .. } => {
                        assert!(
                            scheduled_for <= now,
                            "{expr} at {now}: fire scheduled for {scheduled_for}"
                        );
                        assert!(
                            policy == MisfirePolicy::RunOnce
                                || now - scheduled_for <= SignedDuration::from_secs(60),
                            "{expr} at {now}: Skip fired a missed fire ({scheduled_for})"
                        );
                    }
                    FireDecision::SkipMissed { latest_missed, .. } => {
                        assert!(latest_missed <= now, "{expr} at {now}");
                    }
                    FireDecision::Wait { .. } => {}
                }
            }
            now += SignedDuration::from_mins(5);
        }
    }
}
