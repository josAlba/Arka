//! `ObserveSpace` (internal: no IPC): a complete observation of a subject measured by someone
//! else (the volume watcher and the deliveries to a destination). The aggregate
//! decides which transitions are events; an unchanged observation is saved only every few
//! minutes.

use arka_domain::ops::{PathObservation, SpaceSubject};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::space::SpaceContext;
use crate::space::support::record;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObserveSpace {
    pub subject: SpaceSubject,
    pub observations: Vec<PathObservation>,
}

impl Command for ObserveSpace {
    type Output = ();
    const NAME: &'static str = "ObserveSpace";
    // The repository saves the aggregate and its events atomically on its own.
    const TRANSACTIONAL: bool = false;
}

pub struct ObserveSpaceHandler {
    ctx: SpaceContext,
}

impl ObserveSpaceHandler {
    #[must_use]
    pub fn new(ctx: &SpaceContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<ObserveSpace> for ObserveSpaceHandler {
    async fn handle(&self, cmd: ObserveSpace) -> Result<(), AppError> {
        record(&self.ctx, cmd.subject, cmd.observations).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::ops::{SpaceLevel, SpacePath, SpaceReading};
    use arka_domain::shared::ByteSize;
    use arka_time::SignedDuration;
    use futures::executor::block_on;

    use super::*;
    use crate::space::testing::SpaceEnv;

    fn observe(env: &SpaceEnv, free: u64) {
        let reading =
            SpaceReading::new(Some(ByteSize::new(100_000_000_000)), ByteSize::new(free)).unwrap();
        block_on(env.commands().dispatch(ObserveSpace {
            subject: SpaceSubject::ThisMac,
            observations: vec![PathObservation::measured(
                SpacePath::new("/Volumes/Backup").unwrap(),
                reading,
            )],
        }))
        .unwrap();
    }

    #[test]
    fn transitions_are_events_and_unchanged_observations_are_not_saved() {
        let env = SpaceEnv::new();
        observe(&env, 50_000_000_000);
        assert_eq!(env.watch_saves(), 1);
        observe(&env, 50_100_000_000);
        assert_eq!(env.watch_saves(), 1, "nothing the user sees changed");
        observe(&env, 4_000_000_000);
        assert_eq!(env.watch_saves(), 2);
        assert_eq!(env.events_named("SpaceLevelChanged"), 1);
        let watch = env.watch(SpaceSubject::ThisMac).unwrap();
        assert_eq!(watch.worst(), SpaceLevel::Critical);
        env.base.clock.advance(SignedDuration::from_mins(16));
        observe(&env, 4_000_000_000);
        assert_eq!(env.watch_saves(), 3, "refreshed every 15 min");
        assert_eq!(env.events_named("SpaceLevelChanged"), 1);
    }
}
