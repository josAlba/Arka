//! `SpaceWatch`: what Arka knows of the free space of one subject (a server, this computer
//! or a destination) and whether it is watched at all (SDD §10.9).
//!
//! `observe` assesses every measured path against its previous level and emits
//! `SpaceLevelChanged` **only** on a transition that involves `Low` or `Critical`; a path that
//! cannot be measured keeps its last level and measure (a disconnected volume shows its last
//! measure with its date). Every observation emits `SpaceObserved` (the read model `rm_space`;
//! not written to the activity log).

use arka_time::Timestamp;

use super::{
    LowSpacePolicy, Shortfall, SpaceAssessor, SpaceEvent, SpaceLevel, SpacePath, SpaceReading,
    SpaceSubject, SpaceUnavailable, UpcomingCopy,
};
use crate::DomainEvent;
use crate::shared::DomainError;

/// The state of one watched path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchedPath {
    pub path: SpacePath,
    pub level: SpaceLevel,
    /// The last measure (kept while the path cannot be measured).
    pub reading: Option<SpaceReading>,
    /// Why the last attempt could not measure it.
    pub unavailable: Option<SpaceUnavailable>,
    pub shortfall: Option<Shortfall>,
    /// When `reading` was taken.
    pub measured_at: Option<Timestamp>,
}

/// One path of an observation: its measure (or why there is none) and the copies due on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathObservation {
    pub path: SpacePath,
    pub result: Result<SpaceReading, SpaceUnavailable>,
    pub upcoming: Vec<UpcomingCopy>,
}

impl PathObservation {
    #[must_use]
    pub const fn measured(path: SpacePath, reading: SpaceReading) -> Self {
        Self {
            path,
            result: Ok(reading),
            upcoming: Vec::new(),
        }
    }

    #[must_use]
    pub const fn unavailable(path: SpacePath, reason: SpaceUnavailable) -> Self {
        Self {
            path,
            result: Err(reason),
            upcoming: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_upcoming(mut self, upcoming: Vec<UpcomingCopy>) -> Self {
        self.upcoming = upcoming;
        self
    }
}

/// See the module docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceWatch {
    subject: SpaceSubject,
    enabled: bool,
    /// `None`: the global thresholds of the settings.
    policy: Option<LowSpacePolicy>,
    paths: Vec<WatchedPath>,
    observed_at: Option<Timestamp>,
    version: u64,
    events: Vec<DomainEvent>,
}

/// The stored fields of a [`SpaceWatch`] (rehydration).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceWatchParts {
    pub subject: SpaceSubject,
    pub enabled: bool,
    pub policy: Option<LowSpacePolicy>,
    pub paths: Vec<WatchedPath>,
    pub observed_at: Option<Timestamp>,
    pub version: u64,
}

impl SpaceWatch {
    /// A subject never configured: watched, with the global thresholds.
    #[must_use]
    pub const fn new(subject: SpaceSubject) -> Self {
        Self {
            subject,
            enabled: true,
            policy: None,
            paths: Vec::new(),
            observed_at: None,
            version: 0,
            events: Vec::new(),
        }
    }

    /// Rehydrates a stored watch (no events).
    #[must_use]
    pub fn restore(parts: SpaceWatchParts) -> Self {
        Self {
            subject: parts.subject,
            enabled: parts.enabled,
            policy: parts.policy,
            paths: parts.paths,
            observed_at: parts.observed_at,
            version: parts.version,
            events: Vec::new(),
        }
    }

    #[must_use]
    pub const fn subject(&self) -> SpaceSubject {
        self.subject
    }

    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    #[must_use]
    pub const fn policy(&self) -> Option<LowSpacePolicy> {
        self.policy
    }

    /// The override, or the global thresholds.
    #[must_use]
    pub fn effective_policy(&self, global: &LowSpacePolicy) -> LowSpacePolicy {
        self.policy.unwrap_or(*global)
    }

    #[must_use]
    pub fn paths(&self) -> &[WatchedPath] {
        &self.paths
    }

    #[must_use]
    pub const fn observed_at(&self) -> Option<Timestamp> {
        self.observed_at
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    pub const fn set_version(&mut self, version: u64) {
        self.version = version;
    }

    /// The worst level of its paths.
    #[must_use]
    pub fn worst(&self) -> SpaceLevel {
        self.paths
            .iter()
            .map(|p| p.level)
            .max_by_key(|l| l.rank())
            .unwrap_or_default()
    }

    pub fn pull_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut self.events)
    }

    fn emit(&mut self, event: SpaceEvent) {
        self.events.push(DomainEvent::Space(event));
    }

    /// Paths that were `Low` or `Critical` stop being watched: their alerts resolve.
    fn forget(&mut self, path: &WatchedPath, now: Timestamp) {
        if path.level.is_alarm() {
            self.emit(SpaceEvent::SpaceLevelChanged {
                subject: self.subject,
                path: path.path.clone(),
                from: path.level,
                to: SpaceLevel::Unknown,
                free: path.reading.map(|r| r.free()),
                total: path.reading.and_then(|r| r.total()),
                shortfall: None,
                occurred_at: now,
            });
        }
    }

    /// Turns the watch on or off and sets (or clears) the override. Turning it off forgets
    /// every path (their alerts resolve) and no connection is opened for it any more.
    /// Returns `false` when nothing changed.
    pub fn configure(
        &mut self,
        enabled: bool,
        policy: Option<LowSpacePolicy>,
        now: Timestamp,
    ) -> bool {
        if self.enabled == enabled && self.policy == policy {
            return false;
        }
        self.enabled = enabled;
        self.policy = policy;
        if !enabled {
            let paths = std::mem::take(&mut self.paths);
            for path in &paths {
                self.forget(path, now);
            }
        }
        self.emit(SpaceEvent::SpaceWatchChanged {
            subject: self.subject,
            enabled,
            policy,
            occurred_at: now,
        });
        true
    }

    /// A complete observation of the subject: every path it has (a path that is not in it
    /// is no longer watched). See the module docs.
    pub fn observe(
        &mut self,
        observations: Vec<PathObservation>,
        global: &LowSpacePolicy,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        if !self.enabled {
            return Err(DomainError::InvalidTransition {
                from: "disabled",
                action: "observe space",
            });
        }
        if self.observed_at.is_some_and(|last| now < last) {
            return Err(DomainError::invalid(
                "space_observation",
                "older than the last one",
            ));
        }
        let policy = self.effective_policy(global);
        let previous = std::mem::take(&mut self.paths);
        let mut paths: Vec<WatchedPath> = Vec::with_capacity(observations.len());
        for obs in observations {
            if paths.iter().any(|p| p.path == obs.path) {
                continue;
            }
            let before = previous.iter().find(|p| p.path == obs.path);
            let from = before.map_or(SpaceLevel::Unknown, |p| p.level);
            let watched = match obs.result {
                Ok(reading) => {
                    let a = SpaceAssessor::assess(&policy, from, reading, &obs.upcoming);
                    if a.level != from && (a.level.is_alarm() || from.is_alarm()) {
                        self.emit(SpaceEvent::SpaceLevelChanged {
                            subject: self.subject,
                            path: obs.path.clone(),
                            from,
                            to: a.level,
                            free: Some(reading.free()),
                            total: reading.total(),
                            shortfall: a.shortfall.clone(),
                            occurred_at: now,
                        });
                    }
                    WatchedPath {
                        path: obs.path,
                        level: a.level,
                        reading: Some(reading),
                        unavailable: None,
                        shortfall: a.shortfall,
                        measured_at: Some(now),
                    }
                }
                Err(reason) => WatchedPath {
                    path: obs.path,
                    level: from,
                    reading: before.and_then(|p| p.reading),
                    unavailable: Some(reason),
                    shortfall: before.and_then(|p| p.shortfall.clone()),
                    measured_at: before.and_then(|p| p.measured_at),
                },
            };
            paths.push(watched);
        }
        for gone in previous
            .iter()
            .filter(|p| !paths.iter().any(|n| n.path == p.path))
        {
            self.forget(gone, now);
        }
        self.paths = paths;
        self.observed_at = Some(now);
        self.emit(SpaceEvent::SpaceObserved {
            subject: self.subject,
            paths: self.paths.clone(),
            occurred_at: now,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use arka_time::SignedDuration;

    use super::*;
    use crate::shared::{ByteSize, ServerId};

    const GB: u64 = 1_000_000_000;

    fn path(p: &str) -> SpacePath {
        SpacePath::new(p).unwrap()
    }

    fn free(gb: u64) -> PathObservation {
        PathObservation::measured(
            path("/var"),
            SpaceReading::new(Some(ByteSize::new(100 * GB)), ByteSize::new(gb * GB)).unwrap(),
        )
    }

    fn changes(watch: &mut SpaceWatch) -> Vec<(SpaceLevel, SpaceLevel)> {
        watch
            .pull_events()
            .into_iter()
            .filter_map(|e| match e {
                DomainEvent::Space(SpaceEvent::SpaceLevelChanged { from, to, .. }) => {
                    Some((from, to))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn only_alarm_transitions_are_events() {
        let mut w = SpaceWatch::new(SpaceSubject::Server(ServerId::new()));
        let global = LowSpacePolicy::default();
        let t = Timestamp::now();
        w.observe(vec![free(50)], &global, t).unwrap();
        assert!(changes(&mut w).is_empty(), "Unknown → Ok is not an event");
        w.observe(vec![free(49)], &global, t).unwrap();
        assert!(changes(&mut w).is_empty());
        w.observe(vec![free(8)], &global, t).unwrap();
        assert_eq!(changes(&mut w), vec![(SpaceLevel::Ok, SpaceLevel::Low)]);
        w.observe(vec![free(11)], &global, t).unwrap();
        assert!(changes(&mut w).is_empty(), "inside the margin");
        w.observe(vec![free(3)], &global, t).unwrap();
        assert_eq!(
            changes(&mut w),
            vec![(SpaceLevel::Low, SpaceLevel::Critical)]
        );
        w.observe(vec![free(40)], &global, t).unwrap();
        assert_eq!(
            changes(&mut w),
            vec![(SpaceLevel::Critical, SpaceLevel::Ok)]
        );
        assert_eq!(w.worst(), SpaceLevel::Ok);
    }

    #[test]
    fn an_unavailable_path_keeps_its_last_measure() {
        let mut w = SpaceWatch::new(SpaceSubject::ThisMac);
        let global = LowSpacePolicy::default();
        let t = Timestamp::now();
        w.observe(vec![free(8)], &global, t).unwrap();
        w.pull_events();
        w.observe(
            vec![PathObservation::unavailable(
                path("/var"),
                SpaceUnavailable::Disconnected,
            )],
            &global,
            t + SignedDuration::from_mins(1),
        )
        .unwrap();
        assert!(changes(&mut w).is_empty());
        let p = &w.paths()[0];
        assert_eq!(p.level, SpaceLevel::Low);
        assert_eq!(p.reading.unwrap().free(), ByteSize::new(8 * GB));
        assert_eq!(p.measured_at, Some(t));
        assert_eq!(p.unavailable, Some(SpaceUnavailable::Disconnected));
    }

    #[test]
    fn forgotten_paths_and_disabling_resolve_the_alarms() {
        let mut w = SpaceWatch::new(SpaceSubject::Server(ServerId::new()));
        let global = LowSpacePolicy::default();
        let t = Timestamp::now();
        w.observe(vec![free(8)], &global, t).unwrap();
        w.pull_events();
        // The path is not in the next observation (its task was deleted).
        w.observe(Vec::new(), &global, t).unwrap();
        assert_eq!(
            changes(&mut w),
            vec![(SpaceLevel::Low, SpaceLevel::Unknown)]
        );
        w.observe(vec![free(2)], &global, t).unwrap();
        w.pull_events();
        assert!(w.configure(false, None, t));
        assert_eq!(
            changes(&mut w),
            vec![(SpaceLevel::Critical, SpaceLevel::Unknown)]
        );
        assert!(w.paths().is_empty());
        assert!(!w.configure(false, None, t), "unchanged");
        assert!(w.observe(vec![free(50)], &global, t).is_err());
    }

    #[test]
    fn the_override_and_the_order_of_observations() {
        let mut w = SpaceWatch::new(SpaceSubject::Server(ServerId::new()));
        let global = LowSpacePolicy::default();
        let strict = LowSpacePolicy::new(
            super::super::SpaceThreshold::new(60, ByteSize::ZERO).unwrap(),
            super::super::SpaceThreshold::new(5, ByteSize::ZERO).unwrap(),
        )
        .unwrap();
        let t = Timestamp::now();
        assert!(w.configure(true, Some(strict), t));
        w.pull_events();
        w.observe(vec![free(50)], &global, t).unwrap();
        assert_eq!(
            changes(&mut w),
            vec![(SpaceLevel::Unknown, SpaceLevel::Low)]
        );
        assert!(
            w.observe(vec![free(50)], &global, t - SignedDuration::from_secs(1))
                .is_err()
        );
    }
}
