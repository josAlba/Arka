//! `SetSpaceWatch`: turns the space watch of a server (or this computer) on or off and sets
//! or clears its thresholds. Off: no connection is ever opened for it and its alerts resolve.

use arka_domain::ops::{LowSpacePolicy, SpaceSubject, SpaceWatch};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::space::SpaceContext;
use crate::space::dto::{LowSpacePolicyDto, SpaceSubjectRefDto};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SetSpaceWatch {
    pub subject: SpaceSubjectRefDto,
    pub enabled: bool,
    /// `None`: the global thresholds of the settings.
    pub policy: Option<LowSpacePolicyDto>,
}

impl SetSpaceWatch {
    fn policy(&self) -> Result<Option<LowSpacePolicy>, AppError> {
        Ok(self
            .policy
            .as_ref()
            .map(LowSpacePolicy::try_from)
            .transpose()?)
    }
}

impl Command for SetSpaceWatch {
    type Output = ();
    const NAME: &'static str = "SetSpaceWatch";

    fn validate(&self) -> Result<(), AppError> {
        self.subject.parse()?;
        self.policy()?;
        Ok(())
    }
}

pub struct SetSpaceWatchHandler {
    ctx: SpaceContext,
}

impl SetSpaceWatchHandler {
    #[must_use]
    pub fn new(ctx: &SpaceContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<SetSpaceWatch> for SetSpaceWatchHandler {
    async fn handle(&self, cmd: SetSpaceWatch) -> Result<(), AppError> {
        let subject = cmd.subject.parse()?;
        if let SpaceSubject::Server(id) = subject
            && self.ctx.servers.get(id).await?.is_none()
        {
            return Err(AppError::not_found("server", id));
        }
        let mut watch = self
            .ctx
            .watches
            .get(subject)
            .await?
            .unwrap_or_else(|| SpaceWatch::new(subject));
        if watch.configure(cmd.enabled, cmd.policy()?, self.ctx.clock.now()) {
            self.ctx.watches.save(&mut watch).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::space::testing::SpaceEnv;

    #[test]
    fn configures_the_watch_and_validates_the_thresholds() {
        let env = SpaceEnv::new();
        let server = env.sftp_server("web-01");
        let subject = SpaceSubjectRefDto::of(SpaceSubject::Server(server.id()));
        let policy = LowSpacePolicyDto {
            low_percent: 20,
            low_bytes: 0,
            critical_percent: 10,
            critical_bytes: 0,
        };
        block_on(env.commands().dispatch(SetSpaceWatch {
            subject: subject.clone(),
            enabled: false,
            policy: Some(policy.clone()),
        }))
        .unwrap();
        let watch = env.watch(SpaceSubject::Server(server.id())).unwrap();
        assert!(!watch.enabled());
        assert_eq!(
            watch.policy().map(LowSpacePolicyDto::from),
            Some(policy.clone())
        );
        assert_eq!(env.events_named("SpaceWatchChanged"), 1);
        let bad = LowSpacePolicyDto {
            critical_percent: 30,
            ..policy
        };
        let err = block_on(env.commands().dispatch(SetSpaceWatch {
            subject,
            enabled: true,
            policy: Some(bad),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "validation");
        let err = block_on(env.commands().dispatch(SetSpaceWatch {
            subject: SpaceSubjectRefDto::of(SpaceSubject::Server(
                arka_domain::shared::ServerId::new(),
            )),
            enabled: true,
            policy: None,
        }))
        .unwrap_err();
        assert_eq!(err.code(), "not_found");
    }
}
