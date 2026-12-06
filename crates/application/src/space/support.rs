//! Shared by the space handlers: recording an observation and the DTO of a subject.

use arka_domain::ops::{
    LowSpacePolicy, PathObservation, SpaceLevel, SpaceSubject, SpaceWatch, WatchedPath,
};
use arka_time::{SignedDuration, Timestamp};

use super::SpaceContext;
use super::dto::{
    LowSpacePolicyDto, ShortfallDto, SpacePathDto, SpaceSubjectDto, SpaceUnavailableDto,
};
use crate::dto::timestamp;
use crate::error::AppError;
use crate::ports::RepoError;

/// An unchanged observation is still saved this often (its date stays fresh in the panel).
pub const REFRESH_EVERY: SignedDuration = SignedDuration::from_mins(15);

/// Whether two observations differ in something the user sees: a path, a level, a reason,
/// the copies that do not fit, or the free space by more than 1 % of the volume (or 100 MB).
fn material(before: &[WatchedPath], after: &[WatchedPath]) -> bool {
    if before.len() != after.len() {
        return true;
    }
    before.iter().zip(after).any(|(a, b)| {
        if a.path != b.path
            || a.level != b.level
            || a.unavailable != b.unavailable
            || a.shortfall != b.shortfall
        {
            return true;
        }
        match (a.reading, b.reading) {
            (Some(x), Some(y)) => {
                let delta = x.free().bytes().abs_diff(y.free().bytes());
                let total = y.total().map_or(0, |t| t.bytes());
                delta > (total / 100).max(100_000_000)
            }
            (None, None) => false,
            _ => true,
        }
    })
}

/// Applies an observation to the watch of `subject` and saves it when it changed something
/// or the last save is older than [`REFRESH_EVERY`]. A disabled watch ignores it.
pub(crate) async fn record(
    ctx: &SpaceContext,
    subject: SpaceSubject,
    observations: Vec<PathObservation>,
) -> Result<SpaceWatch, AppError> {
    let global = ctx.settings.get().await?.space;
    let mut attempts = 0;
    loop {
        let mut watch = ctx
            .watches
            .get(subject)
            .await?
            .unwrap_or_else(|| SpaceWatch::new(subject));
        if !watch.enabled() {
            return Ok(watch);
        }
        let now = ctx.clock.now();
        let before = watch.paths().to_vec();
        let last = watch.observed_at();
        // Another observation of the same subject may have been recorded meanwhile (this
        // Mac: the monitor and "Comprobar ahora"): never older than the stored one.
        let now = last.map_or(now, |l| now.max(l));
        watch.observe(observations.clone(), &global, now)?;
        let changed = material(&before, watch.paths());
        let stale = last.is_none_or(|at| now - at >= REFRESH_EVERY);
        if !(changed || stale) {
            watch.pull_events();
            return Ok(watch);
        }
        match ctx.watches.save(&mut watch).await {
            Ok(()) => return Ok(watch),
            // Saved by someone else in between: apply ours on top of theirs.
            Err(RepoError::Conflict { .. }) if attempts < 3 => attempts += 1,
            Err(e) => return Err(e.into()),
        }
    }
}

fn path_dto(p: &WatchedPath) -> SpacePathDto {
    SpacePathDto {
        path: p.path.to_string(),
        level: p.level.into(),
        total: p.reading.and_then(|r| r.total()).map(|t| t.bytes()),
        free: p.reading.map(|r| r.free().bytes()),
        free_permille: p.reading.and_then(|r| r.free_permille()),
        shortfall: p.shortfall.as_ref().map(ShortfallDto::from),
        unavailable: p.unavailable.as_ref().map(SpaceUnavailableDto::from),
        measured_at: p.measured_at.map(timestamp),
    }
}

/// The DTO of a subject from its paths and its watch.
pub(crate) fn subject_dto(
    subject: SpaceSubject,
    name: Option<String>,
    watch: Option<&SpaceWatch>,
    paths: &[WatchedPath],
    observed_at: Option<Timestamp>,
    global: &LowSpacePolicy,
) -> SpaceSubjectDto {
    let level = paths
        .iter()
        .map(|p| p.level)
        .max_by_key(|l| l.rank())
        .unwrap_or(SpaceLevel::Unknown);
    SpaceSubjectDto {
        kind: subject.kind().into(),
        id: subject.key(),
        name,
        enabled: watch.is_none_or(SpaceWatch::enabled),
        policy: watch
            .and_then(SpaceWatch::policy)
            .map(LowSpacePolicyDto::from),
        effective: LowSpacePolicyDto::from(watch.map_or(*global, |w| w.effective_policy(global))),
        level: level.into(),
        paths: paths.iter().map(path_dto).collect(),
        observed_at: observed_at.map(timestamp),
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::ops::{SpacePath, SpaceReading};
    use arka_domain::shared::ByteSize;

    use super::*;

    fn watched(free: u64) -> WatchedPath {
        WatchedPath {
            path: SpacePath::new("/").unwrap(),
            level: SpaceLevel::Ok,
            reading: Some(
                SpaceReading::new(Some(ByteSize::new(100_000_000_000)), ByteSize::new(free))
                    .unwrap(),
            ),
            unavailable: None,
            shortfall: None,
            measured_at: None,
        }
    }

    #[test]
    fn small_changes_of_the_free_space_are_not_material() {
        assert!(!material(
            &[watched(50_000_000_000)],
            &[watched(50_500_000_000)]
        ));
        assert!(material(
            &[watched(50_000_000_000)],
            &[watched(52_000_000_000)]
        ));
        assert!(material(&[watched(1)], &[]));
    }
}
