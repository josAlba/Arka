//! `CheckSpaceNow` ("Comprobar ahora", the periodic monitor, after an access test): measures
//! every path of a subject and records the observation (SDD §10.9).
//!
//! A server is measured only if its watch is on and it is not `Offline`, and only with its
//! slot (`ServerSlots`): a measure never competes with a backup or a restore of the same
//! server. If the slot does not free up soon it answers `server_busy` (the monitor tries
//! again later).

use std::time::Duration;

use arka_domain::DomainError;
use arka_domain::inventory::ServerHealth;
use arka_domain::ops::{SpaceSubject, SpaceWatch};
use async_trait::async_trait;
use futures::future::{Either, select};

use crate::bus::{Command, CommandHandler};
use crate::error::{AppError, ConflictKind};
use crate::space::SpaceContext;
use crate::space::dto::{SpaceSubjectDto, SpaceSubjectRefDto};
use crate::space::measure::SpaceMeasurer;
use crate::space::support::{record, subject_dto};
use crate::support::load_server;

/// How long a measure waits for the slot of its server.
pub const SLOT_WAIT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CheckSpaceNow {
    pub subject: SpaceSubjectRefDto,
}

impl Command for CheckSpaceNow {
    type Output = SpaceSubjectDto;
    const NAME: &'static str = "CheckSpaceNow";
    /// It connects to the server: never inside the single writer.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        self.subject.parse().map(|_| ())
    }
}

pub struct CheckSpaceNowHandler {
    ctx: SpaceContext,
    measurer: SpaceMeasurer,
}

impl CheckSpaceNowHandler {
    #[must_use]
    pub fn new(ctx: &SpaceContext) -> Self {
        Self {
            ctx: ctx.clone(),
            measurer: SpaceMeasurer::new(ctx.clone()),
        }
    }
}

#[async_trait]
impl CommandHandler<CheckSpaceNow> for CheckSpaceNowHandler {
    async fn handle(&self, cmd: CheckSpaceNow) -> Result<SpaceSubjectDto, AppError> {
        let subject = cmd.subject.parse()?;
        let global = self.ctx.settings.get().await?.space;
        let disabled = || DomainError::InvalidTransition {
            from: "disabled",
            action: "check space",
        };
        let enabled = self
            .ctx
            .watches
            .get(subject)
            .await?
            .is_none_or(|w| w.enabled());
        let (name, watch): (Option<String>, SpaceWatch) = match subject {
            SpaceSubject::ThisMac => {
                if !enabled {
                    return Err(disabled().into());
                }
                let observations = self.measurer.observe_this_mac().await?;
                (None, record(&self.ctx, subject, observations).await?)
            }
            SpaceSubject::Server(id) => {
                let server = load_server(&*self.ctx.servers, id).await?;
                if !enabled {
                    return Err(disabled().into());
                }
                if server.health() == ServerHealth::Offline {
                    return Err(AppError::Conflict(ConflictKind::ServerOffline));
                }
                let acquire = Box::pin(self.ctx.slots.acquire(id));
                let timeout = Box::pin(self.ctx.sleeper.sleep(SLOT_WAIT));
                let slot = match select(acquire, timeout).await {
                    Either::Left((slot, _)) => slot,
                    Either::Right(_) => return Err(AppError::Conflict(ConflictKind::ServerBusy)),
                };
                let observations = self.measurer.observe_server(&server).await?;
                let watch = record(&self.ctx, subject, observations).await?;
                drop(slot);
                (Some(server.name().as_str().to_owned()), watch)
            }
            SpaceSubject::Destination(id) => {
                if !enabled {
                    return Err(disabled().into());
                }
                let (name, observations) = self.measurer.observe_destination(id).await?;
                (Some(name), record(&self.ctx, subject, observations).await?)
            }
        };
        Ok(subject_dto(
            subject,
            name,
            Some(&watch),
            watch.paths(),
            watch.observed_at(),
            &global,
        ))
    }
}
