//! Estimated completion is stage-weighted; byte counters remain physical work counters.

use arka_domain::execution::RunPhase;

pub(super) fn completion(phase: RunPhase, files: bool, done: u64, total: Option<u64>) -> u16 {
    let (start, end): (u16, u16) = match phase {
        RunPhase::Preparing => (0, 0),
        RunPhase::Extracting if files => (0, 6000),
        RunPhase::Extracting => (0, 3000),
        RunPhase::Compressing if files => (0, 6000),
        RunPhase::Compressing => (3000, 6000),
        RunPhase::Verifying => (6000, 8500),
        RunPhase::Storing => (8500, 9900),
        RunPhase::Cataloging | RunPhase::Retention | RunPhase::Cleanup => (9900, 9900),
    };
    let fraction = total.filter(|t| *t > 0).map_or(0, |total| {
        u16::try_from(u128::from(done.min(total)) * u128::from(end - start) / u128::from(total))
            .unwrap_or(0)
    });
    start + fraction
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_work_estimates_cannot_cross_the_next_stage() {
        assert_eq!(completion(RunPhase::Extracting, true, 200, Some(100)), 6000);
        assert_eq!(completion(RunPhase::Verifying, true, 0, Some(400)), 6000);
        assert_eq!(completion(RunPhase::Verifying, true, 400, Some(400)), 8500);
        assert_eq!(completion(RunPhase::Storing, true, 0, Some(10)), 8500);
        assert_eq!(completion(RunPhase::Storing, true, 10, Some(10)), 9900);
        assert_eq!(completion(RunPhase::Extracting, true, 0, Some(0)), 0);
    }
}
