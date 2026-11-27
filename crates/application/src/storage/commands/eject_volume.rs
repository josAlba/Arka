//! `EjectVolume`: unmounts the removable volume of a source after its copy («Ya puedes
//! expulsarlo», SDD §6.3.1). Arka never writes to a source volume, so nothing to wait for
//! except a run that is still reading it.

use arka_domain::storage::VolumeUuid;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::EjectReportDto;
use crate::storage::ports::mounted_volume;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct EjectVolume {
    /// The volume, or…
    #[cfg_attr(feature = "ipc", serde(default))]
    pub volume_uuid: Option<String>,
    /// …the plan whose source lives on it (the notification «Ya puedes expulsarlo»).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub plan_id: Option<String>,
}

impl Command for EjectVolume {
    type Output = EjectReportDto;
    const NAME: &'static str = "EjectVolume";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        match (&self.volume_uuid, &self.plan_id) {
            (Some(uuid), _) => VolumeUuid::new(uuid).map(drop).map_err(Into::into),
            (None, Some(plan)) => {
                crate::support::parse_id::<arka_domain::shared::PlanId>(plan).map(drop)
            }
            (None, None) => Err(arka_domain::DomainError::InvalidValue {
                field: "volume",
                reason: "give a volume or a plan".into(),
            }
            .into()),
        }
    }
}

pub struct EjectVolumeHandler {
    ctx: StorageContext,
}

impl EjectVolumeHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<EjectVolume> for EjectVolumeHandler {
    async fn handle(&self, cmd: EjectVolume) -> Result<EjectReportDto, AppError> {
        let uuid = match (&cmd.volume_uuid, &cmd.plan_id) {
            (Some(raw), _) => VolumeUuid::new(raw)?,
            (None, Some(plan)) => {
                let plan =
                    crate::support::load_plan(&*self.ctx.plans, crate::support::parse_id(plan)?)
                        .await?;
                plan.source()
                    .volume()
                    .map(|v| v.uuid().clone())
                    .ok_or_else(|| AppError::Unavailable("la tarea no copia un volumen".into()))?
            }
            (None, None) => return Err(AppError::Internal("validated".into())),
        };
        let Some(info) = mounted_volume(&*self.ctx.volumes, &uuid) else {
            return Ok(EjectReportDto {
                ejected: false,
                waited_writes: false,
                message: Some("El volumen ya no está conectado".into()),
            });
        };
        if info.is_system {
            return Err(AppError::Unavailable(
                "el disco del sistema no se puede expulsar".into(),
            ));
        }
        // A destination on the same volume: its writes first.
        for d in self.ctx.destinations.list().await? {
            if d.location().volume() == Some(&uuid) {
                self.ctx.stores.wait_idle(d.id()).await;
            }
        }
        Ok(match self.ctx.volumes.eject(&uuid).await {
            Ok(()) => EjectReportDto {
                ejected: true,
                waited_writes: true,
                message: None,
            },
            Err(e) => EjectReportDto {
                ejected: false,
                waited_writes: true,
                message: Some(format!("No se pudo expulsar {}: {e}", info.name)),
            },
        })
    }
}
