//! The calendar of this equipment: fire times, previews and GFS retention in the **current**
//! system time zone. It is read again on every call (jiff caches it), so a laptop that moves
//! to another zone follows it without restarting Arka, as `chrono::Local` did.

use arka_application::FireCalendar;
use arka_domain::catalog::BackupVersion;
use arka_domain::services::{FireDecision, NextFireCalculator, RetentionDecision};
use arka_domain::shared::{DestinationId, VersionId};
use arka_domain::tasks::{MisfirePolicy, RetentionPolicy, Schedule};
use arka_time::{TimeZone, Timestamp};

/// See the module docs.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemCalendar;

impl SystemCalendar {
    fn now_calculator() -> NextFireCalculator {
        NextFireCalculator::new(TimeZone::system())
    }

    /// [`NextFireCalculator::decide`] in the current zone.
    #[must_use]
    pub fn decide(
        schedule: &Schedule,
        policy: MisfirePolicy,
        last_fire: Timestamp,
        now: Timestamp,
    ) -> FireDecision {
        Self::now_calculator().decide(schedule, policy, last_fire, now)
    }
}

impl FireCalendar for SystemCalendar {
    fn upcoming(&self, schedule: &Schedule, after: Timestamp, count: usize) -> Vec<Timestamp> {
        Self::now_calculator().upcoming(schedule, after, count)
    }

    fn retention(
        &self,
        policy: &RetentionPolicy,
        versions: &[BackupVersion],
        now: Timestamp,
        just_created: Option<VersionId>,
    ) -> RetentionDecision {
        FireCalendar::retention(&Self::now_calculator(), policy, versions, now, just_created)
    }

    fn destination_retention(
        &self,
        policy: &RetentionPolicy,
        versions: &[BackupVersion],
        destination: DestinationId,
        is_primary: bool,
        now: Timestamp,
        just_created: Option<VersionId>,
    ) -> RetentionDecision {
        FireCalendar::destination_retention(
            &Self::now_calculator(),
            policy,
            versions,
            destination,
            is_primary,
            now,
            just_created,
        )
    }
}
