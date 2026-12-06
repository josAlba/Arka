//! State of a resource → Mac line (SDD §14.3), derived from the read model. Pure.

use arka_domain::execution::RunState;
use arka_domain::inventory::ServerHealth;
use arka_time::{SignedDuration, Timestamp};

use crate::dto::LineState;

/// "Pending" when the next run is closer than this.
pub const PENDING_WINDOW: SignedDuration = SignedDuration::from_mins(5);

/// Everything the line state depends on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineFacts {
    pub enabled: bool,
    /// State of the non-terminal run of the plan, if any.
    pub active_run: Option<RunState>,
    pub server_health: ServerHealth,
    /// Outcome of the last finished run: `Some(true)` failed, `Some(false)` succeeded.
    pub last_run_failed: Option<bool>,
    /// The last run succeeded with warnings (files that vanished during the copy).
    pub last_run_warnings: bool,
    /// The last retention could not fit `max_total_size`.
    pub quota_exceeded: bool,
    /// Stored versions found corrupt or missing by the verification (RF-22).
    pub damaged_versions: u32,
    /// When the last successful copy finished (`None`: never).
    pub last_success_at: Option<Timestamp>,
    /// Expected time between runs (interval, or gap between cron fires).
    pub expected_interval: Option<SignedDuration>,
    pub next_run_at: Option<Timestamp>,
    pub now: Timestamp,
}

/// Derives the line state. Rules, first match wins:
///
/// 1. **Copying**: a run is `Running` or `Cancelling` (still moving data or cleaning up).
/// 2. **Warning**: the run is `Retrying`.
/// 3. **Disabled**: `enabled = false`.
/// 4. **Error**: the last finished run failed.
/// 5. **Offline**: the health probe says `Offline`.
/// 6. **Warning**: the last version has warnings, the retention quota is exceeded, a stored
///    version is corrupt or missing, or the last good copy is older than 2× the expected
///    interval.
/// 7. **Pending**: never copied yet, a run is `Queued`, or the next run is < 5 min away.
/// 8. **Healthy** otherwise (enabled, last copy correct, server reachable).
#[must_use]
pub fn line_state(f: &LineFacts) -> LineState {
    match f.active_run {
        Some(RunState::Running | RunState::Cancelling) => return LineState::Copying,
        Some(RunState::Retrying) => return LineState::Warning,
        _ => {}
    }
    if !f.enabled {
        return LineState::Disabled;
    }
    if f.last_run_failed == Some(true) {
        return LineState::Error;
    }
    if f.server_health == ServerHealth::Offline {
        return LineState::Offline;
    }
    let stale = match (f.last_success_at, f.expected_interval) {
        (Some(at), Some(interval)) => f.now - at > interval * 2,
        _ => false,
    };
    if f.last_run_warnings || f.quota_exceeded || f.damaged_versions > 0 || stale {
        return LineState::Warning;
    }
    let next_soon = f
        .next_run_at
        .is_some_and(|next| next - f.now < PENDING_WINDOW);
    if f.last_success_at.is_none() || f.active_run == Some(RunState::Queued) || next_soon {
        return LineState::Pending;
    }
    LineState::Healthy
}

/// Priority of the aggregated line of a collapsed server: restoring > copying > error > offline >
/// warning > pending > healthy > disabled (SDD §14.3; offline and pending placed as in the
/// UI, `ui/src/features/schematic/model/lineStates.ts`).
pub const AGGREGATE_PRIORITY: [LineState; 8] = [
    LineState::Restoring,
    LineState::Copying,
    LineState::Error,
    LineState::Offline,
    LineState::Warning,
    LineState::Pending,
    LineState::Healthy,
    LineState::Disabled,
];

/// The most relevant state of several lines (`Disabled` when there are none).
#[must_use]
pub fn aggregate_line_state(states: impl IntoIterator<Item = LineState>) -> LineState {
    let rank = |s: LineState| {
        AGGREGATE_PRIORITY
            .iter()
            .position(|p| *p == s)
            .unwrap_or(AGGREGATE_PRIORITY.len())
    };
    states
        .into_iter()
        .min_by_key(|s| rank(*s))
        .unwrap_or(LineState::Disabled)
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    fn now() -> Timestamp {
        arka_time::utc_at(2026, 11, 26, 12, 0, 0).unwrap()
    }

    /// Enabled, online, last daily copy 2 h ago, next run in 13 h: healthy.
    fn healthy() -> LineFacts {
        LineFacts {
            enabled: true,
            active_run: None,
            server_health: ServerHealth::Online,
            last_run_failed: Some(false),
            last_run_warnings: false,
            quota_exceeded: false,
            damaged_versions: 0,
            last_success_at: Some(now() - SignedDuration::from_hours(2)),
            expected_interval: Some(SignedDuration::from_hours(24)),
            next_run_at: Some(now() + SignedDuration::from_hours(13)),
            now: now(),
        }
    }

    fn with(change: impl FnOnce(&mut LineFacts)) -> LineState {
        let mut f = healthy();
        change(&mut f);
        line_state(&f)
    }

    #[test]
    fn healthy_baseline() {
        assert_eq!(line_state(&healthy()), LineState::Healthy);
        assert_eq!(
            with(|f| f.server_health = ServerHealth::Unknown),
            LineState::Healthy
        );
        assert_eq!(
            with(|f| f.server_health = ServerHealth::Degraded),
            LineState::Healthy
        );
        assert_eq!(
            with(|f| f.next_run_at = None),
            LineState::Healthy,
            "manual plan"
        );
        assert_eq!(with(|f| f.expected_interval = None), LineState::Healthy);
    }

    #[test]
    fn copying_while_running_or_cleaning_up() {
        for state in [RunState::Running, RunState::Cancelling] {
            assert_eq!(with(|f| f.active_run = Some(state)), LineState::Copying);
            // Wins over everything else.
            assert_eq!(
                with(|f| {
                    f.active_run = Some(state);
                    f.enabled = false;
                    f.last_run_failed = Some(true);
                    f.server_health = ServerHealth::Offline;
                }),
                LineState::Copying
            );
        }
    }

    #[test]
    fn retrying_is_a_warning_even_if_disabled_or_failed() {
        assert_eq!(
            with(|f| f.active_run = Some(RunState::Retrying)),
            LineState::Warning
        );
        assert_eq!(
            with(|f| {
                f.active_run = Some(RunState::Retrying);
                f.enabled = false;
                f.last_run_failed = Some(true);
            }),
            LineState::Warning
        );
    }

    #[test]
    fn disabled_wins_over_errors_and_offline() {
        assert_eq!(with(|f| f.enabled = false), LineState::Disabled);
        assert_eq!(
            with(|f| {
                f.enabled = false;
                f.last_run_failed = Some(true);
                f.server_health = ServerHealth::Offline;
                f.quota_exceeded = true;
            }),
            LineState::Disabled
        );
        assert_eq!(
            with(|f| {
                f.enabled = false;
                f.active_run = Some(RunState::Queued);
            }),
            LineState::Disabled,
            "a queued run is not copying yet"
        );
    }

    #[test]
    fn error_when_last_run_failed() {
        assert_eq!(with(|f| f.last_run_failed = Some(true)), LineState::Error);
        assert_eq!(
            with(|f| {
                f.last_run_failed = Some(true);
                f.server_health = ServerHealth::Offline;
                f.last_run_warnings = true;
                f.next_run_at = Some(now() + SignedDuration::from_mins(1));
            }),
            LineState::Error,
            "error before offline, warning and pending"
        );
        assert_eq!(
            with(|f| {
                f.last_run_failed = Some(true);
                f.last_success_at = None;
            }),
            LineState::Error,
            "a first run that failed is an error, not pending"
        );
    }

    #[test]
    fn offline_when_probe_says_so() {
        assert_eq!(
            with(|f| f.server_health = ServerHealth::Offline),
            LineState::Offline
        );
        assert_eq!(
            with(|f| {
                f.server_health = ServerHealth::Offline;
                f.quota_exceeded = true;
                f.last_success_at = None;
            }),
            LineState::Offline,
            "offline before warning and pending"
        );
    }

    #[test]
    fn warning_conditions() {
        assert_eq!(with(|f| f.last_run_warnings = true), LineState::Warning);
        assert_eq!(with(|f| f.quota_exceeded = true), LineState::Warning);
        assert_eq!(with(|f| f.damaged_versions = 1), LineState::Warning);
        // Stale: more than 2× the interval since the last good copy.
        assert_eq!(
            with(|f| f.last_success_at = Some(now() - SignedDuration::from_hours(49))),
            LineState::Warning
        );
        assert_eq!(
            with(|f| f.last_success_at = Some(now() - SignedDuration::from_hours(48))),
            LineState::Healthy,
            "exactly 2× is not stale yet"
        );
        assert_eq!(
            with(|f| {
                f.last_success_at = Some(now() - SignedDuration::from_hours(720));
                f.expected_interval = None;
            }),
            LineState::Healthy,
            "manual plans are never stale"
        );
        assert_eq!(
            with(|f| {
                f.quota_exceeded = true;
                f.next_run_at = Some(now() + SignedDuration::from_mins(1));
            }),
            LineState::Warning,
            "warning before pending"
        );
    }

    #[test]
    fn pending_conditions() {
        assert_eq!(
            with(|f| {
                f.last_success_at = None;
                f.last_run_failed = None;
            }),
            LineState::Pending,
            "enabled and never copied"
        );
        assert_eq!(
            with(|f| f.active_run = Some(RunState::Queued)),
            LineState::Pending
        );
        assert_eq!(
            with(|f| f.next_run_at = Some(now() + SignedDuration::from_mins(4))),
            LineState::Pending
        );
        assert_eq!(
            with(|f| f.next_run_at = Some(now() + SignedDuration::from_mins(5))),
            LineState::Healthy,
            "the window is strictly < 5 min"
        );
        assert_eq!(
            with(|f| f.next_run_at = Some(now() - SignedDuration::from_mins(1))),
            LineState::Pending,
            "an overdue fire is imminent"
        );
    }

    #[test]
    fn terminal_active_states_are_ignored() {
        for state in [
            RunState::Succeeded,
            RunState::Failed,
            RunState::Cancelled,
            RunState::Skipped,
        ] {
            assert_eq!(with(|f| f.active_run = Some(state)), LineState::Healthy);
        }
    }

    #[test]
    fn aggregation_follows_priority() {
        use LineState::*;
        assert_eq!(aggregate_line_state([]), Disabled);
        assert_eq!(aggregate_line_state([Healthy, Copying, Error]), Copying);
        assert_eq!(aggregate_line_state([Healthy, Error, Offline]), Error);
        assert_eq!(aggregate_line_state([Warning, Offline]), Offline);
        assert_eq!(aggregate_line_state([Pending, Warning, Healthy]), Warning);
        assert_eq!(aggregate_line_state([Healthy, Pending]), Pending);
        assert_eq!(aggregate_line_state([Disabled, Healthy]), Healthy);
        assert_eq!(aggregate_line_state([Disabled, Disabled]), Disabled);
        // Every pair respects the table order.
        for (i, a) in AGGREGATE_PRIORITY.iter().enumerate() {
            for b in &AGGREGATE_PRIORITY[i..] {
                assert_eq!(aggregate_line_state([*b, *a]), *a);
            }
        }
    }
}
