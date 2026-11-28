//! When a schedule fires next, and what to do with missed fires (SDD §10.1).

use chrono::{DateTime, TimeDelta, TimeZone, Utc};

use crate::tasks::{MisfirePolicy, Schedule};

/// What the scheduler must do for a plan at `now`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireDecision {
    /// Nothing is due. `next` is the next fire (`None` for manual schedules).
    Wait { next: Option<DateTime<Utc>> },
    /// Run now. `scheduled_for` is the latest due fire (record it as the new `last_fire`);
    /// `missed` counts due fires that were not run on time and are coalesced into this one.
    Fire {
        scheduled_for: DateTime<Utc>,
        missed: u32,
    },
    /// `MisfirePolicy::Skip`: the missed fires are dropped. Record `latest_missed` as the new
    /// `last_fire` and wait for `next`.
    SkipMissed {
        missed: u32,
        latest_missed: DateTime<Utc>,
        next: Option<DateTime<Utc>>,
    },
}

/// Computes fire times of a [`Schedule`]. Cron expressions are evaluated in the calculator's
/// time zone (e.g. `chrono::Local` in the app, `Utc` in tests); inputs and outputs are UTC.
/// It never reads the clock: `now` is always a parameter.
#[derive(Debug, Clone, Copy)]
pub struct NextFireCalculator<Tz: TimeZone = Utc> {
    tz: Tz,
    grace: TimeDelta,
}

impl NextFireCalculator<Utc> {
    #[must_use]
    pub const fn utc() -> Self {
        Self {
            tz: Utc,
            grace: Self::DEFAULT_GRACE,
        }
    }
}

impl<Tz: TimeZone> NextFireCalculator<Tz> {
    /// A due fire at most this late is "on time", not a misfire.
    pub const DEFAULT_GRACE: TimeDelta = TimeDelta::seconds(60);
    /// Upper bound when counting missed fires.
    pub const MAX_COUNTED_MISSES: u32 = 10_000;

    #[must_use]
    pub const fn new(tz: Tz) -> Self {
        Self {
            tz,
            grace: Self::DEFAULT_GRACE,
        }
    }

    /// The time zone cron expressions (and the calendar periods of retention) use.
    #[must_use]
    pub const fn time_zone(&self) -> &Tz {
        &self.tz
    }

    /// Changes the on-time tolerance (negative values are treated as zero).
    #[must_use]
    pub fn with_grace(mut self, grace: TimeDelta) -> Self {
        self.grace = grace.max(TimeDelta::zero());
        self
    }

    /// First fire strictly after `after`. For intervals it is `after + interval` (pass the
    /// last fire as `after`). `None` for manual schedules.
    #[must_use]
    pub fn next_after(&self, schedule: &Schedule, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match schedule {
            // «Al conectarlo» fires on the mount of its volume, never by time.
            Schedule::Manual | Schedule::WhenConnected { .. } => None,
            Schedule::Interval(every) => {
                let every = TimeDelta::from_std(every.get()).ok()?;
                after.checked_add_signed(every)
            }
            Schedule::Cron(cron) => cron
                .next_after(&after.with_timezone(&self.tz))
                .map(|t| t.with_timezone(&Utc)),
        }
    }

    /// The next `count` fires after `after` (schedule preview).
    #[must_use]
    pub fn upcoming(
        &self,
        schedule: &Schedule,
        after: DateTime<Utc>,
        count: usize,
    ) -> Vec<DateTime<Utc>> {
        let mut out = Vec::with_capacity(count.min(64));
        let mut cursor = after;
        while out.len() < count {
            let Some(next) = self.next_after(schedule, cursor) else {
                break;
            };
            out.push(next);
            cursor = next;
        }
        out
    }

    /// Decides whether to fire at `now`. `last_fire` is the last fire time recorded for the
    /// plan, or the moment its schedule became active if it never fired.
    ///
    /// Due fires are those in `(last_fire, now]`. If the latest one is within the grace
    /// period it fires on time (older ones count as `missed`). Otherwise it is a misfire:
    /// `RunOnce` fires once for all of them, `Skip` drops them.
    #[must_use]
    pub fn decide(
        &self,
        schedule: &Schedule,
        policy: MisfirePolicy,
        last_fire: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> FireDecision {
        let Some(first_due) = self.next_after(schedule, last_fire) else {
            return FireDecision::Wait { next: None };
        };
        if first_due > now {
            return FireDecision::Wait {
                next: Some(first_due),
            };
        }
        let (latest, due_count) = self.latest_due(schedule, last_fire, first_due, now);
        let on_time = now - latest <= self.grace;
        if on_time {
            return FireDecision::Fire {
                scheduled_for: latest,
                missed: due_count.saturating_sub(1),
            };
        }
        match policy {
            MisfirePolicy::RunOnce => FireDecision::Fire {
                scheduled_for: latest,
                missed: due_count,
            },
            MisfirePolicy::Skip => FireDecision::SkipMissed {
                missed: due_count,
                latest_missed: latest,
                next: self.next_after(schedule, latest),
            },
        }
    }

    /// Latest due fire in `(last_fire, now]` and how many there are (capped).
    fn latest_due(
        &self,
        schedule: &Schedule,
        last_fire: DateTime<Utc>,
        first_due: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> (DateTime<Utc>, u32) {
        match schedule {
            Schedule::Interval(every) => {
                let step = every.get().as_secs().max(1);
                let elapsed = u64::try_from((now - last_fire).num_seconds()).unwrap_or(0);
                let count = elapsed / step;
                let latest = i64::try_from(count.saturating_mul(step))
                    .ok()
                    .and_then(|secs| last_fire.checked_add_signed(TimeDelta::seconds(secs)))
                    .unwrap_or(first_due);
                let count = u32::try_from(count)
                    .unwrap_or(u32::MAX)
                    .min(Self::MAX_COUNTED_MISSES);
                (latest, count)
            }
            Schedule::Cron(cron) => {
                let mut count = 1u32;
                let mut cursor = first_due;
                while count < Self::MAX_COUNTED_MISSES {
                    match self.next_after(schedule, cursor) {
                        Some(next) if next <= now => {
                            count += 1;
                            cursor = next;
                        }
                        _ => break,
                    }
                }
                // On the fall-back night an ambiguous wall time may resolve to its second
                // pass, which is still in the future: never report a fire after `now`.
                let latest = cron
                    .previous_at_or_before(&now.with_timezone(&self.tz))
                    .map(|t| t.with_timezone(&Utc))
                    .filter(|t| *t <= now)
                    .map_or(cursor, |t| t.max(cursor));
                (latest, count)
            }
            Schedule::Manual | Schedule::WhenConnected { .. } => (first_due, 0),
        }
    }
}

impl Default for NextFireCalculator<Utc> {
    fn default() -> Self {
        Self::utc()
    }
}
